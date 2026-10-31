#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{
    configure_commander_profile, rebind_commander_physical, rebind_commander_physical_with_hook,
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{
    Connection, PgConnection,
    postgres::{PgConnectOptions, PgSslMode},
};
use std::{fs, io::Write, path::Path, time::Duration};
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
fn record(sequence: u64, value: Value) -> StoredRecord {
    let file_id = "owned\0fixture".to_owned();
    let byte_offset = sequence * 4096;
    let raw_line = format!("{value}\n");
    StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100,
    }
}
fn limits() -> RebindLimits {
    RebindLimits {
        max_files: 64,
        max_records: 100,
        max_archive_bytes: 1048576,
        max_seconds: 60,
    }
}
#[tokio::test]
#[ignore = "subprocess worker for owned physical rebind crash-boundary proof"]
async fn physical_rebind_crash_worker() -> Result<()> {
    let Ok(root) = std::env::var("EDDA_REBIND_ROOT") else {
        return Ok(());
    };
    let socket = std::env::var("EDDA_REBIND_SOCKET")?;
    let database = std::env::var("EDDA_REBIND_DATABASE")?;
    let options = PgConnectOptions::new_without_pgpass()
        .host(&socket)
        .socket(&socket)
        .port(55432)
        .username("edda_fixture_admin")
        .password("")
        .database(&database)
        .ssl_mode(PgSslMode::Disable)
        .options([
            ("search_path", "pg_catalog,public"),
            ("statement_timeout", "5000"),
            ("lock_timeout", "500"),
        ]);
    let mut db = PgConnection::connect_with(&options).await?;
    let expected: ApiAuthority =
        serde_json::from_slice(&fs::read(std::env::var("EDDA_REBIND_EXPECTED")?)?)?;
    let q = fs::read(std::env::var("EDDA_REBIND_QUARANTINE")?)?;
    let stop = std::env::var("EDDA_REBIND_STAGE")?;
    rebind_commander_physical_with_hook(
        &mut db,
        Path::new(&root),
        &expected,
        &q,
        &limits(),
        |stage| {
            if format!("{stage:?}") == stop {
                std::process::exit(47)
            }
            Ok(())
        },
    )
    .await?;
    anyhow::bail!("worker did not reach requested physical rebind boundary")
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL seven-owned-process crash windows and immutable checkpoint epoch proof"]
async fn physical_rebind_survives_every_durable_boundary_without_reducing_deltas_twice()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("fixture")?,
        stream_id: "owned-stream".into(),
        max_history_records: 100,
        max_raw_bytes: 1048576,
        max_archive_bytes: 1048576,
        max_artifacts: 64,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 32,
            max_material_name_bytes: 64,
            max_exploration_systems: 32,
            max_exploration_bodies_per_system: 32,
            max_warning_codes: 32,
        },
    };
    configure_commander_profile(
        &mut db,
        &profile,
        &CommanderRoles::with_prefix(database.name()),
    )
    .await?;
    let original = cluster.root().join("original");
    directory(&original)?;
    directory(&original.join("records"))?;
    directory(&original.join("batches"))?;
    write(&original.join("store.lock"), b"")?;
    write(
        &original.join("enrollment.json"),
        br#"{"collector_id":"fixture","stream_id":"owned-stream"}"#,
    )?;
    let records = [
        record(
            1,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":10}]}),
        ),
        record(
            2,
            json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3}),
        ),
        record(
            3,
            json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[1,2,3]}),
        ),
    ];
    for row in &records {
        write(
            &original
                .join("records")
                .join(format!("{:020}.json", row.record.sequence)),
            &serde_json::to_vec(row)?,
        )?;
    }
    bootstrap_archive(&mut db, &original, 60).await?;
    let generation = new_generation(&mut db, 1, 1).await?;
    replay_generation(&mut db, &original, generation, 60).await?;
    activate_runtime_generation(&mut db, generation, None).await?;
    let previous = prepare_api(&mut db, &original, 60).await?;
    let initial = read_generation(&mut db, generation)
        .await?
        .context("initial checkpoint missing")?;
    ensure!(
        initial.projection.material_inventory["Raw"]["polonium"] == 13,
        "seed delta failed"
    );
    let old_bytes: Vec<u8> = sqlx::query_scalar(
        "SELECT state_bytes FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid",
    )
    .bind(generation.to_string())
    .fetch_one(&mut db)
    .await?;
    let database_acl:Option<String>=sqlx::query_scalar("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut db).await?;
    let target = cluster.root().join("restored");
    directory(&target)?;
    for folder in ["records", "batches"] {
        directory(&target.join(folder))?;
        for entry in fs::read_dir(original.join(folder))? {
            let entry = entry?;
            fs::copy(entry.path(), target.join(folder).join(entry.file_name()))?;
        }
    }
    for name in ["enrollment.json", ".commander-authority"] {
        fs::copy(original.join(name), target.join(name))?;
    }
    write(&target.join("store.lock"), b"")?;
    let q = format!("edda-restore-v1:{}\n", uuid::Uuid::new_v4()).into_bytes();
    write(&target.join(".restore-incomplete"), &q)?;
    std::fs::File::open(&target)?.sync_all()?;
    let expected_path = cluster.root().join("expected-authority.json");
    write(&expected_path, &serde_json::to_vec(&previous)?)?;
    let q_path = cluster.root().join("expected-quarantine");
    write(&q_path, &q)?;
    let mut operation = None;
    for stage in [
        RebindStage::IntentSynced,
        RebindStage::Prepared,
        RebindStage::Applied,
        RebindStage::AuthoritySynced,
        RebindStage::Verified,
        RebindStage::IntentCleared,
        RebindStage::QuarantineCleared,
    ] {
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::process::Command::new(std::env::current_exe()?)
                .args([
                    "--ignored",
                    "--exact",
                    "physical_rebind_crash_worker",
                    "--nocapture",
                ])
                .env_clear()
                .env("EDDA_REBIND_ROOT", &target)
                .env("EDDA_REBIND_SOCKET", cluster.socket_dir())
                .env("EDDA_REBIND_DATABASE", database.name())
                .env("EDDA_REBIND_EXPECTED", &expected_path)
                .env("EDDA_REBIND_QUARANTINE", &q_path)
                .env("EDDA_REBIND_STAGE", format!("{stage:?}"))
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        ensure!(
            output.stderr.len() <= 16384 && output.status.code() == Some(47),
            "owned process failed before {stage:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if stage != RebindStage::QuarantineCleared {
            ensure!(
                fs::read(target.join(".restore-incomplete"))? == q,
                "quarantine cleared before durable postflight"
            );
        } else {
            ensure!(
                !target.join(".restore-incomplete").exists(),
                "final quarantine remains"
            );
        }
        let value: Value = if target.join(".commander-rebind-intent").exists() {
            serde_json::from_slice(&fs::read(target.join(".commander-rebind-intent"))?)?
        } else {
            sqlx::query_scalar("SELECT intent FROM edda_commander.physical_rebind WHERE singleton")
                .fetch_one(&mut db)
                .await?
        };
        let id = value["operation_id"]
            .as_str()
            .context("frozen operation missing")?
            .to_owned();
        ensure!(
            operation.as_ref().is_none_or(|old| old == &id),
            "retry minted a second operation"
        );
        operation = Some(id);
        if stage == RebindStage::Applied {
            let next: ApiAuthority = serde_json::from_value(value["next"].clone())?;
            let bytes = serde_json::to_vec(&next)?;
            write(
                &target.join(".commander-rebind-authority.pending"),
                &bytes[..bytes.len() / 2],
            )?;
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.generation")
            .fetch_one(&mut db)
            .await?;
        ensure!(
            count
                == if matches!(stage, RebindStage::IntentSynced | RebindStage::Prepared) {
                    1
                } else {
                    2
                },
            "retry duplicated or lost generation"
        );
        let context = read_runtime_context(&mut db, &profile.checkpoint)
            .await?
            .context("checkpoint disappeared")?;
        ensure!(
            context.projection.material_inventory["Raw"]["polonium"] == 13
                && context.projection.processed_through == 3,
            "epoch rotation reapplied raw deltas"
        );
    }
    let outcome = rebind_commander_physical(&mut db, &target, &previous, &q, &limits()).await?;
    ensure!(
        Some(outcome.operation_id.to_string()) == operation
            && outcome.authority.authority_id != previous.authority_id
            && outcome.authority.generation_id != previous.generation_id
            && !outcome.services_activated,
        "completed retry changed epoch or activated a service"
    );
    let cloned: Vec<u8> = sqlx::query_scalar(
        "SELECT state_bytes FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid",
    )
    .bind(outcome.authority.generation_id.to_string())
    .fetch_one(&mut db)
    .await?;
    ensure!(
        cloned == old_bytes,
        "new checkpoint was not an exact immutable clone"
    );
    ensure!(sqlx::query_scalar::<_,Option<String>>("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut db).await?==database_acl,"rebind granted database access");
    ensure!(
        OnlineArchive::open(&mut db, &original, &previous)
            .await
            .is_err(),
        "old physical root/token reconnected after rotation"
    );
    let archive = OnlineArchive::open(&mut db, &target, &outcome.authority).await?;
    archive
        .append(
            &mut db,
            &[record(
                4,
                json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
            )],
        )
        .await?;
    archive.tick(&mut db).await?;
    ensure!(
        read_runtime_context(&mut db, &profile.checkpoint)
            .await?
            .context("resumed checkpoint missing")?
            .projection
            .material_inventory["Raw"]["polonium"]
            == 15,
        "post-rebind receipt replayed old delta or lost new delta"
    );
    archive.close(&mut db).await?;
    for row in records {
        let name = format!("{:020}.json", row.record.sequence);
        ensure!(
            fs::read(original.join("records").join(&name))?
                == fs::read(target.join("records").join(name))?,
            "physical rebind changed raw bytes"
        );
    }
    cluster.assert_storage_bound()?;
    Ok(())
}
