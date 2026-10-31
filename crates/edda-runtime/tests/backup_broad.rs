#![cfg(unix)]
#[path = "../../edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache;
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use edda_domain::{CoarseInterest, CommanderId, PositionLy};
use edda_ingestion::{broad, broad_restore};
use edda_runtime::{
    RoleSet,
    backup::{self, BackupLimits, BackupOptions, LocalTools, RestoreOptions},
};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::process::Command;
use uuid::Uuid;

fn local(pg: &IsolatedPostgres) -> LocalTools {
    LocalTools {
        bin_dir: pg.bin_dir().into(),
        socket_dir: pg.socket_dir(),
        same_host_untunneled_unix_socket: true,
    }
}
fn archive(pg: &IsolatedPostgres) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let raw = private::Archive::new(
        pg.root(),
        "private-authority",
        "synthetic-collector",
        "synthetic-stream",
    )?;
    for path in [
        &raw.path,
        &raw.path.join("records"),
        &raw.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&raw.path.join("store.lock"), b"")?;
    Ok(raw.path)
}
fn input(path: &Path, ids: &[u64]) -> Result<String> {
    let rows:Vec<Value>=ids.iter().map(|id|json!({"id64":id,"name":format!("Public {id}"),"coords":{"x":0,"y":0,"z":0},"bodies":[{"bodyId":1,"name":format!("Public {id} 1"),"isLandable":true,"materials":{"Polonium":1.25}}]})).collect();
    let bytes = serde_json::to_vec(&rows)?;
    fs::write(path, &bytes)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
async fn command(pg: &IsolatedPostgres, db: &IsolatedDatabase) -> Result<Command> {
    let mut command = Command::new(private::binary("edda-broad-scan").await?);
    command.env_clear();
    for (key, value) in pg.command("psql")?.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    command
        .args(["--database", db.name()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}
async fn run(mut command: Command, success: bool) -> Result<Output> {
    let output = tokio::time::timeout(Duration::from_secs(20), command.output()).await??;
    ensure!(
        output.stdout.len() + output.stderr.len() <= 131072,
        "owned Broad diagnostic bound exceeded"
    );
    ensure!(
        output.status.success() == success,
        "unexpected owned Broad process result: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
#[allow(clippy::too_many_arguments)]
async fn scan(
    pg: &IsolatedPostgres,
    db: &IsolatedDatabase,
    fixture: &resources::ResourceFixture,
    input: &Path,
    sha: &str,
    name: &str,
    resume: Option<Uuid>,
    success: bool,
) -> Result<Output> {
    let mut command = command(pg, db).await?;
    command
        .args(["run", "--input"])
        .arg(input)
        .args([
            "--artifact-sha256",
            sha,
            "--chunk-records",
            "1",
            "--output-dir",
        ])
        .arg(fixture.policy.source_root.join(format!("{name}-report")))
        .arg("--resource-staging-dir")
        .arg(fixture.policy.staging_root.join(format!("{name}-stage")));
    if let Some(id) = resume {
        command.arg("--resume-run").arg(id.to_string());
    }
    run(command, success).await
}
async fn latest(db: &mut PgConnection) -> Result<broad::Run> {
    let id:String=sqlx::query_scalar("SELECT id::text FROM edda_ingestion.broad_scan_run ORDER BY created_at DESC,id DESC LIMIT 1").fetch_one(&mut *db).await?;
    broad::read(db, id.parse()?).await
}
async fn release(db: &mut PgConnection) -> Result<()> {
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM edda_ingestion.resource_reservation")
            .fetch_all(&mut *db)
            .await?;
    for id in ids {
        edda_ingestion::release_resources(db, id.parse()?).await?;
    }
    ensure!(edda_ingestion::observe_resources(db).await?["allowed"] == true);
    Ok(())
}
async fn row(db: &mut PgConnection, id: Uuid) -> Result<Value> {
    Ok(sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM edda_ingestion.broad_scan_run r WHERE id=$1::text::uuid",
    )
    .bind(id.to_string())
    .fetch_one(db)
    .await?)
}
async fn projection(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(q) ORDER BY q.body_id),'[]'::jsonb) FROM(SELECT o.*,b.normalized_body_sha256 FROM edda_read.latest_body_observation o JOIN edda_catalog.body_observation b USING(artifact_key,body_id))q").fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "owned PG Broad interrupted/complete backup, target review CAS and actual resume proof; build edda-broad-scan first"]
async fn broad_state_and_catalog25_restore_without_reactivating_old_execution_or_sources()
-> Result<()> {
    let source = IsolatedPostgres::start().await?;
    let source_db = source.create_database().await?;
    let mut db = source_db.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let roles = RoleSet::with_prefix(source_db.name());
    edda_runtime::configure_roles(&mut db, &roles).await?;
    let source_resources = resources::ResourceFixture::install(&mut db).await?;
    edda_cache::configure(&mut db, &cache::policy(), None).await?;
    edda_cache::update_interest(
        &mut db,
        &CoarseInterest {
            schema_version: 1,
            commander_id: CommanderId::new("synthetic")?,
            source_generation: "b".repeat(64),
            source_revision: 1,
            confirmed_position: Some(PositionLy {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            }),
            observed_at: None,
            received_at_unix: None,
            transport_gap: false,
        },
    )
    .await?;
    let input_path = source_resources.policy.source_root.join("original.json");
    let sha = input(&input_path, &[42, 43])?;
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.inject_broad_interruption() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'owned checkpoint interruption';END $$;REVOKE ALL ON FUNCTION edda_ingestion.inject_broad_interruption() FROM PUBLIC;CREATE TRIGGER inject_broad_interruption BEFORE UPDATE ON edda_ingestion.broad_scan_run FOR EACH ROW WHEN(NEW.committed_records>1) EXECUTE FUNCTION edda_ingestion.inject_broad_interruption()").execute(&mut db).await?;
    scan(
        &source,
        &source_db,
        &source_resources,
        &input_path,
        &sha,
        "interrupted",
        None,
        false,
    )
    .await?;
    sqlx::raw_sql("DROP TRIGGER inject_broad_interruption ON edda_ingestion.broad_scan_run;DROP FUNCTION edda_ingestion.inject_broad_interruption()").execute(&mut db).await?;
    let partial = latest(&mut db).await?;
    ensure!(partial.progress.committed_records == 1 && partial.state == "failed");
    release(&mut db).await?;
    let complete_input = source_resources.policy.source_root.join("complete.json");
    let complete_sha = input(&complete_input, &[44])?;
    scan(
        &source,
        &source_db,
        &source_resources,
        &complete_input,
        &complete_sha,
        "complete",
        None,
        true,
    )
    .await?;
    let complete = latest(&mut db).await?;
    ensure!(complete.state == "complete");
    sqlx::query("SET timezone='UTC'").execute(&mut db).await?;
    let complete_before = row(&mut db, complete.id).await?;
    let selected_before = projection(&mut db).await?;
    let snapshot_before = broad_restore::snapshot(&mut db).await?;
    let mut excess = db.begin().await?;
    sqlx::query("INSERT INTO edda_ingestion.broad_scan_run SELECT (pg_catalog.jsonb_populate_record(NULL::edda_ingestion.broad_scan_run,pg_catalog.to_jsonb(r)||pg_catalog.jsonb_build_object('id',pg_catalog.gen_random_uuid()))).* FROM edda_ingestion.broad_scan_run r CROSS JOIN pg_catalog.generate_series(1,127) WHERE r.id=$1::pg_catalog.text::pg_catalog.uuid").bind(partial.id.to_string()).execute(&mut *excess).await?;
    ensure!(
        broad_restore::snapshot(&mut excess).await.is_err(),
        "over-capacity Broad history was aggregated into a backup"
    );
    excess.rollback().await?;
    sqlx::raw_sql("CREATE TEMP TABLE oversized_plan(v jsonb);INSERT INTO oversized_plan SELECT jsonb_build_object('schema_version',1,'selection',jsonb_build_object('schema_version',1,'opaque',repeat('x',600000)),'limits','{}'::jsonb,'resource_policy_revision',1)").execute(&mut db).await?;
    let size=sqlx::query("SELECT pg_catalog.pg_column_size(v) AS physical,pg_catalog.octet_length(v::pg_catalog.text) AS logical FROM pg_temp.oversized_plan").fetch_one(&mut db).await?;
    ensure!(size.get::<i32, _>("physical") < 524288 && size.get::<i32, _>("logical") > 524288);
    let oversized=sqlx::query("INSERT INTO edda_ingestion.broad_scan_run SELECT (pg_catalog.jsonb_populate_record(NULL::edda_ingestion.broad_scan_run,pg_catalog.to_jsonb(r)||pg_catalog.jsonb_build_object('id',pg_catalog.gen_random_uuid(),'frozen_plan',p.v))).* FROM edda_ingestion.broad_scan_run r CROSS JOIN pg_temp.oversized_plan p WHERE r.id=$1::pg_catalog.text::pg_catalog.uuid").bind(partial.id.to_string()).execute(&mut db).await.unwrap_err();
    ensure!(
        oversized
            .as_database_error()
            .and_then(|error| error.constraint())
            == Some("broad_frozen_plan_logical_bytes"),
        "compressed oversized frozen plan bypassed logical metadata bound"
    );
    sqlx::query("DROP TABLE pg_temp.oversized_plan")
        .execute(&mut db)
        .await?;
    ensure!(
        broad_restore::snapshot(&mut db).await? == snapshot_before,
        "failed bounded inventory changed durable state"
    );
    ensure!(
        selected_before
            .as_array()
            .is_some_and(|rows| rows.len() == 2
                && rows
                    .iter()
                    .all(|r| r["reconciliation_version"] == "whole-observation-v3"
                        && r["normalized_body_sha256"]
                            .as_str()
                            .is_some_and(|v| v.len() == 64)))
    );
    let bundle = source.root().join("broad-backup");
    backup::backup(
        &mut db,
        &BackupOptions {
            local: local(&source),
            archive_dir: archive(&source)?,
            output_dir: bundle.clone(),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
    ensure!(
        manifest["format_version"] == 3
            && manifest["broad"]["runs"] == 2
            && manifest["broad"]["failed"] == 1
            && manifest["broad"]["complete"] == 1
    );
    for version in [25, 26] {
        ensure!(
            manifest["migrations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["version"] == version)
        );
    }

    let target = IsolatedPostgres::start().await?;
    let target_db = target.create_database().await?;
    let mut restored = target_db.connect().await?;
    let result = backup::restore(
        &mut restored,
        &RestoreOptions {
            local: local(&target),
            bundle_dir: bundle.clone(),
            archive_dir: target.root().join("restored-private-authority"),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    ensure!(
        result["broad_recovery"]["unfinished_runs_require_review"] == 1
            && result["broad_recovery"]["completed_history_preserved"] == 1
            && result["service_connect_open"] == false
    );
    let pending = broad::read(&mut restored, partial.id).await?;
    ensure!(
        pending.restore_review_required
            && pending.state == "failed"
            && pending.execution_token != partial.execution_token
            && pending.fence == partial.fence + 1
            && pending.progress == partial.progress
            && pending.plan_sha256 == partial.plan_sha256
            && serde_json::to_value(&pending.plan)? == serde_json::to_value(&partial.plan)?
    );
    ensure!(
        row(&mut restored, complete.id).await? == complete_before
            && projection(&mut restored).await? == selected_before,
        "completed history/catalog25 changed during recovery"
    );
    let caller = format!("{}_review_caller", target_db.name());
    sqlx::raw_sql(&format!("CREATE ROLE {caller} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {} TO {caller};GRANT CONNECT ON DATABASE {} TO {caller}",roles.importer_runtime,target_db.name())).execute(&mut restored).await?;
    let mut restricted = PgConnection::connect_with(&target_db.options().username(&caller)).await?;
    edda_runtime::verify_importer_service(&mut restricted).await?;
    ensure!(
        broad_restore::snapshot(&mut restricted).await.is_err()
            && broad_restore::review_restored(
                &mut restricted,
                pending.id,
                pending.fence,
                &pending.plan_sha256
            )
            .await
            .is_err(),
        "runtime importer gained operator-only Broad recovery"
    );
    restricted.close().await?;
    sqlx::query(&format!(
        "REVOKE CONNECT ON DATABASE {} FROM {caller}",
        target_db.name()
    ))
    .execute(&mut restored)
    .await?;
    let sample: bool =
        sqlx::query_scalar("SELECT valid FROM edda_ingestion.resource_observation WHERE singleton")
            .fetch_one(&mut restored)
            .await?;
    ensure!(!sample);
    ensure!(
        broad_restore::review_restored(
            &mut restored,
            pending.id,
            pending.fence,
            &pending.plan_sha256
        )
        .await
        .is_err(),
        "stale source-host resource sample allowed review"
    );
    sqlx::query(&format!(
        "GRANT CONNECT ON DATABASE {} TO {}",
        target_db.name(),
        roles.ingestion_owner
    ))
    .execute(&mut restored)
    .await?;
    let unknown = edda_ingestion::resource_admission(&mut restored, 0, 0, 0).await?;
    ensure!(unknown["allowed"] == false && unknown["reason"] == "resource_observation_unknown");
    ensure!(
        broad_restore::review_restored(
            &mut restored,
            pending.id,
            pending.fence,
            &pending.plan_sha256
        )
        .await
        .is_err(),
        "unknown resource observation passed committing review"
    );
    let target_resources = resources::ResourceFixture::install(&mut restored).await?;
    for (mutation, reason) in [
        (
            "UPDATE edda_ingestion.resource_observation SET observed_at=clock_timestamp()-interval '301 seconds' WHERE singleton",
            "resource_observation_stale",
        ),
        (
            "UPDATE edda_ingestion.resource_observation SET pressure_latched=true WHERE singleton",
            "resource_pressure_latched",
        ),
    ] {
        sqlx::query(mutation).execute(&mut restored).await?;
        let admission = edda_ingestion::resource_admission(&mut restored, 0, 0, 0).await?;
        ensure!(admission["allowed"] == false && admission["reason"] == reason);
        ensure!(
            broad_restore::review_restored(
                &mut restored,
                pending.id,
                pending.fence,
                &pending.plan_sha256
            )
            .await
            .is_err(),
            "stale/pressured resource observation passed review"
        );
        ensure!(edda_ingestion::observe_resources(&mut restored).await?["allowed"] == true);
    }
    let guard = edda_ingestion::begin_acquisition(
        &mut restored,
        &target_resources.policy.source_root.join("pre-review"),
        &target_resources.policy.staging_root.join("pre-review"),
        67108864,
        60,
    )
    .await?;
    ensure!(
        broad::begin(
            &mut restored,
            &sha,
            partial.revision,
            None,
            Some(pending.id),
            &guard
        )
        .await
        .is_err(),
        "restored run started before explicit review"
    );
    edda_ingestion::finish_acquisition(&mut restored, guard).await?;
    ensure!(edda_ingestion::observe_resources(&mut restored).await?["allowed"] == true);
    for (fence, hash) in [
        (pending.fence + 1, pending.plan_sha256.clone()),
        (pending.fence, "f".repeat(64)),
    ] {
        ensure!(
            broad_restore::review_restored(&mut restored, pending.id, fence, &hash)
                .await
                .is_err()
        );
    }
    ensure!(
        broad_restore::review_restored(
            &mut restored,
            complete.id,
            complete.fence,
            &complete.plan_sha256
        )
        .await
        .is_err()
    );
    let mut review = command(&target, &target_db).await?;
    review.args([
        "review-restored",
        "--run-id",
        &pending.id.to_string(),
        "--expected-fence",
        &pending.fence.to_string(),
        "--expected-plan-sha256",
        &pending.plan_sha256,
    ]);
    let reviewed: Value = serde_json::from_slice(&run(review, true).await?.stdout)?;
    ensure!(
        reviewed["started"] == false
            && reviewed["reserved_resources"] == false
            && reviewed["original_resource_policy_revision"] == 1
            && reviewed["resource_policy_revision"] == 2
    );
    ensure!(
        broad_restore::review_restored(
            &mut restored,
            pending.id,
            pending.fence,
            &pending.plan_sha256
        )
        .await
        .is_err(),
        "stale review retried as a fresh transition"
    );
    let reviewed = broad::read(&mut restored, pending.id).await?;
    ensure!(
        !reviewed.restore_review_required
            && reviewed.resume_resource_policy_revision == Some(2)
            && reviewed.plan_sha256 == partial.plan_sha256
            && reviewed.progress == partial.progress
    );
    let reservations: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.resource_reservation")
            .fetch_one(&mut restored)
            .await?;
    ensure!(reservations == 0, "review reserved execution resources");
    let target_input = target_resources
        .policy
        .source_root
        .join("explicitly-reverified.json");
    ensure!(!target_input.exists());
    fs::copy(&input_path, &target_input)?;
    scan(
        &target,
        &target_db,
        &target_resources,
        &target_input,
        &sha,
        "resumed",
        Some(partial.id),
        true,
    )
    .await?;
    let finished = broad::read(&mut restored, partial.id).await?;
    ensure!(
        finished.state == "complete"
            && finished.progress.committed_records == 2
            && finished.progress.committed_chunks == 2
            && finished.fence > reviewed.fence
            && finished.plan_sha256 == partial.plan_sha256
    );
    ensure!(
        row(&mut restored, complete.id).await? == complete_before
            && projection(&mut restored).await?.as_array().unwrap().len() == 3
    );
    let first:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id JOIN edda_catalog.system_catalog s ON s.id=b.system_id WHERE s.system_address=42").fetch_one(&mut restored).await?;
    ensure!(first == 1, "zero replay duplicated committed body detail");
    let closed: bool = sqlx::query_scalar(
        "SELECT NOT pg_catalog.has_database_privilege($1,current_database(),'CONNECT')",
    )
    .bind(&roles.public_reader)
    .fetch_one(&mut restored)
    .await?;
    ensure!(closed);
    let mut mismatch: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
    mismatch["broad"]["sha256"] = json!("f".repeat(64));
    fs::write(bundle.join("manifest.json"), serde_json::to_vec(&mismatch)?)?;
    let failed_db = target.create_database().await?;
    let mut failed = failed_db.connect().await?;
    let failed_raw = target.root().join("failed-broad-quarantine");
    let error = backup::restore(
        &mut failed,
        &RestoreOptions {
            local: local(&target),
            bundle_dir: bundle,
            archive_dir: failed_raw.clone(),
            limits: BackupLimits::default(),
        },
    )
    .await
    .unwrap_err();
    ensure!(
        error
            .to_string()
            .contains("restored Broad snapshot differs")
            && failed_raw.join(".restore-incomplete").is_file(),
        "Broad checkpoint mismatch escaped durable restore quarantine"
    );
    let closed: bool = sqlx::query_scalar(
        "SELECT NOT pg_catalog.has_database_privilege($1,current_database(),'CONNECT')",
    )
    .bind(&roles.public_reader)
    .fetch_one(&mut failed)
    .await?;
    ensure!(
        closed,
        "failed Broad postflight opened target service access"
    );
    source.assert_storage_bound()?;
    target.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned PG legacy format1 empty Broad22 schema compatibility proof"]
async fn old_format1_empty_broad22_restores_without_silent_migration() -> Result<()> {
    let source = IsolatedPostgres::start().await?;
    let source_db = source.create_database().await?;
    let mut db = source_db.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let roles = RoleSet::with_prefix(source_db.name());
    edda_runtime::configure_roles(&mut db, &roles).await?;
    sqlx::raw_sql("ALTER TABLE edda_ingestion.broad_scan_run DROP COLUMN restore_review_required,DROP COLUMN resume_resource_policy_revision;DELETE FROM edda_catalog.schema_migration WHERE version=26").execute(&mut db).await?;
    let bundle = source.root().join("legacy-bundle");
    backup::backup(
        &mut db,
        &BackupOptions {
            local: local(&source),
            archive_dir: archive(&source)?,
            output_dir: bundle.clone(),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    let mut manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
    manifest["format_version"] = json!(1);
    manifest.as_object_mut().unwrap().remove("broad");
    fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
    let target = IsolatedPostgres::start().await?;
    let target_db = target.create_database().await?;
    let mut db = target_db.connect().await?;
    let result = backup::restore(
        &mut db,
        &RestoreOptions {
            local: local(&target),
            bundle_dir: bundle,
            archive_dir: target.root().join("legacy-raw"),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    ensure!(result["status"] == "restored_offline" && result["broad_recovery"]["runs"] == 0);
    let row=sqlx::query("SELECT EXISTS(SELECT 1 FROM edda_catalog.schema_migration WHERE version=26) AS migrated,EXISTS(SELECT 1 FROM pg_catalog.pg_attribute WHERE attrelid='edda_ingestion.broad_scan_run'::pg_catalog.regclass AND attname='restore_review_required' AND NOT attisdropped) AS added").fetch_one(&mut db).await?;
    ensure!(!row.get::<bool, _>("migrated") && !row.get::<bool, _>("added"));
    Ok(())
}
