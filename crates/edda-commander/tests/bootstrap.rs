#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Row;
use std::{fs, io::Write, path::Path};
fn directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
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
fn record(sequence: u64, value: Value) -> StoredRecord {
    raw(sequence, format!("{value}\n"))
}
fn raw(sequence: u64, raw_line: String) -> StoredRecord {
    let file_id = "fixture\0file".to_owned();
    let byte_offset = sequence * 4096;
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
fn archive(path: &Path) -> Result<Vec<std::path::PathBuf>> {
    directory(path)?;
    directory(&path.join("records"))?;
    directory(&path.join("batches"))?;
    write(&path.join("store.lock"), b"")?;
    write(
        &path.join("enrollment.json"),
        br#"{"collector_id":"fixture","stream_id":"fixture-stream"}"#,
    )?;
    let mut rows = vec![
        record(
            1,
            json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[1,2,3],"timestamp":"2026-01-01T00:00:00Z"}),
        ),
        record(
            2,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":10},{"Name":"opaque\u{0}key","Count":1}],"Manufactured":[],"Encoded":[]}),
        ),
    ];
    for sequence in 3..=302 {
        rows.push(record(
            sequence,
            json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":1}),
        ));
    }
    rows.push(raw(303, "{malformed}\n".into()));
    rows.push(raw(
        304,
        "{\"event\":\"FutureOpaque\",\"huge\":184467440737095516160,\"future\":\"\\u0000\"}\n"
            .into(),
    ));
    rows.push(record(305,json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[4,5,6],"timestamp":"2026-01-01T00:01:00Z"})));
    let legacy = path.join("records/00000000000000000001.json");
    write(&legacy, &serde_json::to_vec(&rows[0])?)?;
    let mut files = vec![legacy];
    for chunk in rows[1..].chunks(256) {
        let file = path
            .join("batches")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        write(
            &file,
            &serde_json::to_vec(&json!({"archive_version":1,"records":chunk}))?,
        )?;
        files.push(file);
    }
    Ok(files)
}
async fn material(db: &mut sqlx::PgConnection, bounds: &CheckpointBounds) -> Result<u64> {
    let r = sqlx::query("SELECT state_bytes,state_sha256 FROM edda_commander.active_context")
        .fetch_one(db)
        .await?;
    let p = decode_checkpoint(
        &r.get::<Vec<u8>, _>("state_bytes"),
        &r.get::<String, _>("state_sha256"),
        bounds,
    )?;
    Ok(p.material_inventory["Raw"]["polonium"])
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL offline commander index/checkpoint/replay-generation proof"]
async fn bounded_offline_replay_preserves_raw_and_activates_corrected_state_atomically()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let profile = profile()?;
    configure_profile(&mut db, &profile).await?;
    let root = cluster.root().join("raw");
    let files = archive(&root)?;
    let original = files
        .iter()
        .map(fs::read)
        .collect::<std::io::Result<Vec<_>>>()?;
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("store.lock"))?;
    held.try_lock()?;
    ensure!(
        bootstrap_archive(&mut db, &root, 60).await.is_err(),
        "active raw store accepted for offline bootstrap"
    );
    drop(held);
    ensure!(bootstrap_archive(&mut db, &root, 60).await?["new_indexed_records"] == 305);
    ensure!(bootstrap_archive(&mut db, &root, 60).await?["new_indexed_records"] == 0);
    let live = new_generation(&mut db, 1, 1).await?;
    let proof = replay_generation(&mut db, &root, live, 60).await?;
    ensure!(proof["processed_through"] == "305");
    let checkpoint = read_generation(&mut db, live)
        .await?
        .context("missing initial checkpoint")?;
    ensure!(
        checkpoint.projection.material_inventory["Raw"]["polonium"] == 310
            && checkpoint.projection.material_inventory["Raw"].contains_key("opaque\u{0}key")
            && checkpoint.projection.malformed_events == 1
            && checkpoint.projection.unknown_events == 1
            && checkpoint
                .projection
                .confirmed_location
                .as_ref()
                .unwrap()
                .system_address
                .as_deref()
                == Some("18446744073709551615")
    );
    ensure!(replay_generation(&mut db, &root, live, 60).await?["replayed_records"] == 0);
    let first = activate_generation(&mut db, live, None).await?;
    ensure!(material(&mut db, &profile.checkpoint).await? == 310);
    let corrected = new_generation(&mut db, 4, 1).await?;
    ensure!(
        replay_generation(&mut db, &root, corrected, 60)
            .await
            .is_err(),
        "old runtime parser resumed a future-labeled generation"
    );
    replay_generation_with(&mut db, &root, corrected, 60, |raw| {
        let mut parsed = serde_json::from_str::<Value>(&raw.record.raw_line).ok();
        if let Some(v) = parsed.as_mut()
            && v["event"] == "Materials"
        {
            v["Raw"][0]["Count"] = json!(20);
        }
        Ok(parsed)
    })
    .await?;
    ensure!(
        material(&mut db, &profile.checkpoint).await? == 310,
        "inactive corrected parser leaked into live projection"
    );
    let second = activate_generation(&mut db, corrected, Some(live)).await?;
    ensure!(
        first["source_generation"] != second["source_generation"]
            && material(&mut db, &profile.checkpoint).await? == 320
    );
    ensure!(
        read_runtime_context(&mut db, &profile.checkpoint)
            .await
            .is_err(),
        "old reader interpreted unsupported active parser state"
    );
    let restart = new_generation(&mut db, 1, 1).await?;
    ensure!(
        replay_generation_with(&mut db, &root, restart, 60, |raw| {
            ensure!(raw.record.sequence != 270, "injected replay interruption");
            Ok(serde_json::from_str(&raw.record.raw_line).ok())
        })
        .await
        .is_err()
    );
    ensure!(
        read_generation(&mut db, restart)
            .await?
            .unwrap()
            .projection
            .processed_through
            == 256
    );
    ensure!(material(&mut db, &profile.checkpoint).await? == 320);
    ensure!(replay_generation(&mut db, &root, restart, 60).await?["replayed_records"] == 49);
    ensure!(
        read_generation(&mut db, restart)
            .await?
            .unwrap()
            .projection
            .material_inventory["Raw"]["polonium"]
            == 310,
        "resumed replay applied a delta twice"
    );
    for (file, bytes) in files.iter().zip(&original) {
        ensure!(
            fs::read(file)? == *bytes,
            "bootstrap/replay changed authoritative raw bytes"
        );
    }
    let unknown_reducer = new_generation(&mut db, 1, 2).await?;
    ensure!(
        replay_generation(&mut db, &root, unknown_reducer, 60)
            .await
            .is_err(),
        "old binary replayed an unsupported reducer version"
    );
    let overflow_db = cluster.create_database().await?;
    let mut overflow = overflow_db.connect().await?;
    migrate(&mut overflow).await?;
    let mut small = profile.clone();
    small.profile_id = uuid::Uuid::new_v4();
    small.checkpoint.max_material_items_per_category = 1;
    configure_profile(&mut overflow, &small).await?;
    bootstrap_archive(&mut overflow, &root, 60).await?;
    let generation = new_generation(&mut overflow, 1, 1).await?;
    ensure!(
        replay_generation(&mut overflow, &root, generation, 60)
            .await
            .is_err(),
        "normalized cardinality overflow was silently accepted"
    );
    let retained: i64 = sqlx::query_scalar("SELECT indexed_records FROM edda_commander.progress")
        .fetch_one(&mut overflow)
        .await?;
    ensure!(retained == 305 && read_generation(&mut overflow, generation).await?.is_none());
    cluster.assert_storage_bound()?;
    Ok(())
}
