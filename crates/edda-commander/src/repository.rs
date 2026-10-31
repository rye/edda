use crate::{CommanderProfile, StoredRecord};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
pub(crate) const LOCK: i64 = 734781943;
const MIGRATION: &str = include_str!("../../../migrations/0023_commander_metadata.sql");
const PROFILE_MIGRATION: &str =
    include_str!("../../../migrations/0024_commander_service_profile.sql");
const RECEIPT_MIGRATION: &str =
    include_str!("../../../migrations/0027_commander_receipt_authority.sql");
pub(crate) async fn lock(db: &mut PgConnection) -> Result<()> {
    sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
        .execute(&mut *db)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *db)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='500ms'")
        .execute(&mut *db)
        .await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(db)
        .await?;
    Ok(())
}
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    sqlx::raw_sql("CREATE SCHEMA IF NOT EXISTS edda_commander;REVOKE ALL ON SCHEMA edda_commander FROM PUBLIC;CREATE TABLE IF NOT EXISTS edda_commander.schema_migration(version integer PRIMARY KEY,sha256 text NOT NULL);").execute(&mut *tx).await?;
    for (version, migration) in [
        (23, MIGRATION),
        (24, PROFILE_MIGRATION),
        (27, RECEIPT_MIGRATION),
    ] {
        let hash = sha(migration);
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT sha256 FROM edda_commander.schema_migration WHERE version=$1",
        )
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(previous) = previous {
            ensure!(
                previous == hash,
                "commander metadata migration checksum differs"
            );
        } else {
            sqlx::raw_sql(migration).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO edda_commander.schema_migration VALUES($1,$2)")
                .bind(version)
                .bind(hash)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
/// Explicit operator bootstrap configuration. Never called by default Store.
pub async fn configure_profile(db: &mut PgConnection, profile: &CommanderProfile) -> Result<Value> {
    profile.validate()?;
    let raw = serde_json::to_value(profile)?;
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    let prior: Option<Value> =
        sqlx::query_scalar("SELECT configuration FROM edda_commander.profile WHERE singleton")
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(prior) = prior {
        if prior != raw {
            tx.rollback().await?;
            anyhow::bail!("commander authority/profile is immutable; explicit handover required");
        }
    } else {
        sqlx::query("INSERT INTO edda_commander.profile(singleton,id,commander_id,collector_id,stream_id,max_history_records,max_raw_bytes,max_archive_bytes,max_artifacts,checkpoint_bounds,max_checkpoint_bytes,configuration) VALUES(true,$1::pg_catalog.text::pg_catalog.uuid,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)")
        .bind(profile.profile_id.to_string()).bind(profile.commander_id.as_str()).bind(profile.collector_id.as_str()).bind(&profile.stream_id).bind(i64::from(profile.max_history_records)).bind(i64::try_from(profile.max_raw_bytes)?).bind(i64::try_from(profile.max_archive_bytes)?).bind(i64::from(profile.max_artifacts)).bind(serde_json::to_value(&profile.checkpoint)?).bind(i32::try_from(profile.checkpoint.max_bytes)?).bind(raw).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO edda_commander.progress(singleton,profile_id) VALUES(true,$1::pg_catalog.text::pg_catalog.uuid)",
        )
        .bind(profile.profile_id.to_string())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(json!({"configured":true,"default_api_activated":false,"raw_content_copied":false}))
}
pub async fn read_profile(db: &mut PgConnection) -> Result<CommanderProfile> {
    let raw: Value =
        sqlx::query_scalar("SELECT configuration FROM edda_commander.profile WHERE singleton")
            .fetch_one(db)
            .await?;
    let profile: CommanderProfile = serde_json::from_value(raw)?;
    profile.validate()?;
    Ok(profile)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDescriptor {
    pub kind: String,
    pub key: String,
    pub sha256: String,
    pub bytes: u64,
    pub records: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordMetadata {
    pub sequence: String,
    pub event_id: String,
    pub file_id_hex: String,
    pub byte_offset: String,
    pub received_at_unix: String,
    pub raw_bytes: u32,
    pub record_sha256: String,
    pub record_index: u32,
}
pub(crate) fn sha(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|v| format!("{v:02x}")).collect()
}
pub fn record_metadata(record: &StoredRecord, index: u32) -> Result<RecordMetadata> {
    let r = &record.record;
    ensure!(
        r.sequence > 0
            && !r.file_id.is_empty()
            && r.file_id.len() <= 256
            && r.raw_line.len() <= edda_journal_protocol::MAX_RECORD_BYTES
            && r.raw_line.ends_with('\n')
            && !r.raw_line[..r.raw_line.len() - 1].contains('\n')
            && r.byte_offset.checked_add(r.raw_line.len() as u64).is_some()
            && r.expected_event_id() == r.event_id
            && index < 256,
        "invalid private raw record/locator"
    );
    Ok(RecordMetadata {
        sequence: r.sequence.to_string(),
        event_id: r.event_id.clone(),
        file_id_hex: hex(r.file_id.as_bytes()),
        byte_offset: r.byte_offset.to_string(),
        received_at_unix: record.received_at_unix.to_string(),
        raw_bytes: u32::try_from(r.raw_line.len())?,
        record_sha256: sha(serde_json::to_vec(record)?),
        record_index: index,
    })
}
pub async fn index_artifact(
    db: &mut PgConnection,
    artifact: &ArtifactDescriptor,
    records: &[RecordMetadata],
) -> Result<Value> {
    ensure!(
        !records.is_empty() && records.len() <= 256,
        "receipt metadata batch must be bounded"
    );
    let raw = serde_json::to_value(records)?;
    ensure!(
        serde_json::to_vec(&raw)?.len() <= 262144,
        "receipt locator metadata exceeds byte bound"
    );
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    let result = sqlx::query_scalar("SELECT edda_commander.index_artifact($1,$2)")
        .bind(serde_json::to_value(artifact)?)
        .bind(raw)
        .fetch_one(&mut *tx)
        .await;
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error.into())
        }
    }
}
pub async fn advance_receipt(db: &mut PgConnection, max_records: u32) -> Result<Value> {
    ensure!(
        (1..=256).contains(&max_records),
        "bounded receipt progress step required"
    );
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    let result = sqlx::query_scalar("SELECT edda_commander.advance_receipt($1)")
        .bind(i32::try_from(max_records)?)
        .fetch_one(&mut *tx)
        .await;
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error.into())
        }
    }
}
pub async fn raw_page(db: &mut PgConnection, after: u64, max_records: u32) -> Result<Value> {
    ensure!(
        (1..=256).contains(&max_records),
        "bounded replay page required"
    );
    Ok(sqlx::query_scalar(
        "SELECT edda_commander.raw_page($1::pg_catalog.text::pg_catalog.numeric,$2)",
    )
    .bind(after.to_string())
    .bind(i32::try_from(max_records)?)
    .fetch_one(db)
    .await?)
}
