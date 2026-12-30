use crate::CommanderProfile;
use anyhow::{Result, ensure};
use edd_journal_archive::{ArtifactKind, StoredRecord};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, types::Json};
/// Held for the length of one transaction on a commander's metadata.
pub(crate) const METADATA_LOCK: i32 = 734_781_943;
/// Held by the one session that may write a commander's journal.
pub(crate) const WRITER_LOCK: i32 = 734_781_944;
const MIGRATION: &str = include_str!("../../migrations/0023_commander_metadata.sql");
const PROFILE_MIGRATION: &str = include_str!("../../migrations/0024_commander_service_profile.sql");
const RECEIPT_MIGRATION: &str =
	include_str!("../../migrations/0027_commander_receipt_authority.sql");
/// Bounds the transaction and takes the metadata lock of the connection's commander.
pub(crate) async fn lock(db: &mut PgConnection) -> Result<()> {
	bound(&mut *db).await?;
	crate::lock_commander_metadata(db).await
}
async fn bound(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='500ms'")
		.execute(db)
		.await?;
	Ok(())
}
/// Brings the base of the commander schema up to date.
///
/// # Errors
///
/// Returns an error if a schema migration or database operation fails.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	bound(&mut tx).await?;
	crate::commanders::lock_enrollment(&mut tx).await?;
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
///
/// # Errors
///
/// Returns an error if the profile is invalid, conflicts with the immutable authority, or
/// cannot be written.
pub async fn configure_profile(db: &mut PgConnection, profile: &CommanderProfile) -> Result<Value> {
	profile.validate()?;
	let raw = serde_json::to_value(profile)?;
	let mut tx = db.begin().await?;
	bound(&mut tx).await?;
	crate::commanders::lock_enrollment(&mut tx).await?;
	crate::ensure_enrollable(&mut tx, profile.profile_id).await?;
	let several = crate::several_commanders(&mut tx).await?;
	let prior: Option<Value> = sqlx::query_scalar(if several {
		"SELECT configuration FROM edda_commander.profile_all WHERE id=$1::pg_catalog.text::pg_catalog.uuid"
	} else {
		"SELECT configuration FROM edda_commander.profile WHERE $1::pg_catalog.text IS NOT NULL"
	})
	.bind(profile.profile_id.to_string())
	.fetch_optional(&mut *tx)
	.await?;
	if let Some(prior) = prior {
		if prior != raw {
			tx.rollback().await?;
			anyhow::bail!("commander authority/profile is immutable; explicit handover required");
		}
		crate::use_commander(&mut tx, profile.profile_id).await?;
	} else {
		sqlx::query("INSERT INTO edda_commander.profile(singleton,id,commander_id,collector_id,stream_id,max_history_records,max_raw_bytes,max_archive_bytes,max_artifacts,checkpoint_bounds,max_checkpoint_bytes,configuration) VALUES(true,$1::pg_catalog.text::pg_catalog.uuid,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)")
        .bind(profile.profile_id.to_string()).bind(profile.commander_id.as_str()).bind(profile.collector_id.as_str()).bind(&profile.stream_id).bind(i64::from(profile.max_history_records)).bind(i64::try_from(profile.max_raw_bytes)?).bind(i64::try_from(profile.max_archive_bytes)?).bind(i64::from(profile.max_artifacts)).bind(serde_json::to_value(&profile.checkpoint)?).bind(i32::try_from(profile.checkpoint.max_bytes)?).bind(raw).execute(&mut *tx).await?;
		crate::use_commander(&mut tx, profile.profile_id).await?;
		sqlx::query(
            "INSERT INTO edda_commander.progress(singleton,profile_id) VALUES(true,$1::pg_catalog.text::pg_catalog.uuid)",
        )
        .bind(profile.profile_id.to_string())
        .execute(&mut *tx)
        .await?;
		if several {
			sqlx::query("INSERT INTO edda_commander.generation_policy(singleton,version,revision,configured,resident_limit,metadata_limit) VALUES(true,1,0,false,4,4)")
				.execute(&mut *tx)
				.await?;
		}
	}
	tx.commit().await?;
	Ok(json!({"configured":true,"default_api_activated":false,"raw_content_copied":false}))
}
/// Reads the profile of the commander.
///
/// # Errors
///
/// Returns an error if the profile is missing, malformed, or cannot be queried.
pub async fn read_profile(db: &mut PgConnection) -> Result<CommanderProfile> {
	let raw: Value =
		sqlx::query_scalar("SELECT configuration FROM edda_commander.profile WHERE singleton")
			.fetch_one(db)
			.await?;
	let profile: CommanderProfile = serde_json::from_value(raw)?;
	profile.validate()?;
	Ok(profile)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDescriptor {
	pub kind: ArtifactKind,
	pub key: String,
	pub sha256: String,
	pub bytes: u64,
	pub records: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
	use std::fmt::Write as _;
	let mut output = String::with_capacity(bytes.len() * 2);
	for byte in bytes {
		write!(output, "{byte:02x}").expect("writing to a String cannot fail");
	}
	output
}
/// Describes a record of an archive file, for the index in the database.
///
/// # Errors
///
/// Returns an error if the stored record identity, sequence, offset, or raw bytes are
/// invalid.
pub fn record_metadata(record: &StoredRecord, index: u32) -> Result<RecordMetadata> {
	let r = &record.record;
	ensure!(
		r.sequence > 0
			&& !r.file_id.is_empty()
			&& r.file_id.len() <= 256
			&& r.raw_line.len() <= edd_journal_protocol::MAX_RECORD_BYTES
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
/// What [`index_artifact`] did with the records of an artifact.
#[derive(Debug, Deserialize)]
pub struct IndexedArtifact {
	pub indexed: u64,
	/// Records that the index had already.
	pub duplicates: u64,
}
/// Adds an archive file and its records to the index in the database.
///
/// # Errors
///
/// Returns an error if the artifact or metadata is invalid, or the database rejects the index
/// operation.
pub async fn index_artifact(
	db: &mut PgConnection,
	artifact: &ArtifactDescriptor,
	records: &[RecordMetadata],
) -> Result<IndexedArtifact> {
	ensure!(
		!records.is_empty() && records.len() <= 256,
		"receipt metadata batch must be bounded"
	);
	let raw = serde_json::to_value(records)?;
	ensure!(
		serde_json::to_vec(&raw)?.len() <= 262_144,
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
		Ok(Json(value)) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error.into())
		}
	}
}
/// How far the records run without a gap, after [`advance_receipt`].
#[derive(Debug, Deserialize)]
pub struct ReceiptProgress {
	/// Records added to the run by this call. None are left to add once it is 0.
	pub advanced: u32,
	pub received_through: String,
	pub transport_gap: bool,
}
/// Extends the received range by up to `max_records` records that follow it without a gap.
///
/// # Errors
///
/// Returns an error if the requested bound is invalid or the database operation fails.
pub async fn advance_receipt(db: &mut PgConnection, max_records: u32) -> Result<ReceiptProgress> {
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
		Ok(Json(value)) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error.into())
		}
	}
}
/// Where one record is stored, with the digests that prove its content and its
/// place in the received sequence. A row of `edda_commander.raw_page`.
#[derive(Debug, Deserialize)]
pub struct Locator {
	pub sequence: String,
	pub event_id: String,
	pub file_id_hex: String,
	pub byte_offset: String,
	pub received_at_unix: String,
	pub raw_bytes: u32,
	pub record_sha256: String,
	pub record_index: u32,
	pub artifact_kind: ArtifactKind,
	pub artifact_key: String,
	pub prefix_sha256: String,
	pub artifact_sha256: String,
	pub artifact_bytes: u64,
	pub artifact_records: u32,
}
impl Locator {
	/// Whether `record` is the record this locator was indexed for.
	#[must_use]
	pub fn matches(&self, record: &RecordMetadata) -> bool {
		// Naming every field makes a new one a compile error here.
		let RecordMetadata {
			sequence,
			event_id,
			file_id_hex,
			byte_offset,
			received_at_unix,
			raw_bytes,
			record_sha256,
			record_index,
		} = record;
		self.sequence == *sequence
			&& self.event_id == *event_id
			&& self.file_id_hex == *file_id_hex
			&& self.byte_offset == *byte_offset
			&& self.received_at_unix == *received_at_unix
			&& self.raw_bytes == *raw_bytes
			&& self.record_sha256 == *record_sha256
			&& self.record_index == *record_index
	}
}
/// Locators of the records that follow `after`, in sequence order.
///
/// # Errors
///
/// Returns an error if the requested bound is invalid, the database operation fails, or a row
/// does not have the expected keys and types.
pub async fn raw_page(db: &mut PgConnection, after: u64, max_records: u32) -> Result<Vec<Locator>> {
	ensure!(
		(1..=256).contains(&max_records),
		"bounded replay page required"
	);
	let page: Value = sqlx::query_scalar(
		"SELECT edda_commander.raw_page($1::pg_catalog.text::pg_catalog.numeric,$2)",
	)
	.bind(after.to_string())
	.bind(i32::try_from(max_records)?)
	.fetch_one(db)
	.await?;
	let page: Vec<Locator> = serde_json::from_value(page)?;
	ensure!(
		page.len() <= max_records as usize,
		"raw page exceeds the requested bound"
	);
	Ok(page)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_locator_matches_only_metadata_equal_in_every_field() {
		let metadata = json!({"sequence":"1","event_id":"a","file_id_hex":"62","byte_offset":"0",
			"received_at_unix":"100","raw_bytes":5,"record_sha256":"c","record_index":0});
		let mut row = metadata.clone();
		for (key, value) in [
			("artifact_kind", json!("batch")),
			("artifact_key", json!("a.json")),
			("prefix_sha256", json!("d")),
			("artifact_sha256", json!("e")),
			("artifact_bytes", json!(10)),
			("artifact_records", json!(1)),
		] {
			row[key] = value;
		}
		let locator: Locator = serde_json::from_value(row).unwrap();
		assert!(locator.matches(&serde_json::from_value(metadata.clone()).unwrap()));
		for (key, value) in metadata.as_object().unwrap() {
			let mut other = metadata.clone();
			other[key] = if value.is_string() {
				json!("9")
			} else {
				json!(9)
			};
			assert!(
				!locator.matches(&serde_json::from_value(other).unwrap()),
				"{key}"
			);
		}
	}
}
