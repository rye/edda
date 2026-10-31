#![cfg(unix)]
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
#[path = "backup_commander_support/service_connect.rs"]
mod service_connect;
use anyhow::{Context, Result, bail, ensure};
use edda_commander::{
    ApiAuthority, CheckpointBounds, CommanderProfile, CommanderRoles, OnlineArchive, ReceiptStage,
    StoredRecord,
};
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{
    RoleSet,
    backup::{BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore},
};
use edda_test_support::IsolatedPostgres;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

fn local(cluster: &IsolatedPostgres) -> LocalTools {
    LocalTools {
        bin_dir: cluster.bin_dir().to_owned(),
        socket_dir: cluster.socket_dir(),
        same_host_untunneled_unix_socket: true,
    }
}
fn profile() -> Result<CommanderProfile> {
    Ok(CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("synthetic-collector")?,
        stream_id: "synthetic-stream".into(),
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
fn record(sequence: u64, raw_line: &str, nul_file_id: bool) -> StoredRecord {
    let file_id = if nul_file_id {
        "private\0source"
    } else {
        "private-source"
    }
    .to_owned();
    let byte_offset = sequence * 4096;
    StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, byte_offset, raw_line),
            file_id,
            byte_offset,
            raw_line: raw_line.into(),
        },
        received_at_unix: 100 + sequence,
    }
}
fn raw_archive(root: &Path, profile: &CommanderProfile, nul: bool) -> Result<private::Archive> {
    let archive = private::Archive::new(
        root,
        "commander-raw",
        profile.collector_id.as_str(),
        &profile.stream_id,
    )?;
    for path in [
        &archive.path,
        &archive.path.join("records"),
        &archive.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&archive.path.join("store.lock"), b"")?;
    private::private_write(
        &archive.legacy_path(1),
        &serde_json::to_vec(&record(
            1,
            "{\"event\":\"Location\",\"SystemAddress\":18446744073709551615,\"StarSystem\":\"PRIVATE restore origin\",\"StarPos\":[1,2,3]}\r\n",
            nul,
        ))?,
    )?;
    Ok(archive)
}
async fn checkpoint(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('checkpoints',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(c) ORDER BY generation_id) FROM edda_commander.checkpoint c),'extents',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(e) ORDER BY first_sequence) FROM edda_commander.receipt_extent e),'progress',(SELECT pg_catalog.to_jsonb(p) FROM edda_commander.progress p))")
        .fetch_one(db).await?)
}
async fn refused(
    db: &mut PgConnection,
    cluster: &IsolatedPostgres,
    archive: &Path,
    label: &str,
) -> Result<()> {
    let output = cluster.root().join(label);
    ensure!(
        backup(
            db,
            &BackupOptions {
                local: local(cluster),
                archive_dir: archive.to_owned(),
                output_dir: output.clone(),
                limits: BackupLimits::default(),
            }
        )
        .await
        .is_err(),
        "unsafe source was accepted: {label}"
    );
    ensure!(!output.exists(), "refused source published a bundle");
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated prepared SQL authority backup, raw/checkpoint equality and inert quarantine restore"]
async fn prepared_commander_restores_exact_private_state_without_activating_authority() -> Result<()>
{
    for mirror in [false, true] {
        let source = IsolatedPostgres::start().await?;
        let database = source.create_database().await?;
        let mut db = database.connect().await?;
        edda_runtime::migrate(&mut db).await?;
        let public = RoleSet::with_prefix(database.name());
        edda_runtime::configure_roles(&mut db, &public).await?;
        sqlx::query(&format!("ALTER ROLE {} LOGIN", public.public_reader))
            .execute(&mut db)
            .await?;
        let profile = profile()?;
        let roles = CommanderRoles::with_prefix(database.name());
        edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
        let archive = raw_archive(source.root(), &profile, !mirror)?;
        edda_commander::bootstrap_archive(&mut db, &archive.path, 60).await?;
        let generation = edda_commander::new_generation(&mut db, 1, 1).await?;
        edda_commander::replay_generation(&mut db, &archive.path, generation, 60).await?;
        edda_commander::activate_runtime_generation(&mut db, generation, None).await?;
        let authority = edda_commander::prepare_api(&mut db, &archive.path, 60).await?;
        let marker = fs::read(archive.path.join(".commander-authority"))?;
        let login = format!("{}_writer", database.name());
        sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {} TO {login}", roles.ingest)).execute(&mut db).await?;
        let mut writer = PgConnection::connect_with(&database.options().username(&login)).await?;
        let online = OnlineArchive::open(&mut writer, &archive.path, &authority).await?;
        refused(&mut db, &source, &archive.path, "active-refused").await?;
        let records = [
            record(
                2,
                "{\"event\":\"Materials\",\"Raw\":[{\"Name\":\"polonium\",\"Count\":18446744073709551615}],\"Manufactured\":[],\"Encoded\":[]}\n",
                !mirror,
            ),
            record(
                3,
                "{\"event\":\"FutureOpaque\",\"value\":18446744073709551615,\"escaped\":\"\\u0000\"}\n",
                !mirror,
            ),
        ];
        ensure!(
            online
                .append_with_hook(&mut writer, &records, |stage| {
                    if stage == ReceiptStage::Prepared {
                        bail!("owned prepared-boundary interruption");
                    }
                    Ok(())
                })
                .await
                .is_err()
        );
        online.close(&mut writer).await?;
        writer.close().await?;
        refused(&mut db, &source, &archive.path, "pending-refused").await?;
        let mut writer = PgConnection::connect_with(&database.options().username(&login)).await?;
        let online = OnlineArchive::open(&mut writer, &archive.path, &authority).await?;
        online.recover(&mut writer).await?;
        ensure!(
            online
                .append_with_hook(&mut writer, &records, |stage| {
                    if stage == ReceiptStage::SqlCommitted {
                        bail!("owned committed-intent interruption");
                    }
                    Ok(())
                })
                .await
                .is_err()
        );
        online.close(&mut writer).await?;
        writer.close().await?;
        refused(&mut db, &source, &archive.path, "intent-refused").await?;
        let mut writer = PgConnection::connect_with(&database.options().username(&login)).await?;
        let online = OnlineArchive::open(&mut writer, &archive.path, &authority).await?;
        ensure!(online.recover(&mut writer).await?["status"] == "confirmed_committed");
        online.tick(&mut writer).await?;
        online.close(&mut writer).await?;
        writer.close().await?;
        let scratch = archive.path.join("..commander-authority.pending");
        private::private_write(&scratch, b"owned unfinished scratch")?;
        refused(&mut db, &source, &archive.path, "scratch-refused").await?;
        fs::remove_file(scratch)?;
        if mirror {
            edda_private_journal::migrate(&mut db).await?;
            let mut index = edda_private_journal::ArchiveIndex::scan(&archive.path, 1000)?;
            edda_private_journal::project_once(&mut db, &mut index, 256).await?;
        }
        let context = edda_commander::read_runtime_context(&mut db, &profile.checkpoint)
            .await?
            .context("source context absent")?;
        ensure!(context.projection.processed_through == 3);
        let source_checkpoint = checkpoint(&mut db).await?;
        // A source service credential is not part of the bound capability set.
        // Even a harmless explicit database CONNECT grant is refused in this slice.
        sqlx::query(&format!(
            "GRANT CONNECT ON DATABASE {} TO {login}",
            database.name()
        ))
        .execute(&mut db)
        .await?;
        refused(&mut db, &source, &archive.path, "service-acl-refused").await?;
        sqlx::query(&format!(
            "REVOKE CONNECT ON DATABASE {} FROM {login}",
            database.name()
        ))
        .execute(&mut db)
        .await?;
        let bundle = source.root().join("bundle");
        backup(
            &mut db,
            &BackupOptions {
                local: local(&source),
                archive_dir: archive.path.clone(),
                output_dir: bundle.clone(),
                limits: BackupLimits::default(),
            },
        )
        .await?;
        let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
        ensure!(
            manifest["format_version"] == 3
                && manifest["commander"]["indexed_records"] == 3
                && manifest["source_reader_login"] == true
        );
        ensure!(manifest["mirror"]["present"] == mirror);
        ensure!(
            !bundle.join("archive/store.lock").exists()
                && !bundle.join("archive/.restore-incomplete").exists()
        );
        ensure!(fs::read(bundle.join("archive/.commander-authority"))? == marker);
        ensure!(
            manifest["commander"]["migrations"]
                .as_array()
                .context("commander migrations missing")?
                .iter()
                .map(|m| m["version"].as_i64().unwrap())
                .collect::<Vec<_>>()
                == vec![23, 24, 27]
        );

        let target = IsolatedPostgres::start().await?;
        let target_database = target.create_database().await?;
        let mut restored = target_database.connect().await?;
        let restored_path = target.root().join("restored-commander");
        let report = restore(
            &mut restored,
            &RestoreOptions {
                local: local(&target),
                bundle_dir: bundle.clone(),
                archive_dir: restored_path.clone(),
                limits: BackupLimits::default(),
            },
        )
        .await?;
        ensure!(
            report["status"] == "restored_commander_quarantined"
                && report["commander_rebind_required"] == true
                && report["quarantine_marker_retained"] == true
                && report["activated"] == false
        );
        ensure!(
            fs::read(restored_path.join(".commander-authority"))? == marker
                && restored_path.join(".restore-incomplete").exists()
        );
        let copied: ApiAuthority =
            serde_json::from_slice(&fs::read(restored_path.join(".commander-authority"))?)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(restored_path.join("store.lock"))?;
        ensure!(
            copied.verify_archive(&restored_path, &lock).is_err(),
            "copied physical identity unexpectedly rebound"
        );
        ensure!(
            OnlineArchive::open(&mut restored, &restored_path, &copied)
                .await
                .is_err()
        );
        ensure!(edda_private_journal::ArchiveIndex::scan(&restored_path, 1000).is_err());
        let target_context =
            edda_commander::read_runtime_context(&mut restored, &profile.checkpoint)
                .await?
                .context("restored context absent")?;
        ensure!(
            serde_json::to_value(&target_context.projection)?
                == serde_json::to_value(&context.projection)?
        );
        ensure!(
            checkpoint(&mut restored).await? == source_checkpoint,
            "private receipt/checkpoint bytes changed"
        );
        for role in public
            .names()
            .into_iter()
            .chain(roles.names().map(str::to_owned))
        {
            let inert: bool = sqlx::query_scalar("SELECT NOT rolcanlogin AND NOT rolsuper AND NOT rolcreatedb AND NOT rolcreaterole AND NOT rolreplication AND NOT rolbypassrls FROM pg_catalog.pg_roles WHERE rolname=$1").bind(&role).fetch_one(&mut restored).await?;
            ensure!(inert);
            let connect: bool = sqlx::query_scalar("SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),'CONNECT')").bind(role).fetch_one(&mut restored).await?;
            ensure!(!connect, "restored capability obtained database CONNECT");
        }
        ensure!(
            !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)"
            )
            .bind(&login)
            .fetch_one(&mut restored)
            .await?
        );
        if !mirror {
            let mut malformed = manifest.clone();
            malformed["commander"]["roles"]["owner"] = serde_json::to_value(&public.catalog_owner)?;
            private::private_write(
                &bundle.join("manifest.json"),
                &serde_json::to_vec(&malformed)?,
            )?;
            let alias_database = target.create_database().await?;
            let mut alias = alias_database.connect().await?;
            let alias_path = target.root().join("refused-alias");
            ensure!(
                restore(
                    &mut alias,
                    &RestoreOptions {
                        local: local(&target),
                        bundle_dir: bundle.clone(),
                        archive_dir: alias_path.clone(),
                        limits: BackupLimits::default(),
                    }
                )
                .await
                .is_err(),
                "private/public owner alias was accepted"
            );
            ensure!(
                !alias_path.exists(),
                "invalid role alias published raw authority"
            );
            ensure!(
                !sqlx::query_scalar::<_, bool>(
                    "SELECT pg_catalog.to_regnamespace('edda_commander') IS NOT NULL"
                )
                .fetch_one(&mut alias)
                .await?
            );

            let mut mismatched = manifest.clone();
            mismatched["commander"]["metadata_sha256"] = serde_json::Value::String("0".repeat(64));
            private::private_write(
                &bundle.join("manifest.json"),
                &serde_json::to_vec(&mismatched)?,
            )?;
            let failed_database = target.create_database().await?;
            let mut failed = failed_database.connect().await?;
            let failed_path = target.root().join("postflight-quarantined");
            let failure = restore(
                &mut failed,
                &RestoreOptions {
                    local: local(&target),
                    bundle_dir: bundle.clone(),
                    archive_dir: failed_path.clone(),
                    limits: BackupLimits::default(),
                },
            )
            .await;
            ensure!(
                failure.is_err(),
                "mismatched private SQL/raw snapshot was accepted"
            );
            ensure!(
                failed_path.join(".restore-incomplete").exists(),
                "failed postflight lost durable quarantine"
            );
            ensure!(
                OnlineArchive::open(&mut failed, &failed_path, &copied)
                    .await
                    .is_err()
            );
            for role in public
                .names()
                .into_iter()
                .chain(roles.names().map(str::to_owned))
            {
                ensure!(!sqlx::query_scalar::<_, bool>("SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),'CONNECT')").bind(role).fetch_one(&mut failed).await?);
            }
            private::private_write(
                &bundle.join("manifest.json"),
                &serde_json::to_vec(&manifest)?,
            )?;
        }
        source.assert_storage_bound()?;
        target.assert_storage_bound()?;
    }
    Ok(())
}
