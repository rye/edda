//! Independent read-only commander backup review; owned PostgreSQL and raw only.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn record(n: u64, raw: &str) -> StoredRecord {
    let raw_line = format!("{raw}\r\n");
    let file_id = "backup-review\0opaque".to_owned();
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
struct Fixture {
    lock: File,
    db: PgConnection,
    database: IsolatedDatabase,
    cluster: IsolatedPostgres,
    root: PathBuf,
    generation: uuid::Uuid,
    artifact_keys: [String; 2],
}
impl Fixture {
    async fn new() -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        let profile = CommanderProfile {
            profile_id: uuid::Uuid::new_v4(),
            commander_id: CommanderId::new("backup-review")?,
            collector_id: CollectorId::new("backup-review")?,
            stream_id: "backup-review-stream".into(),
            max_history_records: 1000,
            max_raw_bytes: 8388608,
            max_archive_bytes: 16777216,
            max_artifacts: 100,
            checkpoint: CheckpointBounds {
                max_bytes: 1048576,
                max_material_items_per_category: 8,
                max_material_name_bytes: 128,
                max_exploration_systems: 8,
                max_exploration_bodies_per_system: 8,
                max_warning_codes: 64,
            },
        };
        let roles = CommanderRoles::with_prefix(database.name());
        edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
        let root = cluster.root().join("backup-review");
        directory(&root)?;
        directory(&root.join("records"))?;
        directory(&root.join("batches"))?;
        write(&root.join("store.lock"), b"")?;
        write(
            &root.join("enrollment.json"),
            br#"{"collector_id":"backup-review","stream_id":"backup-review-stream"}"#,
        )?;
        let one = record(
            1,
            r#"{"event":"Location","SystemAddress":18446744073709551615,"StarPos":[1.1234567890123457,2.9876543210987654,3.141592653589793]}"#,
        );
        let two = record(
            2,
            r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":7}],"Manufactured":[],"Encoded":[]}"#,
        );
        let three = record(3, "not json PRIVATE_BACKUP_REVIEW_SENTINEL");
        let artifact_keys = [
            format!("{}.json", uuid::Uuid::new_v4()),
            format!("{}.json", uuid::Uuid::new_v4()),
        ];
        // Identical duplicate records intentionally occupy different slots.
        for (key, records) in [
            (&artifact_keys[0], vec![one.clone(), two.clone()]),
            (&artifact_keys[1], vec![two, one, three]),
        ] {
            write(
                &root.join("batches").join(key),
                &serde_json::to_vec(&json!({"archive_version":1,"records":records}))?,
            )?;
        }
        bootstrap_archive(&mut db, &root, 60).await?;
        let generation = new_generation(&mut db, 1, 1).await?;
        replay_generation(&mut db, &root, generation, 60).await?;
        activate_runtime_generation(&mut db, generation, None).await?;
        prepare_api(&mut db, &root, 60).await?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("store.lock"))?;
        lock.try_lock()?;
        Ok(Self {
            lock,
            db,
            database,
            cluster,
            root,
            generation,
            artifact_keys,
        })
    }
    async fn audit(&mut self) -> Result<BackupSnapshot> {
        verify_backup_archive(
            &mut self.db,
            &self.root,
            &self.lock,
            100,
            1000,
            16777216,
            60,
            None,
        )
        .await
    }
    async fn body(&mut self) -> Result<Value> {
        // The projection is deliberately bounded by a small fixture; include
        // every commander table so both successful and failed audits must leave
        // its complete logical contents unchanged.
        let mut result = serde_json::Map::new();
        for table in [
            "schema_migration",
            "profile",
            "role_binding",
            "api_authority",
            "progress",
            "artifact",
            "raw_index",
            "receipt_extent",
            "generation",
            "checkpoint",
            "pending_receipt",
        ] {
            let rows:Vec<Value>=sqlx::query_scalar(&format!("SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t ORDER BY pg_catalog.to_jsonb(t)::pg_catalog.text")).fetch_all(&mut self.db).await?;
            result.insert(table.into(), Value::Array(rows));
        }
        Ok(Value::Object(result))
    }
}

