//! Bounded owner audit, including marked copies and corruption preservation.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};
fn directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
fn record(n: u64, line: &str) -> StoredRecord {
    let raw_line = format!("{line}\r\n");
    let file_id = "audit\0file".to_owned();
    let byte_offset = n * 4096;
    StoredRecord {
        record: JournalRecord {
            sequence: n,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100,
    }
}
async fn audit(
    db: &mut PgConnection,
    path: &Path,
    lock: &File,
    marker: Option<&[u8]>,
) -> Result<BackupSnapshot> {
    verify_backup_archive(db, path, lock, 100, 1000, 16777216, 60, marker).await
}
#[tokio::test]
#[ignore = "explicit owned PostgreSQL prepared commander streaming backup audit"]
async fn exact_locked_snapshot_accepts_only_consistent_raw_and_explicitly_marked_copies()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("synthetic")?,
        stream_id: "synthetic-stream".into(),
        max_history_records: 1000,
        max_raw_bytes: 8388608,
        max_archive_bytes: 16777216,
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
    let roles = CommanderRoles::with_prefix(database.name());
    edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
    let root = cluster.root().join("audit-raw");
    directory(&root)?;
    directory(&root.join("records"))?;
    directory(&root.join("batches"))?;
    write(&root.join("store.lock"), b"")?;
    write(
        &root.join("enrollment.json"),
        br#"{"collector_id":"synthetic","stream_id":"synthetic-stream"}"#,
    )?;
    let records = vec![
        record(
            1,
            r#"{"event":"Location","StarSystem":"PRIVATE_AUDIT_RAW_NAME","SystemAddress":18446744073709551615,"StarPos":[1,2,3]}"#,
        ),
        record(
            2,
            r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":10}],"Manufactured":[],"Encoded":[]}"#,
        ),
        record(3, "malformed PRIVATE_AUDIT_RAW_NAME"),
    ];
    let key = format!("{}.json", uuid::Uuid::new_v4());
    let bytes = serde_json::to_vec(&json!({"archive_version":1,"records":records}))?;
    write(&root.join("batches").join(&key), &bytes)?;
    bootstrap_archive(&mut db, &root, 60).await?;
    let generation = new_generation(&mut db, 1, 1).await?;
    replay_generation(&mut db, &root, generation, 60).await?;
    activate_runtime_generation(&mut db, generation, None).await?;
    let authority = prepare_api(&mut db, &root, 60).await?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("store.lock"))?;
    lock.try_lock()?;
    sqlx::query("SET search_path=public,pg_catalog")
        .execute(&mut db)
        .await?;
    let before = audit(&mut db, &root, &lock, None).await?;
    ensure!(
        before.indexed_records == 3
            && before.artifacts == 1
            && before.generation_count == 1
            && before.authority == authority
    );
    ensure!(
        !serde_json::to_string(&before)?.contains("PRIVATE_AUDIT_RAW_NAME"),
        "audit report exposed private normalized/raw content"
    );
    let path: String = sqlx::query_scalar("SHOW search_path")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        path == "public, pg_catalog",
        "audit changed caller metadata settings"
    );
    // A copied authority is usable only as a quarantined consistency input;
    // it is never accepted as another prepared online root.
    let copy = cluster.root().join("audit-copy");
    directory(&copy)?;
    directory(&copy.join("records"))?;
    directory(&copy.join("batches"))?;
    for name in ["enrollment.json", ".commander-authority"] {
        fs::copy(root.join(name), copy.join(name))?;
    }
    fs::copy(
        root.join("batches").join(&key),
        copy.join("batches").join(&key),
    )?;
    write(&copy.join("store.lock"), b"")?;
    let copy_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(copy.join("store.lock"))?;
    copy_lock.try_lock()?;
    ensure!(
        audit(&mut db, &copy, &copy_lock, None).await.is_err(),
        "unmarked physical copy passed prepared-source audit"
    );
    let marker = b"edda-backup-verify-v1:synthetic\n";
    write(&copy.join(".restore-incomplete"), marker)?;
    ensure!(
        audit(&mut db, &copy, &copy_lock, Some(b"wrong"))
            .await
            .is_err()
    );
    ensure!(
        audit(&mut db, &copy, &copy_lock, Some(marker)).await? == before,
        "marked copy differs from logical source snapshot"
    );
    write(
        &copy.join(".commander-receipt-intent.pending"),
        b"uncertain",
    )?;
    ensure!(
        audit(&mut db, &copy, &copy_lock, Some(marker))
            .await
            .is_err(),
        "unfinished scratch was ignored"
    );
    fs::remove_file(copy.join(".commander-receipt-intent.pending"))?;
    let mut corrupt = bytes.clone();
    corrupt[0] = b'!';
    fs::write(copy.join("batches").join(&key), &corrupt)?;
    ensure!(
        audit(&mut db, &copy, &copy_lock, Some(marker))
            .await
            .is_err()
    );
    ensure!(
        fs::read(copy.join("batches").join(&key))? == corrupt
            && fs::read(root.join("batches").join(&key))? == bytes,
        "failed audit changed raw input"
    );
    let prefix: String = sqlx::query_scalar(
        "SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=2",
    )
    .fetch_one(&mut db)
    .await?;
    sqlx::query("UPDATE edda_commander.raw_index SET prefix_sha256=pg_catalog.repeat('a',64) WHERE source_sequence=2").execute(&mut db).await?;
    ensure!(
        audit(&mut db, &root, &lock, None).await.is_err(),
        "corrupt persisted prefix passed audit"
    );
    let remains: String = sqlx::query_scalar(
        "SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=2",
    )
    .fetch_one(&mut db)
    .await?;
    ensure!(
        remains == "a".repeat(64),
        "audit silently repaired corrupt state"
    );
    sqlx::query("UPDATE edda_commander.raw_index SET prefix_sha256=$1 WHERE source_sequence=2")
        .bind(prefix)
        .execute(&mut db)
        .await?;
    ensure!(audit(&mut db, &root, &lock, None).await? == before);
    ensure!(
        verify_backup_archive(&mut db, &root, &lock, 2, 1000, 16777216, 60, None)
            .await
            .is_err(),
        "file capacity ignored"
    );
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
        .execute(&mut *tx)
        .await?;
    ensure!(
        audit(&mut tx, &root, &lock, None).await? == before,
        "exported read-only snapshot audit mutated data or lost consistency"
    );
    tx.rollback().await?;
    Ok(())
}
