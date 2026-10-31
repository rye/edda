#![cfg(unix)]
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Context, Result, ensure};
use edda_commander::{
    BackupSnapshot, CheckpointBounds, CommanderProfile, CommanderRoles, OnlineArchive,
    RebindLimits, StoredRecord,
};
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{
    RoleSet,
    backup::{BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore},
    rebind_commander_physical,
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

struct Current {
    cluster: IsolatedPostgres,
    db: PgConnection,
    root: PathBuf,
}
fn local(cluster: &IsolatedPostgres) -> LocalTools {
    LocalTools {
        bin_dir: cluster.bin_dir().to_owned(),
        socket_dir: cluster.socket_dir(),
        same_host_untunneled_unix_socket: true,
    }
}
fn record(sequence: u64, event: Value) -> StoredRecord {
    let raw_line = format!("{}\r\n", serde_json::to_string(&event).unwrap());
    let file_id = "private\0backup-rebind".to_owned();
    let byte_offset = sequence * 4096;
    StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100 + sequence,
    }
}
async fn private_state(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('raw',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(r) ORDER BY source_sequence) FROM edda_commander.raw_index r),'artifacts',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(a) ORDER BY kind,key) FROM edda_commander.artifact a),'extents',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(e) ORDER BY first_sequence) FROM edda_commander.receipt_extent e),'active_checkpoint',(SELECT pg_catalog.to_jsonb(c)-'generation_id' FROM edda_commander.checkpoint c JOIN edda_commander.progress p ON p.active_generation=c.generation_id WHERE p.singleton))").fetch_one(db).await?)
}
#[tokio::test]
#[ignore = "explicit isolated actual pg_dump/restore v3, physical rebind28 and recapture acceptance"]
async fn restored_rebound_authority_can_advance_and_be_backed_up_again_without_activation()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let public = RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut db, &public).await?;
    let roles = CommanderRoles::with_prefix(database.name());
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("backup-rebind")?,
        stream_id: "backup-rebind-stream".into(),
        max_history_records: 100,
        max_raw_bytes: 1048576,
        max_archive_bytes: 2097152,
        max_artifacts: 100,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 32,
            max_material_name_bytes: 128,
            max_exploration_systems: 32,
            max_exploration_bodies_per_system: 32,
            max_warning_codes: 64,
        },
    };
    edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
    let archive = private::Archive::new(
        cluster.root(),
        "source",
        "backup-rebind",
        "backup-rebind-stream",
    )?;
    for path in [
        &archive.path,
        &archive.path.join("records"),
        &archive.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&archive.path.join("store.lock"), b"")?;
    for stored in [
        record(
            1,
            json!({"event":"Location","SystemAddress":u64::MAX,"StarSystem":"PRIVATE backup rebind","StarPos":[1,2,3]}),
        ),
        record(
            2,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}],"Manufactured":[],"Encoded":[]}),
        ),
    ] {
        private::private_write(
            &archive.legacy_path(stored.record.sequence),
            &serde_json::to_vec(&stored)?,
        )?;
    }
    edda_commander::bootstrap_archive(&mut db, &archive.path, 60).await?;
    let generation = edda_commander::new_generation(&mut db, 1, 1).await?;
    edda_commander::replay_generation(&mut db, &archive.path, generation, 60).await?;
    edda_commander::activate_runtime_generation(&mut db, generation, None).await?;
    edda_commander::prepare_api(&mut db, &archive.path, 60).await?;
    let mut current = Current {
        cluster,
        db,
        root: archive.path,
    };
    let limits = RebindLimits {
        max_files: 100,
        max_records: 100,
        max_archive_bytes: 2097152,
        max_seconds: 60,
    };
    for round in 0..2 {
        let expected_state = private_state(&mut current.db).await?;
        let expected_context =
            edda_commander::read_runtime_context(&mut current.db, &profile.checkpoint)
                .await?
                .context("source context missing")?;
        let bundle = current.cluster.root().join("bundle");
        backup(
            &mut current.db,
            &BackupOptions {
                local: local(&current.cluster),
                archive_dir: current.root.clone(),
                output_dir: bundle.clone(),
                limits: BackupLimits::default(),
            },
        )
        .await?;
        let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
        let snapshot: BackupSnapshot = serde_json::from_value(manifest["commander"].clone())?;
        ensure!(manifest["format_version"] == 3 && snapshot.generation_count == round + 1);
        ensure!(snapshot.migrations.iter().any(|m| m.version == 28) == (round == 1));
        let target = IsolatedPostgres::start().await?;
        let database = target.create_database().await?;
        let mut restored = database.connect().await?;
        let root = target.root().join("restored");
        let report = restore(
            &mut restored,
            &RestoreOptions {
                local: local(&target),
                bundle_dir: bundle,
                archive_dir: root.clone(),
                limits: BackupLimits::default(),
            },
        )
        .await?;
        ensure!(
            report["status"] == "restored_commander_quarantined" && report["activated"] == false
        );
        let quarantine = fs::read(root.join(".restore-incomplete"))?;
        ensure!(
            quarantine
                == format!(
                    "edda-restore-v1:{}\n",
                    manifest["backup_id"]
                        .as_str()
                        .context("backup ID missing")?
                )
                .as_bytes()
        );
        ensure!(private_state(&mut restored).await? == expected_state);
        ensure!(
            OnlineArchive::open(&mut restored, &root, &snapshot.authority)
                .await
                .is_err()
        );
        let acl:Option<String>=sqlx::query_scalar("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut restored).await?;
        let outcome = rebind_commander_physical(
            &mut restored,
            &root,
            &snapshot.authority,
            &quarantine,
            &limits,
        )
        .await?;
        ensure!(
            outcome.quarantine_cleared
                && !outcome.services_activated
                && !root.join(".restore-incomplete").exists()
        );
        ensure!(
            outcome.authority.authority_id != snapshot.authority.authority_id
                && outcome.authority.generation_id != snapshot.authority.generation_id
        );
        ensure!(
            private_state(&mut restored).await? == expected_state,
            "rebind changed canonical input or checkpoint bytes"
        );
        let context = edda_commander::read_runtime_context(&mut restored, &profile.checkpoint)
            .await?
            .context("restored context missing")?;
        ensure!(
            serde_json::to_value(context.projection)?
                == serde_json::to_value(expected_context.projection)?
        );
        ensure!(sqlx::query_scalar::<_,Option<String>>("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut restored).await?==acl);
        for role in public
            .names()
            .into_iter()
            .chain(roles.names().map(str::to_owned))
        {
            ensure!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT NOT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1"
                )
                .bind(&role)
                .fetch_one(&mut restored)
                .await?
            );
            ensure!(!sqlx::query_scalar::<_,bool>("SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),'CONNECT')").bind(&role).fetch_one(&mut restored).await?);
        }
        let online = OnlineArchive::open(&mut restored, &root, &outcome.authority).await?;
        if round == 0 {
            let delta = record(
                3,
                json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
            );
            online
                .append(&mut restored, std::slice::from_ref(&delta))
                .await?;
            online.tick(&mut restored).await?;
            ensure!(
                serde_json::to_value(edda_commander::lookup_receipts(&mut restored, &[3]).await?)?
                    == serde_json::to_value(vec![edda_commander::record_metadata(&delta, 0)?])?
            );
        }
        online.close(&mut restored).await?;
        let context = edda_commander::read_runtime_context(&mut restored, &profile.checkpoint)
            .await?
            .context("advanced context missing")?;
        ensure!(context.projection.material_inventory["Raw"]["polonium"] == 15);
        ensure!(context.projection.processed_through == 3);
        ensure!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_commander.generation")
                .fetch_one(&mut restored)
                .await?
                == i64::from(round) + 2
        );
        target.assert_storage_bound()?;
        current.cluster.assert_storage_bound()?;
        current = Current {
            cluster: target,
            db: restored,
            root,
        };
    }
    current.db.close().await?;
    current.cluster.assert_storage_bound()?;
    Ok(())
}