#[tokio::test]
#[ignore = "owned isolated commander backup duplicate/canonical slots and read-only no-repair review"]
async fn duplicate_records_need_one_exact_canonical_locator_without_mutating_sql() -> Result<()> {
    let mut f = Fixture::new().await?;
    let original = f.audit().await?;
    let sql = f.body().await?;
    ensure!(original.indexed_records == 3 && original.artifacts == 2);
    ensure!(!serde_json::to_string(&original)?.contains("PRIVATE_BACKUP_REVIEW_SENTINEL"));
    ensure!(f.body().await? == sql);
    // Move one canonical locator to an identical duplicate in the other artifact;
    // its different physical slot is valid, and the metadata proof must change.
    let old = sqlx::query(
        "SELECT artifact_key,record_index FROM edda_commander.raw_index WHERE source_sequence=1",
    )
    .fetch_one(&mut f.db)
    .await?;
    let old_key: String = old.get("artifact_key");
    let old_slot: i32 = old.get("record_index");
    let (next_key, next_slot) = if old_key == f.artifact_keys[0] {
        (&f.artifact_keys[1], 1)
    } else {
        (&f.artifact_keys[0], 0)
    };
    sqlx::query("UPDATE edda_commander.raw_index SET artifact_key=$1,record_index=$2 WHERE source_sequence=1").bind(next_key).bind(next_slot).execute(&mut f.db).await?;
    let moved = f.audit().await?;
    ensure!(
        moved.prefix_sha256 == original.prefix_sha256
            && moved.metadata_sha256 != original.metadata_sha256,
        "canonical locator change was not committed to backup metadata proof"
    );
    // The wrong slot still has valid SQL types/FK. It must not count merely
    // because that sequence occurs elsewhere in the artifact's decoded records.
    sqlx::query("UPDATE edda_commander.raw_index SET record_index=255 WHERE source_sequence=1")
        .execute(&mut f.db)
        .await?;
    let corrupt = f.body().await?;
    ensure!(
        f.audit().await.is_err(),
        "noncanonical duplicate slot passed exact inventory audit"
    );
    ensure!(
        f.body().await? == corrupt,
        "failed backup audit repaired SQL metadata"
    );
    sqlx::query("UPDATE edda_commander.raw_index SET artifact_key=$1,record_index=$2 WHERE source_sequence=1").bind(old_key).bind(old_slot).execute(&mut f.db).await?;
    ensure!(f.audit().await? == original);
    let before = f.body().await?;
    let mut tx = f.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
        .execute(&mut *tx)
        .await?;
    ensure!(
        verify_backup_archive(&mut tx, &f.root, &f.lock, 100, 1000, 16777216, 60, None).await?
            == original
    );
    tx.rollback().await?;
    ensure!(f.body().await? == before);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup exact checkpoint decoder/interest/prefix and capacity review"]
async fn corrupted_checkpoint_and_capacity_refusals_preserve_exact_input() -> Result<()> {
    let mut f = Fixture::new().await?;
    let original = f.audit().await?;
    let row=sqlx::query("SELECT state_bytes,state_sha256,confirmed_position FROM edda_commander.checkpoint WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.generation.to_string()).fetch_one(&mut f.db).await?;
    let bytes: Vec<u8> = row.get("state_bytes");
    let hash: String = row.get("state_sha256");
    let position: Option<Vec<f64>> = row.get("confirmed_position");
    sqlx::query("UPDATE edda_commander.checkpoint SET confirmed_position=ARRAY[4.0,5.0,6.0]::float8[] WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.generation.to_string()).execute(&mut f.db).await?;
    let corrupt = f.body().await?;
    ensure!(
        f.audit().await.is_err(),
        "typed minimum interest diverged from decoded normalized state"
    );
    ensure!(f.body().await? == corrupt);
    sqlx::query(
        "UPDATE edda_commander.checkpoint SET confirmed_position=$2 WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid",
    )
    .bind(f.generation.to_string())
    .bind(position)
    .execute(&mut f.db)
    .await?;
    // The checksum is correct for invalid normalized bytes. Hash consistency
    // alone must not substitute for decoding the current checkpoint contract.
    sqlx::query("UPDATE edda_commander.checkpoint SET state_bytes=$2,state_sha256=pg_catalog.encode(pg_catalog.sha256($2),'hex') WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.generation.to_string()).bind(b"{}".as_slice()).execute(&mut f.db).await?;
    let corrupt = f.body().await?;
    ensure!(
        f.audit().await.is_err(),
        "hash-valid invalid normalized checkpoint passed decoder"
    );
    ensure!(f.body().await? == corrupt);
    sqlx::query("UPDATE edda_commander.checkpoint SET state_bytes=$2,state_sha256=$3 WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.generation.to_string()).bind(bytes).bind(hash).execute(&mut f.db).await?;
    ensure!(f.audit().await? == original);
    let before = f.body().await?;
    for (files, records, bytes) in [(1, 1000, 16777216), (100, 2, 16777216), (100, 1000, 1)] {
        ensure!(
            verify_backup_archive(&mut f.db, &f.root, &f.lock, files, records, bytes, 60, None)
                .await
                .is_err(),
            "explicit bounded audit capacity was ignored"
        );
        ensure!(f.body().await? == before);
    }
    // Three unique records inhabit five physical record visits. A finite
    // traversal budget is conservative even when the public receipt count fits.
    ensure!(
        verify_backup_archive(&mut f.db, &f.root, &f.lock, 100, 3, 16777216, 60, None)
            .await
            .is_err()
    );
    ensure!(f.body().await? == before);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup snapshot decoder rejects unsupported migration inventory"]
async fn backup_snapshot_validation_rejects_unbounded_or_unsupported_migration_inventory()
-> Result<()> {
    let mut f = Fixture::new().await?;
    let original = f.audit().await?;
    let mut missing = original.clone();
    missing.migrations.clear();
    ensure!(
        missing.validate().is_err(),
        "backup snapshot validation accepted missing commander migration proof"
    );
    let mut wrong = original.clone();
    wrong.migrations[0].sha256 = "a".repeat(64);
    ensure!(
        wrong.validate().is_err(),
        "backup snapshot validation accepted unsupported commander migration checksum"
    );
    let mut unbounded = original.clone();
    unbounded.migrations = vec![unbounded.migrations[0].clone(); 100];
    ensure!(
        unbounded.validate().is_err(),
        "backup snapshot migration inventory lost its finite shape"
    );
    let mut noncanonical = original.clone();
    noncanonical.receipt_through = "03".into();
    noncanonical.highest_sequence = "03".into();
    noncanonical.hashed_through = "03".into();
    ensure!(
        noncanonical.validate().is_err(),
        "snapshot accepted a noncanonical receipt counter encoding"
    );
    let mut wrong_device = original.clone();
    wrong_device.authority.filesystem.lock_device = wrong_device
        .authority
        .filesystem
        .root_device
        .wrapping_add(1);
    ensure!(
        wrong_device.validate().is_err(),
        "snapshot accepted a cross-device authority identity"
    );
    let mut missing_inode = original.clone();
    missing_inode.authority.filesystem.root_inode = 0;
    ensure!(
        missing_inode.validate().is_err(),
        "snapshot accepted an absent physical authority inode"
    );
    let mut missing_raw = original;
    missing_raw.raw_bytes = 0;
    ensure!(
        missing_raw.validate().is_err(),
        "snapshot accepted indexed history with no raw byte budget"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup refuses durable receipt/reducer lag until explicit bounded catchup"]
async fn backup_refuses_uncaught_receipt_without_reducing_or_mutating_it() -> Result<()> {
    let mut f = Fixture::new().await?;
    let authority: ApiAuthority =
        serde_json::from_slice(&fs::read(f.root.join(".commander-authority"))?)?;
    f.lock.unlock()?;
    let archive = OnlineArchive::open(&mut f.db, &f.root, &authority).await?;
    archive
        .append(
            &mut f.db,
            &[record(
                4,
                r#"{"event":"Touchdown","PlayerControlled":true}"#,
            )],
        )
        .await?;
    archive.close(&mut f.db).await?;
    f.lock.try_lock()?;
    let before = f.body().await?;
    ensure!(
        f.audit().await.is_err(),
        "receipt-ahead-of-reducer archive passed caught-up backup contract"
    );
    ensure!(
        f.body().await? == before,
        "backup silently advanced lagging hash/checkpoint state"
    );
    f.lock.unlock()?;
    let archive = OnlineArchive::open(&mut f.db, &f.root, &authority).await?;
    archive.tick(&mut f.db).await?;
    archive.close(&mut f.db).await?;
    f.lock.try_lock()?;
    ensure!(f.audit().await?.indexed_records == 4);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup finite deadline includes SQL transaction-fence contention"]
async fn one_second_backup_budget_does_not_wait_two_seconds_for_writer_fence() -> Result<()> {
    let mut f = Fixture::new().await?;
    let before = f.body().await?;
    let mut blocker = f.database.connect().await?;
    sqlx::query("BEGIN").execute(&mut blocker).await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781943::bigint)")
        .execute(&mut blocker)
        .await?;
    let started = Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        verify_backup_archive(&mut f.db, &f.root, &f.lock, 100, 1000, 16777216, 1, None),
    )
    .await?;
    let elapsed = started.elapsed();
    sqlx::query("ROLLBACK").execute(&mut blocker).await?;
    ensure!(
        outcome.is_err(),
        "blocked writer fence unexpectedly passed backup audit"
    );
    ensure!(
        f.body().await? == before,
        "failed deadline check mutated commander SQL state"
    );
    ensure!(
        elapsed < Duration::from_millis(1500),
        "one-second commander audit exceeded its complete SQL fence budget"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup proof is canonical across caller bytea formatting settings"]
async fn backup_fingerprints_are_independent_of_caller_bytea_output() -> Result<()> {
    let mut f = Fixture::new().await?;
    sqlx::query("SET bytea_output='hex'")
        .execute(&mut f.db)
        .await?;
    let original = f.audit().await?;
    sqlx::query("SET bytea_output='escape'")
        .execute(&mut f.db)
        .await?;
    let escaped = f.audit().await?;
    let setting: String = sqlx::query_scalar("SHOW bytea_output")
        .fetch_one(&mut f.db)
        .await?;
    ensure!(
        setting == "escape",
        "backup audit changed caller bytea formatting setting"
    );
    ensure!(
        escaped == original,
        "same raw/SQL/checkpoint bytes produced a caller-dependent backup fingerprint"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup proof is canonical across caller float formatting settings"]
async fn backup_fingerprints_are_independent_of_caller_float_formatting() -> Result<()> {
    let mut f = Fixture::new().await?;
    sqlx::query("SET extra_float_digits=3")
        .execute(&mut f.db)
        .await?;
    let original = f.audit().await?;
    sqlx::query("SET extra_float_digits=-10")
        .execute(&mut f.db)
        .await?;
    let rounded = f.audit().await?;
    let setting: String = sqlx::query_scalar("SHOW extra_float_digits")
        .fetch_one(&mut f.db)
        .await?;
    ensure!(
        setting == "-10",
        "backup audit changed caller float formatting setting"
    );
    ensure!(
        rounded == original,
        "same SQL coordinate values produced a caller-dependent backup fingerprint"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated commander backup decoder failures do not expose private normalized values"]
async fn checkpoint_decode_failure_does_not_expose_private_values_in_operator_error() -> Result<()>
{
    let mut f = Fixture::new().await?;
    let bytes:Vec<u8>=sqlx::query_scalar("SELECT state_bytes FROM edda_commander.checkpoint WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.generation.to_string()).fetch_one(&mut f.db).await?;
    let mut body: Value = serde_json::from_slice(&bytes)?;
    const PRIVATE: &str = "PRIVATE_BACKUP_CHECKPOINT_VALUE_MUST_NOT_APPEAR_IN_ERROR";
    body["parser_version"] = json!(PRIVATE);
    let invalid = serde_json::to_vec(&body)?;
    sqlx::query("UPDATE edda_commander.checkpoint SET state_bytes=$2,state_sha256=pg_catalog.encode(pg_catalog.sha256($2),'hex') WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.generation.to_string()).bind(invalid).execute(&mut f.db).await?;
    let before = f.body().await?;
    let error = f
        .audit()
        .await
        .expect_err("invalid private checkpoint unexpectedly passed backup audit");
    ensure!(f.body().await? == before);
    ensure!(
        !format!("{error:#}").contains(PRIVATE),
        "backup decoder error exposed private normalized content"
    );
    Ok(())
}
