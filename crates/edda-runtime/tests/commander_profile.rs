#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{
    CommanderCapability as Capability, RoleSet, audit_commander_profile,
    configure_commander_profile, verify_commander_service,
};
use edda_test_support::IsolatedPostgres;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{fs, io::Write, path::Path};
fn profile() -> Result<CommanderProfile> {
    Ok(CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("fixture")?,
        stream_id: "fixture-stream".into(),
        max_history_records: 1000,
        max_raw_bytes: 1048576,
        max_archive_bytes: 2097152,
        max_artifacts: 100,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 512,
            max_material_name_bytes: 128,
            max_exploration_systems: 128,
            max_exploration_bodies_per_system: 128,
            max_warning_codes: 64,
        },
    })
}
fn directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL commander fixed-scope NOLOGIN profile/actual-login proof"]
async fn commander_scopes_are_separate_narrow_immutable_and_version_fenced() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let public = RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut admin, &public).await?;
    let original: Value = sqlx::query_scalar("SELECT to_jsonb(b) FROM edda_runtime.role_binding b")
        .fetch_one(&mut admin)
        .await?;
    let profile = profile()?;
    let roles = CommanderRoles::with_prefix(database.name());
    configure_commander_profile(&mut admin, &profile, &roles).await?;
    configure_commander_profile(&mut admin, &profile, &roles).await?;
    let ingest_login = format!("{}_cmd_writer", database.name());
    let reader_login = format!("{}_cmd_viewer", database.name());
    let interest_login = format!("{}_cmd_coarse", database.name());
    for (login, cap) in [
        (&ingest_login, &roles.ingest),
        (&reader_login, &roles.reader),
        (&interest_login, &roles.interest),
    ] {
        sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {cap} TO {login}")).execute(&mut admin).await?;
    }
    let mut writer =
        PgConnection::connect_with(&database.options().username(&ingest_login)).await?;
    let mut reader =
        PgConnection::connect_with(&database.options().username(&reader_login)).await?;
    let mut interest =
        PgConnection::connect_with(&database.options().username(&interest_login)).await?;
    for (db, cap) in [
        (&mut writer, Capability::Ingest),
        (&mut reader, Capability::Reader),
        (&mut interest, Capability::Interest),
    ] {
        ensure!(verify_commander_service(db, cap).await?["commander_id"] == "synthetic");
    }
    let root = cluster.root().join("commander-raw");
    directory(&root)?;
    directory(&root.join("records"))?;
    directory(&root.join("batches"))?;
    write(&root.join("store.lock"), b"")?;
    write(
        &root.join("enrollment.json"),
        br#"{"collector_id":"fixture","stream_id":"fixture-stream"}"#,
    )?;
    let raw_line="{\"event\":\"Location\",\"StarSystem\":\"PRIVATE-COMMANDER-PLACE\",\"SystemAddress\":42,\"StarPos\":[1,2,3]}\n".to_string();
    let file_id = "private-source\0id".to_string();
    let stored = StoredRecord {
        record: JournalRecord {
            sequence: 1,
            event_id: event_id(&file_id, 0, &raw_line),
            file_id,
            byte_offset: 0,
            raw_line,
        },
        received_at_unix: 100,
    };
    let bytes = serde_json::to_vec(&stored)?;
    write(&root.join("records/00000000000000000001.json"), &bytes)?;
    let artifact = ArtifactDescriptor {
        kind: "legacy".into(),
        key: "00000000000000000001.json".into(),
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bytes: bytes.len() as u64,
        records: 1,
    };
    index_artifact(&mut writer, &artifact, &[record_metadata(&stored, 0)?]).await?;
    advance_receipt(&mut writer, 256).await?;
    ensure!(
        raw_page(&mut writer, 0, 256)
            .await?
            .as_array()
            .unwrap()
            .len()
            == 1
    );
    bootstrap_archive(&mut admin, &root, 60).await?;
    let generation = new_generation(&mut admin, 1, 1).await?;
    replay_generation(&mut admin, &root, generation, 60).await?;
    activate_generation(&mut admin, generation, None).await?;
    let context = read_runtime_context(&mut reader, &profile.checkpoint)
        .await?
        .context("private context unavailable")?;
    ensure!(
        context
            .projection
            .confirmed_location
            .as_ref()
            .unwrap()
            .system_name
            .as_deref()
            == Some("PRIVATE-COMMANDER-PLACE")
    );
    let coarse: Value =
        sqlx::query_scalar("SELECT to_jsonb(v) FROM edda_commander.active_interest v")
            .fetch_one(&mut interest)
            .await?;
    let coarse_json = serde_json::to_string(&coarse)?;
    ensure!(
        coarse["commander_id"] == "synthetic"
            && !coarse_json.contains("PRIVATE")
            && !coarse_json.contains("file_id")
            && !coarse_json.contains("artifact")
            && !coarse_json.contains("inventory")
    );
    let state = read_generation(&mut admin, generation).await?.unwrap();
    ensure!(
        save_runtime_projection(
            &mut writer,
            generation,
            0,
            &state.prefix_sha256,
            &state.projection,
            &profile.checkpoint
        )
        .await?["status"]
            == "coalesced"
    );
    for sql in [
        "SELECT * FROM edda_commander.raw_index",
        "SELECT * FROM edda_commander.profile",
        "SELECT edda_commander.raw_page(0,256)",
        "SELECT edda_commander.ingest_profile()",
        "UPDATE edda_commander.checkpoint SET state_bytes='raw'::bytea",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut reader).await.is_err(),
            "private reader escaped: {sql}"
        );
    }
    let bad_interest = serde_json::json!({"confirmed_position":{"x":1,"y":2,"z":3,"raw_locator":"forbidden"},"observed_at":null,"received_at_unix":"100"});
    ensure!(sqlx::query("SELECT edda_commander.save_checkpoint($1::text::uuid,'0'::numeric,'1'::numeric,$2,$3,$4,1,1)").bind(generation.to_string()).bind(&state.prefix_sha256).bind(encode_checkpoint(&state.projection,&profile.checkpoint)?).bind(bad_interest).execute(&mut writer).await.is_err(),"closed interest position accepted extra fields");
    for sql in [
        "SELECT * FROM edda_commander.active_context",
        "SELECT * FROM edda_commander.raw_index",
        "SELECT edda_commander.raw_page(0,256)",
        "SELECT edda_commander.ingest_profile()",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut interest).await.is_err(),
            "minimum-interest reader escaped: {sql}"
        );
    }
    for sql in [
        "SELECT * FROM edda_commander.raw_index",
        "DELETE FROM edda_commander.profile",
        "UPDATE edda_commander.checkpoint SET processed_through=0",
        "SELECT edda_commander.new_generation(1,1)",
        "SELECT edda_commander.activate_generation(null,null)",
        "INSERT INTO edda_catalog.system_catalog(system_address) VALUES(999)",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut writer).await.is_err(),
            "ingester escaped closed scope: {sql}"
        );
    }
    let public_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut admin)
        .await?;
    ensure!(
        public_rows == 0,
        "private movement promoted public catalog data"
    );
    // Column-only dormant grants and wrong projection scope are visible to audits;
    // rejection never strips or repairs an operator's unrelated grant.
    sqlx::raw_sql("CREATE SCHEMA edda_other_private;CREATE VIEW edda_other_private.unrelated_raw AS SELECT event_id FROM edda_commander.raw_index").execute(&mut admin).await?;
    sqlx::query(&format!(
        "GRANT SELECT ON edda_other_private.unrelated_raw TO {}",
        roles.reader
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        verify_commander_service(&mut reader, Capability::Reader)
            .await
            .is_err(),
        "dormant unrelated-schema raw view grant escaped audit"
    );
    sqlx::query(&format!(
        "REVOKE SELECT ON edda_other_private.unrelated_raw FROM {}",
        roles.reader
    ))
    .execute(&mut admin)
    .await?;
    sqlx::query(&format!(
        "GRANT SELECT(event_id) ON edda_commander.raw_index TO {}",
        roles.reader
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        verify_commander_service(&mut reader, Capability::Reader)
            .await
            .is_err()
            && configure_commander_profile(&mut admin, &profile, &roles)
                .await
                .is_err()
    );
    let remains: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_column_privilege($1,'edda_commander.raw_index','event_id','SELECT')",
    )
    .bind(&roles.reader)
    .fetch_one(&mut admin)
    .await?;
    ensure!(remains);
    sqlx::query(&format!(
        "REVOKE SELECT(event_id) ON edda_commander.raw_index FROM {}",
        roles.reader
    ))
    .execute(&mut admin)
    .await?;
    sqlx::query(&format!(
        "GRANT SELECT ON edda_commander.active_context TO {}",
        roles.interest
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        verify_commander_service(&mut interest, Capability::Interest)
            .await
            .is_err()
    );
    sqlx::query(&format!(
        "REVOKE SELECT ON edda_commander.active_context FROM {}",
        roles.interest
    ))
    .execute(&mut admin)
    .await?;
    sqlx::query(&format!("ALTER ROLE {} LOGIN", roles.ingest))
        .execute(&mut admin)
        .await?;
    ensure!(
        verify_commander_service(&mut writer, Capability::Ingest)
            .await
            .is_err()
    );
    sqlx::query(&format!("ALTER ROLE {} NOLOGIN", roles.ingest))
        .execute(&mut admin)
        .await?;
    let mut changed = profile.clone();
    changed.commander_id = CommanderId::new("another")?;
    ensure!(
        configure_commander_profile(&mut admin, &changed, &roles)
            .await
            .is_err()
    );
    let mut aliased = roles.clone();
    aliased.owner = public.catalog_owner.clone();
    ensure!(
        configure_commander_profile(&mut admin, &profile, &aliased)
            .await
            .is_err()
    );
    let after: Value = sqlx::query_scalar("SELECT to_jsonb(b) FROM edda_runtime.role_binding b")
        .fetch_one(&mut admin)
        .await?;
    ensure!(
        original == after,
        "optional commander setup changed existing six-role identity binding"
    );
    audit_commander_profile(&mut admin).await?;
    let future = new_generation(&mut admin, 4, 1).await?;
    replay_generation_with(&mut admin, &root, future, 60, |record| {
        Ok(serde_json::from_str(&record.record.raw_line).ok())
    })
    .await?;
    activate_generation(&mut admin, future, Some(generation)).await?;
    ensure!(
        verify_commander_service(&mut writer, Capability::Ingest)
            .await
            .is_err()
            && read_runtime_context(&mut reader, &profile.checkpoint)
                .await
                .is_err(),
        "old runtime accepted future parser semantics"
    );
    cluster.assert_storage_bound()?;
    Ok(())
}
