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
/// Creates the tables, or adds what an older version of them lacks.
///
/// They are in the schema `edda_commander`. This is only the base: functions such as
/// [`setup_generation_lifecycle`](crate::setup_generation_lifecycle) add more.
///
/// # Errors
///
/// Returns an error if the tables were created by a version of Eddington that defines
/// them differently, or if a database operation fails.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	bound(&mut tx).await?;
	crate::commanders::lock_enrollment(&mut tx).await?;
	sqlx::raw_sql(
		"CREATE SCHEMA IF NOT EXISTS edda_commander;REVOKE ALL ON SCHEMA edda_commander \
		FROM PUBLIC;CREATE TABLE IF NOT EXISTS edda_commander.schema_migration(version \
		integer PRIMARY KEY,sha256 text NOT NULL);",
	)
	.execute(&mut *tx)
	.await?;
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
/// Adds a commander to the database, and makes the connection work with that commander.
///
/// The same profile again changes nothing. A database holds one commander, unless
/// [`setup_several_commanders`](crate::setup_several_commanders) was done.
///
/// # Errors
///
/// Returns an error if the profile is invalid, if it differs from the one that is stored
/// under its ID, if the database has no room for another commander, or if a database
/// operation fails.
pub async fn configure_profile(db: &mut PgConnection, profile: &CommanderProfile) -> Result<Value> {
	profile.validate()?;
	let raw = serde_json::to_value(profile)?;
	let mut tx = db.begin().await?;
	bound(&mut tx).await?;
	crate::commanders::lock_enrollment(&mut tx).await?;
	crate::ensure_enrollable(&mut tx, profile.profile_id).await?;
	let several = crate::several_commanders(&mut tx).await?;
	let prior: Option<Value> = sqlx::query_scalar(if several {
		"SELECT configuration FROM edda_commander.profile_all \
		WHERE id=$1::pg_catalog.text::pg_catalog.uuid"
	} else {
		"SELECT configuration FROM edda_commander.profile \
		WHERE $1::pg_catalog.text IS NOT NULL"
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
		sqlx::query(
			"INSERT INTO edda_commander.profile(singleton,id,commander_id,collector_id,\
			stream_id,max_history_records,max_raw_bytes,max_archive_bytes,max_artifacts,\
			checkpoint_bounds,max_checkpoint_bytes,configuration) \
			VALUES(true,$1::pg_catalog.text::pg_catalog.uuid,$2,$3,$4,$5,$6,$7,$8,$9,$10,\
			$11)",
		)
		.bind(profile.profile_id.to_string())
		.bind(profile.commander_id.as_str())
		.bind(profile.collector_id.as_str())
		.bind(&profile.stream_id)
		.bind(i64::from(profile.max_history_records))
		.bind(i64::try_from(profile.max_raw_bytes)?)
		.bind(i64::try_from(profile.max_archive_bytes)?)
		.bind(i64::from(profile.max_artifacts))
		.bind(serde_json::to_value(&profile.checkpoint)?)
		.bind(i32::try_from(profile.checkpoint.max_bytes)?)
		.bind(raw)
		.execute(&mut *tx)
		.await?;
		crate::use_commander(&mut tx, profile.profile_id).await?;
		sqlx::query(
			"INSERT INTO edda_commander.progress(singleton,profile_id) \
			VALUES(true,$1::pg_catalog.text::pg_catalog.uuid)",
		)
		.bind(profile.profile_id.to_string())
		.execute(&mut *tx)
		.await?;
		if several {
			sqlx::query(
				"INSERT INTO edda_commander.generation_policy(singleton,version,revision,\
				configured,resident_limit,metadata_limit) \
				VALUES(true,1,0,false,4,4)",
			)
			.execute(&mut *tx)
			.await?;
		}
	}
	tx.commit().await?;
	Ok(json!({"configured":true,"default_api_activated":false,"raw_content_copied":false}))
}
/// Reads the profile of the commander that the connection works with.
///
/// Only an operator can do this. The server gets the profile from
/// [`OnlineArchive::profile`](crate::OnlineArchive::profile).
///
/// # Errors
///
/// Returns an error if there is no commander, if none of several was chosen, if the
/// database user is not an operator, or if the query fails.
pub async fn read_profile(db: &mut PgConnection) -> Result<CommanderProfile> {
	let raw: Value =
		sqlx::query_scalar("SELECT configuration FROM edda_commander.profile WHERE singleton")
			.fetch_one(db)
			.await?;
	let profile: CommanderProfile = serde_json::from_value(raw)?;
	profile.validate()?;
	Ok(profile)
}

/// An archive file, as the index knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDescriptor {
	/// Which kind of file it is. This also tells its folder.
	pub kind: ArtifactKind,
	/// The name of the file, without the folder.
	pub key: String,
	/// The SHA-256 of the whole file, in lowercase hexadecimal.
	pub sha256: String,
	/// The size of the file in bytes.
	pub bytes: u64,
	/// How many records are in the file: 1 to 256, and 1 for a legacy file.
	pub records: u32,
}
/// What the index knows about a record. The journal line itself is not part of it.
///
/// The fields that are numbers in a
/// [`JournalRecord`](edd_journal_protocol::JournalRecord) are decimal text here, because
/// they can be too large for a JSON number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordMetadata {
	/// The number of the record in its stream, in decimal.
	pub sequence: String,
	/// Identifies the record:
	/// [`JournalRecord::event_id`](edd_journal_protocol::JournalRecord::event_id).
	pub event_id: String,
	/// Identifies the journal file: the bytes of
	/// [`JournalRecord::file_id`](edd_journal_protocol::JournalRecord::file_id) in
	/// lowercase hexadecimal. The original can have characters that PostgreSQL does not
	/// store in text.
	pub file_id_hex: String,
	/// How many bytes of the journal file come before the line, in decimal.
	pub byte_offset: String,
	/// When the server received the record, in Unix seconds by its own clock, in decimal.
	pub received_at_unix: String,
	/// The length of the journal line in bytes, with its line ending.
	pub raw_bytes: u32,
	/// The SHA-256 of the [`StoredRecord`] as JSON, in lowercase hexadecimal. So it also
	/// covers when the record was received.
	pub record_sha256: String,
	/// The place of the record in its archive file. The first is 0.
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
/// Checks a record and describes it for the index. `index` is its place in the archive
/// file, from 0 to 255.
///
/// # Errors
///
/// Returns an error if `index` is too large, or if the record is not valid: for example,
/// if its number is 0, the line is too long or has no line ending, or the `event_id` does
/// not fit the content.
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
	/// Records that are new in the index.
	pub indexed: u64,
	/// Records that the index had already.
	pub duplicates: u64,
}
/// Adds an archive file and its records to the index.
///
/// It takes 1 to 256 records, and all of them must be in the file. The file itself is not
/// read, so compare it with `artifact` before.
/// [`bootstrap_archive`](crate::bootstrap_archive) does this for a whole archive.
///
/// After [`prepare_api`](crate::prepare_api) only an operator can use it. The server adds
/// records with [`OnlineArchive::append`](crate::OnlineArchive::append).
///
/// # Errors
///
/// Returns an error, for example, if there are too many records, if a known record or
/// file differs from what the index has, if a limit of the profile would be exceeded, or
/// if a database operation fails.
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
/// How far the chain of prefix hashes goes, after a call of [`advance_receipt`].
#[derive(Debug, Deserialize)]
pub struct ReceiptProgress {
	/// How many records this call added to the chain. If it is 0, there is none left to
	/// add.
	pub advanced: u32,
	/// The last record in the chain, as a decimal number, or `0` if it is empty. This is
	/// what [`ReceiptStatus`](crate::ReceiptStatus) calls `hashed_through`.
	pub received_through: String,
	/// Whether the index has records after the end of the chain. If `advanced` is 0, a
	/// record before them is missing. Otherwise more calls may reach them.
	pub transport_gap: bool,
}
/// Extends the chain of prefix hashes by up to `max_records` records, 1 to 256.
///
/// A checkpoint can only move over records that are in the chain, so [`raw_page`] returns
/// no others. The [crate documentation](crate#how-far-the-journal-has-come) explains the
/// chain.
///
/// # Errors
///
/// Returns an error if `max_records` is out of range or the database operation fails.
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
/// Where a record is stored, with the digests that prove its content and its place in the
/// stream.
///
/// [`raw_page`] returns it. It has the fields of the record's [`RecordMetadata`], those
/// of the [`ArtifactDescriptor`] of its file, and the prefix hash.
#[derive(Debug, Deserialize)]
pub struct Locator {
	/// As [`RecordMetadata::sequence`].
	pub sequence: String,
	/// As [`RecordMetadata::event_id`].
	pub event_id: String,
	/// As [`RecordMetadata::file_id_hex`].
	pub file_id_hex: String,
	/// As [`RecordMetadata::byte_offset`].
	pub byte_offset: String,
	/// As [`RecordMetadata::received_at_unix`].
	pub received_at_unix: String,
	/// As [`RecordMetadata::raw_bytes`].
	pub raw_bytes: u32,
	/// As [`RecordMetadata::record_sha256`].
	pub record_sha256: String,
	/// As [`RecordMetadata::record_index`].
	pub record_index: u32,
	/// The kind of the file: [`ArtifactDescriptor::kind`].
	pub artifact_kind: ArtifactKind,
	/// The name of the file: [`ArtifactDescriptor::key`].
	pub artifact_key: String,
	/// The prefix hash of this record, in lowercase hexadecimal. It covers all records
	/// from the first to this one. [`save_checkpoint`](crate::save_checkpoint) asks for
	/// it.
	pub prefix_sha256: String,
	/// The digest of the file: [`ArtifactDescriptor::sha256`].
	pub artifact_sha256: String,
	/// The size of the file: [`ArtifactDescriptor::bytes`].
	pub artifact_bytes: u64,
	/// How many records the file has: [`ArtifactDescriptor::records`].
	pub artifact_records: u32,
}
impl Locator {
	/// Whether `record` describes the same record as this locator.
	///
	/// It compares all fields of the metadata, but not the file. So it can tell whether
	/// an archive file still has what was indexed.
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
/// Finds the records after number `after`, in the order of the stream. Use 0 to begin at
/// the first.
///
/// It returns at most `max_records`, 1 to 256, and fewer if their lines have more than 4
/// MiB together. The list is empty if the chain of [`advance_receipt`] ends at `after`.
///
/// # Errors
///
/// Returns an error if `max_records` is out of range, or if the database query fails.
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
