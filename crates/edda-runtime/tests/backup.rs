#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_domain::SystemAddress;
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_private_journal::ArchiveIndex;
use edda_runtime::{
    RoleSet,
    backup::{BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore},
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{fs, fs::OpenOptions, path::Path, process::Stdio, time::Duration};

fn local(cluster: &IsolatedPostgres) -> LocalTools {
    LocalTools {
        bin_dir: cluster.bin_dir().to_owned(),
        socket_dir: cluster.socket_dir(),
        same_host_untunneled_unix_socket: true,
    }
}
fn permissions(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}
fn archive(root: &Path) -> Result<private::Archive> {
    let archive = private::Archive::new(
        root,
        "raw-authority",
        "synthetic-restore-collector",
        "synthetic-restore-stream",
    )?;
    for path in [
        &archive.path,
        &archive.path.join("records"),
        &archive.path.join("batches"),
    ] {
        permissions(path, 0o700)?;
    }
    private::private_write(&archive.path.join("store.lock"), b"")?;
    private::private_write(
        &archive.path.join("processing.jsonl"),
        b"synthetic retained parser metadata\n",
    )?;
    archive.legacy(&private::raw_record(1,"{\"event\":\"Location\",\"SystemAddress\":18446744073709551615,\"StarSystem\":\"Synthetic Private Origin\",\"StarPos\":[1,2,3]}\r\n".into()))?;
    archive.batch(&[
        private::record(2,json!({"event":"Materials","Raw":[{"Name":"polonium","Count":12}],"Manufactured":[],"Encoded":[]})),
        private::record(3,json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3})),
        private::raw_record(4,"{\"event\":\"FutureUnknown\",\"number\":18446744073709551615,\"escaped\":\"\\u0000\"}\n".into()),
        private::raw_record(5,"malformed\0journal\n".into()),
    ])?;
    Ok(archive)
}
async fn raw_rows(db: &mut PgConnection) -> Result<Vec<(String, Vec<u8>)>> {
    Ok(sqlx::query("SELECT source_sequence::text AS sequence,raw_bytes FROM edda_private.journal_event ORDER BY source_sequence").fetch_all(db).await?.into_iter().map(|r|(r.get("sequence"),r.get("raw_bytes"))).collect())
}
fn request(policy: &str) -> Request {
    Request {
        systems: [SystemAddress::new(u64::MAX)].into_iter().collect(),
        tier: DetailTier::BodyMaterials,
        priority: 50,
        reasons: ["backup_checkpoint".into()].into_iter().collect(),
        policy_version: policy.into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 3,
        max_bytes: 1048576,
        max_bodies: 1000,
    }
}
async fn api_replay(root: &Path, archive: &private::Archive) -> Result<()> {
    let binary = private::binary("edda-ingest-api").await?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    drop(listener);
    let collector = "synthetic-backup-collector-token-v1";
    let reader = "synthetic-backup-reader-token-v1";
    let collector_file = root.join("collector-token");
    let reader_file = root.join("reader-token");
    private::private_write(&collector_file, collector.as_bytes())?;
    private::private_write(&reader_file, reader.as_bytes())?;
    let log = root.join("replay-api.err");
    private::private_write(&log, b"")?;
    let mut child = tokio::process::Command::new(binary)
        .env_clear()
        .args([
            "--bind",
            &address.to_string(),
            "--commander-id",
            "synthetic",
            "--collector-id",
            &archive.collector,
        ])
        .arg("--data-dir")
        .arg(&archive.path)
        .arg("--token-file")
        .arg(collector_file)
        .arg("--reader-token-file")
        .arg(reader_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OpenOptions::new().write(true).open(&log)?))
        .kill_on_drop(true)
        .spawn()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let url = format!("http://{address}");
    let mut ready = false;
    for _ in 0..100 {
        if client
            .get(format!("{url}/health/ready"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            ready = true;
            break;
        }
        ensure!(
            child.try_wait()?.is_none(),
            "owned replay API exited before readiness"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ensure!(ready, "owned replay API did not become ready");
    let context: Value = client
        .get(format!("{url}/v1/commander/context"))
        .bearer_auth(reader)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        context["processed_through"] == 5
            && context["received_through"] == 5
            && context["confirmed_location"]["system_address"].as_str()
                == Some("18446744073709551615"),
        "restored raw did not rebuild confirmed state"
    );
    let inventory: Value = client
        .get(format!("{url}/v1/commander/inventory"))
        .bearer_auth(reader)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        inventory["materials"]["Raw"]["polonium"] == 15,
        "restored materials state did not reconstruct"
    );
    let duplicate = private::record(
        3,
        json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3}),
    )
    .record;
    let batch = edda_journal_protocol::JournalBatch {
        schema_version: 1,
        collector_id: archive.collector.clone(),
        stream_id: archive.stream.clone(),
        batch_id: uuid::Uuid::new_v4().to_string(),
        records: vec![duplicate.clone()],
    };
    let receipt: edda_journal_protocol::BatchReceipt = client
        .post(format!("{url}/v1/collector/events"))
        .bearer_auth(collector)
        .json(&batch)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        receipt.accepted.is_empty()
            && receipt.rejected.is_empty()
            && receipt.duplicates == vec![duplicate.event_id]
            && receipt.received_through == 5
            && receipt.processed_through == 5,
        "restored server lost exact duplicate receipt"
    );
    let after: Value = client
        .get(format!("{url}/v1/commander/inventory"))
        .bearer_auth(reader)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(after == inventory, "duplicate reapplied a material delta");
    child.kill().await?;
    child.wait().await?;
    ensure!(
        fs::metadata(log)?.len() <= 65536,
        "owned replay API diagnostics exceeded bound"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit self-owned PG18 quiesced backup/restore, ACL, private raw and replay proof"]
async fn trusted_snapshot_restores_original_ownership_private_input_and_safe_offline_state()
-> Result<()> {
    let source = IsolatedPostgres::start().await?;
    let database = source.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    edda_private_journal::migrate(&mut db).await?;
    let roles = RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut db, &roles).await?;
    sqlx::query(&format!("ALTER ROLE {} LOGIN", roles.public_reader))
        .execute(&mut db)
        .await?;
    let fixture = common::Extract::new(
        json!([common::body(
            1,
            "Public 1",
            json!([]),
            json!({"polonium":1.25})
        )]),
        "backup-public",
    )?;
    edda_catalog::load_extract(&mut db, &fixture.0).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    let prepared = PreparedSource::inspect(&fixture.0)?;
    edda_ingestion::register_prepared_source(&mut db, &prepared).await?;
    let complete = edda_ingestion::enqueue(&mut db, &request("backup-complete-v1")).await?;
    let lease = edda_ingestion::claim(&mut db, "backup-complete", 120)
        .await?
        .unwrap();
    edda_ingestion::finish(&mut db, &lease).await?;
    let complete_before:Value=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'state',state,'fence',fence,'receipt',receipt) FROM edda_ingestion.work WHERE id=$1").bind(complete["job_id"].as_str().unwrap()).fetch_one(&mut db).await?;
    let mut expired_request = request("backup-expired-v1");
    expired_request.tier = DetailTier::BodyDetails;
    let expired = edda_ingestion::enqueue(&mut db, &expired_request).await?;
    let expired_lease = edda_ingestion::claim(&mut db, "backup-expired", 120)
        .await?
        .unwrap();
    let raw = archive(source.root())?;
    let mut index = ArchiveIndex::scan(&raw.path, 100)?;
    edda_private_journal::project_once(&mut db, &mut index, 16).await?;
    let expected_raw = raw_rows(&mut db).await?;
    let expected_hashes = raw.hashes()?;
    let generation = edda_catalog::catalog_generation(&mut db).await?;
    let options = BackupOptions {
        local: local(&source),
        archive_dir: raw.path.clone(),
        output_dir: source.root().join("backup"),
        limits: BackupLimits::default(),
    };
    let locked = OpenOptions::new()
        .read(true)
        .write(true)
        .open(raw.path.join("store.lock"))?;
    locked.try_lock()?;
    ensure!(
        backup(&mut db, &options).await.is_err(),
        "active archive was backed up"
    );
    drop(locked);
    ensure!(
        backup(&mut db, &options).await.is_err(),
        "unexpired source lease was backed up"
    );
    // Explicit isolated crash fixture, avoiding a two-minute wall-clock wait.
    sqlx::query("UPDATE edda_ingestion.work SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1").bind(&expired_lease.job_id).execute(&mut db).await?;
    let other = database.connect().await?;
    ensure!(
        backup(&mut db, &options).await.is_err(),
        "other source database client was ignored"
    );
    other.close().await?;
    let result = backup(&mut db, &options)
        .await
        .context("quiesced backup failed")?;
    ensure!(result["status"] == "backed_up" && result["credentials_copied"] == false);
    ensure!(
        backup(&mut db, &options).await.is_err(),
        "existing backup was replaced"
    );
    let mut tiny = options.limits.clone();
    tiny.max_archive_bytes = 1;
    let tiny_options = BackupOptions {
        local: local(&source),
        archive_dir: raw.path.clone(),
        output_dir: source.root().join("tiny-backup"),
        limits: tiny,
    };
    ensure!(
        backup(&mut db, &tiny_options).await.is_err() && !tiny_options.output_dir.exists(),
        "raw byte bound published a partial backup"
    );
    let available = fs2::available_space(source.root())?;
    if available < 1099511627776 {
        let mut limits = options.limits.clone();
        limits.min_free_bytes = available + 1;
        let low = BackupOptions {
            local: local(&source),
            archive_dir: raw.path.clone(),
            output_dir: source.root().join("low-space-backup"),
            limits,
        };
        ensure!(
            backup(&mut db, &low)
                .await
                .unwrap_err()
                .to_string()
                .contains("filesystem headroom")
                && !low.output_dir.exists(),
            "insufficient measured headroom did not refuse early"
        );
    }
    let target = IsolatedPostgres::start().await?;
    let restored = target.create_database().await?;
    let mut destination = restored.connect().await?;
    let restore_options = RestoreOptions {
        local: local(&target),
        bundle_dir: options.output_dir.clone(),
        archive_dir: target.root().join("restored-raw"),
        limits: BackupLimits::default(),
    };
    let result = restore(&mut destination, &restore_options)
        .await
        .context("offline restore failed")?;
    ensure!(
        result["status"] == "restored_offline"
            && result["activated"] == false
            && result["collector_reupload_required"] == false
    );
    ensure!(
        edda_catalog::catalog_generation(&mut destination).await? == generation
            && raw_rows(&mut destination).await? == expected_raw
    );
    ensure!(raw_rows(&mut destination).await?[4].1 == b"malformed\0journal\n");
    let complete_after:Value=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'state',state,'fence',fence,'receipt',receipt) FROM edda_ingestion.work WHERE id=$1").bind(complete["job_id"].as_str().unwrap()).fetch_one(&mut destination).await?;
    ensure!(
        complete_after == complete_before,
        "completed receipt/fence was not preserved"
    );
    let recovered = sqlx::query("SELECT state,fence FROM edda_ingestion.work WHERE id=$1")
        .bind(expired["job_id"].as_str().unwrap())
        .fetch_one(&mut destination)
        .await?;
    ensure!(
        recovered.get::<String, _>("state") == "waiting_for_source"
            && recovered.get::<i64, _>("fence") == expired_lease.fence + 1,
        "expired lease did not recover monotonically"
    );
    let available: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM edda_ingestion.source_access WHERE state='available'",
    )
    .fetch_one(&mut destination)
    .await?;
    let valid: bool = sqlx::query_scalar("SELECT valid FROM edda_ingestion.resource_observation")
        .fetch_one(&mut destination)
        .await?;
    ensure!(
        available == 0 && !valid,
        "source paths or old host measurements were trusted"
    );
    let restored_raw = private::Archive {
        path: restore_options.archive_dir.clone(),
        collector: raw.collector.clone(),
        stream: raw.stream.clone(),
    };
    ensure!(
        restored_raw.hashes()? == expected_hashes,
        "authoritative bytes/identity metadata changed"
    );
    ensure!(
        fs::read(restored_raw.path.join("processing.jsonl"))?
            == b"synthetic retained parser metadata\n"
    );
    ensure!(!restored_raw.path.join(".restore-incomplete").exists());
    let mut replay = ArchiveIndex::scan(&restored_raw.path, 100)?;
    let replayed = edda_private_journal::project_once(&mut destination, &mut replay, 16).await?;
    ensure!(
        replayed.inserted == 0
            && replayed.verified_existing == 5
            && replayed.projected_through == "5",
        "replay requested reupload or duplicated facts"
    );
    let owner:String=sqlx::query_scalar("SELECT pg_catalog.pg_get_userbyid(proowner) FROM pg_catalog.pg_proc WHERE oid='edda_cache.accept_interest(jsonb)'::pg_catalog.regprocedure").fetch_one(&mut destination).await?;
    ensure!(owner == roles.cache_owner, "definer ownership was lost");
    let public_exec:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p CROSS JOIN LATERAL pg_catalog.aclexplode(coalesce(p.proacl,pg_catalog.acldefault('f',p.proowner))) a WHERE p.oid='edda_cache.accept_interest(jsonb)'::pg_catalog.regprocedure AND a.grantee=0 AND a.privilege_type='EXECUTE')").fetch_one(&mut destination).await?;
    ensure!(!public_exec, "restore reopened PUBLIC EXECUTE");
    let readers: bool =
        sqlx::query_scalar("SELECT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1")
            .bind(&roles.public_reader)
            .fetch_one(&mut destination)
            .await?;
    ensure!(!readers, "legacy reader login was copied to target");
    let connect: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),'CONNECT')",
    )
    .bind(&roles.cache_runtime)
    .fetch_one(&mut destination)
    .await?;
    ensure!(!connect, "restored service target was activated");
    ensure!(
        restore(&mut destination, &restore_options).await.is_err(),
        "existing restore target was replaced"
    );
    let nonempty = RestoreOptions {
        local: local(&target),
        bundle_dir: options.output_dir.clone(),
        archive_dir: target.root().join("nonempty-target-raw"),
        limits: BackupLimits::default(),
    };
    ensure!(
        restore(&mut destination, &nonempty).await.is_err() && !nonempty.archive_dir.exists(),
        "nonempty database was restored over"
    );
    let empty = target.create_database().await?;
    let mut empty_db = empty.connect().await?;
    let corrupt = RestoreOptions {
        local: local(&target),
        bundle_dir: options.output_dir.clone(),
        archive_dir: target.root().join("corrupt-target-raw"),
        limits: BackupLimits::default(),
    };
    let manifest_file = options.output_dir.join("manifest.json");
    let original = fs::read(&manifest_file)?;
    let mut malicious: Value = serde_json::from_slice(&original)?;
    malicious["archive"][0]["path"] = json!("../outside-private-root");
    fs::write(&manifest_file, serde_json::to_vec(&malicious)?)?;
    ensure!(
        restore(&mut empty_db, &corrupt).await.is_err() && !corrupt.archive_dir.exists(),
        "manifest traversal was accepted"
    );
    fs::write(&manifest_file, &original)?;
    let dump_file = options.output_dir.join("database.dump");
    let dump = fs::read(&dump_file)?;
    let mut damaged = dump.clone();
    damaged.push(0);
    fs::write(&dump_file, damaged)?;
    ensure!(
        restore(&mut empty_db, &corrupt).await.is_err() && !corrupt.archive_dir.exists(),
        "corrupt dump was accepted"
    );
    fs::write(dump_file, dump)?;
    #[cfg(unix)]
    {
        let enrollment = options.output_dir.join("archive/enrollment.json");
        let saved = source.root().join("saved-enrollment");
        fs::rename(&enrollment, &saved)?;
        let sentinel = source.root().join("owned-outside-sentinel");
        private::private_write(&sentinel, b"outside bytes stay private")?;
        std::os::unix::fs::symlink(&sentinel, &enrollment)?;
        ensure!(
            restore(&mut empty_db, &corrupt).await.is_err() && !corrupt.archive_dir.exists(),
            "symlink archive input was accepted"
        );
        fs::remove_file(&enrollment)?;
        fs::rename(saved, enrollment)?;
        ensure!(fs::read(sentinel)? == b"outside bytes stay private");
    }
    let tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_catalog.pg_namespace WHERE nspname='edda_runtime'",
    )
    .fetch_one(&mut empty_db)
    .await?;
    ensure!(tables == 0, "invalid bundle mutated target SQL");
    let body = edda_catalog::read::read_body(
        &mut destination,
        &edda_catalog::read::SystemSelector::Address {
            system_address: SystemAddress::new(u64::MAX),
        },
        edda_domain::GameBodyId(1),
    )
    .await?;
    ensure!(
        body["body"]["materials"][0]["percent"] == 1.25,
        "restored public identity/coverage query failed"
    );
    let coverage =
        edda_catalog::coverage_for_system(&mut destination, SystemAddress::new(u64::MAX), 100)
            .await?;
    ensure!(
        coverage["source_tiers"]
            .as_array()
            .is_some_and(|v| !v.is_empty()),
        "restored provenance/coverage missing"
    );
    api_replay(target.root(), &restored_raw).await?;
    ensure!(
        restored_raw.hashes()? == expected_hashes,
        "duplicate receipt rewrote authoritative raw bytes"
    );
    sqlx::query("INSERT INTO edda_ingestion.broad_scan_run(id,artifact_sha256,normalizer_revision,frozen_plan,plan_sha256,execution_token,fence,state,reason,prefix_sha256) VALUES(pg_catalog.gen_random_uuid(),$1,3,'{}'::jsonb,$2,pg_catalog.gen_random_uuid(),1,'failed','synthetic_failed',$3)")
        .bind("b".repeat(64)).bind("c".repeat(64)).bind("d".repeat(64)).execute(&mut db).await?;
    let broad = BackupOptions {
        local: local(&source),
        archive_dir: raw.path.clone(),
        output_dir: source.root().join("unsupported-broad-backup"),
        limits: BackupLimits::default(),
    };
    ensure!(
        backup(&mut db, &broad)
            .await
            .unwrap_err()
            .to_string()
            .contains("invalid Broad backup frozen state")
            && !broad.output_dir.exists(),
        "corrupt frozen Broad metadata was silently backed up"
    );
    source.assert_storage_bound()?;
    target.assert_storage_bound()?;
    Ok(())
}
