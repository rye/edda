//! An optional copy of the journal archive in PostgreSQL, for queries.
//!
//! The Eddington server stores the journal lines of a commander in files, the *archive*.
//! The crate `edd-journal-archive` explains it. Files are hard to search, so this crate
//! can copy the lines into a table: the *mirror*. It is meant for looking into one's own
//! journal with SQL. The server works without it, and the command
//! `eddington journal-projector` fills it.
//!
//! If the archive and the mirror differ, the archive is what counts. The mirror has the
//! exact bytes of each line, and beside them a few fields such as the event name to
//! search by. Nothing here works out what the events mean for the commander:
//! `edd-commander-state` does that, and does not need the mirror.
//!
//! # Looking into the mirror
//!
//! The table `edda_private.journal_event` has one row for each record. These columns are
//! the most useful:
//!
//! - `event_kind` and `observed_at`: the event name and the time in the line, as text.
//!   They are null if the line has none, or a very long one.
//! - `payload`: the line as `json`, or null if it is not valid JSON. `raw_bytes` always
//!   has the exact line.
//! - `source_sequence`: the number of the record. Sort by it, since times in a journal
//!   can repeat.
//! - `collector_id` and `stream_id`: whose journal it is. Add them to the condition if
//!   the mirror holds several.
//!
//! For example, this finds the latest jumps:
//!
//! ```sql
//! SELECT observed_at, payload->>'StarSystem' AS system
//! FROM edda_private.journal_event
//! WHERE event_kind = 'FSDJump'
//! ORDER BY source_sequence DESC
//! LIMIT 10;
//! ```
//!
//! The lines are private, as `edd-journal-protocol` explains. So only the database user
//! who called [`migrate`] can read the tables, and superusers. To let another user in,
//! grant the rights yourself. The mirror can be in the same database as the tables of
//! `edd-commander`.
//!
//! # Filling the mirror
//!
//! 1. [`migrate`] creates the tables. Calling it again does no harm.
//! 2. [`ArchiveIndex::scan`] reads the archive and remembers where each record is.
//! 3. [`project_once`] copies the records that the mirror lacks, and returns a
//!    [`ProjectionReport`]. Names such as this one call the copying *projecting*.
//!
//! To follow a server that is running, repeat the last two steps. A scan is a view of one
//! moment and does not notice later files. It takes no lock, so the server can go on
//! storing records. Each time, both steps go through all records again, so this takes
//! longer as the journal grows. With `--follow`, the command waits 5 seconds between two
//! passes unless it is told otherwise.
//!
//! [`status`] tells how far the mirror is, without looking at the archive. A backup uses
//! [`verify_archive_mirror`] to compare the two.
//!
//! # How the mirror stays correct
//!
//! The records of a stream are numbered from 1 without gaps, and are copied strictly in
//! that order. A record that has not reached the archive yet therefore holds back those
//! after it. [`ProjectionReport::waiting_for_sequence`] names it.
//!
//! A copied record is not changed again. If the archive and the mirror disagree about
//! one, that is an error and neither is corrected.
use anyhow::{Context, Result, ensure};
use edd_journal_archive::{ArchiveBatch as StoredBatch, StoredRecord};
use edd_journal_protocol::{JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS, MAX_RECORD_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{
	collections::{BTreeMap, HashMap},
	fs,
	path::{Path, PathBuf},
};

const MIGRATION: &str = include_str!("../../migrations/0002_private_journal.sql");
const MAX_ARCHIVE_BYTES: u64 = (MAX_BATCH_BYTES * 2) as u64;
const MAX_TRANSACTION_RAW_BYTES: usize = 4 * 1024 * 1024;

/// Whose journal is in an archive. The file `enrollment.json` in the archive holds it.
///
/// An archive belongs to one collector and one stream for good.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Enrollment {
	/// The collector that the archive accepts records from: 1 to 128 bytes.
	pub collector_id: String,
	/// The stream that the archive holds: 1 to 128 bytes. The collector makes it up once,
	/// and all numbers of records count within it.
	pub stream_id: String,
}

#[derive(Clone)]
enum Location {
	Legacy(PathBuf),
	Batch { path: PathBuf, index: usize },
}

struct Metadata {
	sha256: String,
	location: Location,
}

/// Where each record of an archive is, as [`scan`](ArchiveIndex::scan) found it.
///
/// It holds the place and a digest of every record in memory, a few hundred bytes for
/// each, but not the lines: those are read from the files again when they are needed. If
/// a file was changed in between, reading fails.
pub struct ArchiveIndex {
	/// Whose journal it is.
	pub enrollment: Enrollment,
	records: BTreeMap<u64, Metadata>,
	cache: Option<(PathBuf, Vec<StoredRecord>)>,
}

impl std::fmt::Debug for ArchiveIndex {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ArchiveIndex")
			.field("records", &self.records.len())
			.finish_non_exhaustive()
	}
}

fn identifier(value: &str, max: usize) -> bool {
	!value.is_empty() && value.len() <= max && !value.contains('\0')
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
	ensure!(
		fs::symlink_metadata(path)?.file_type().is_file(),
		"archive input must be a regular file"
	);
	ensure!(
		fs::metadata(path)?.len() <= limit,
		"archive file exceeds bounded read limit"
	);
	let bytes = edd_journal_archive::read_bytes(&mut fs::File::open(path)?, limit)?;
	Ok(serde_json::from_slice(&bytes)?)
}

fn validate(stored: &StoredRecord) -> Result<()> {
	let record = &stored.record;
	ensure!(record.sequence > 0, "source sequence must start at one");
	ensure!(
		identifier(&record.file_id, 256),
		"invalid transport file identity"
	);
	ensure!(
		record.raw_line.len() <= MAX_RECORD_BYTES && record.raw_line.ends_with('\n'),
		"oversized or incomplete journal line"
	);
	ensure!(
		!record.raw_line[..record.raw_line.len() - 1].contains('\n'),
		"transport record contains multiple lines"
	);
	ensure!(
		record
			.byte_offset
			.checked_add(record.raw_line.len() as u64)
			.is_some(),
		"source offset overflow"
	);
	ensure!(
		record.expected_event_id() == record.event_id,
		"source record digest mismatch"
	);
	Ok(())
}

fn digest(stored: &StoredRecord) -> Result<String> {
	Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(stored)?)))
}

impl ArchiveIndex {
	/// Reads the whole archive in `directory`, checks every record, and remembers where
	/// it is.
	///
	/// `max_records` limits the memory that this takes: 1 to 5,000,000. An archive with
	/// more records is refused, not cut short.
	///
	/// The files `batches/*.json` and `records/*.json` are read. Anything else in the two
	/// folders is ignored, such as a file that the server is still writing. If an archive
	/// has the same record twice with the same time of arrival, that is fine.
	///
	/// # Errors
	///
	/// Returns an error, for example, if
	///
	/// - `max_records` is out of range or too small for the archive,
	/// - `enrollment.json` is missing or invalid,
	/// - the archive is a restored backup that has not been released for use yet (it
	///   still has the file `.restore-incomplete`),
	/// - a file is not a regular file, is too large, or cannot be decoded,
	/// - a record does not match its digest, or two different records have the same
	///   number.
	pub fn scan(directory: &Path, max_records: usize) -> Result<Self> {
		match fs::symlink_metadata(directory.join(".restore-incomplete")) {
			Ok(_) => {
				anyhow::bail!("restore archive is incomplete; explicit operator recovery required")
			}
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
			Err(error) => return Err(error.into()),
		}
		ensure!(
			(1..=5_000_000).contains(&max_records),
			"invalid metadata index bound"
		);
		let enrollment: Enrollment = read_json(&directory.join("enrollment.json"), 16 * 1024)
			.context("read existing durable archive enrollment")?;
		ensure!(
			identifier(&enrollment.collector_id, 128) && identifier(&enrollment.stream_id, 128),
			"invalid archive enrollment identity"
		);
		let mut index = Self {
			enrollment,
			records: BTreeMap::new(),
			cache: None,
		};
		let mut event_ids = HashMap::new();
		for folder in ["records", "batches"] {
			let path = directory.join(folder);
			if !path.exists() {
				continue;
			}
			for entry in fs::read_dir(&path)? {
				let file = entry?.path();
				if file.extension().and_then(|extension| extension.to_str()) != Some("json") {
					continue;
				}
				if folder == "records" {
					let stored: StoredRecord = read_json(&file, MAX_ARCHIVE_BYTES)?;
					ensure!(
						file.file_name().and_then(|name| name.to_str())
							== Some(format!("{:020}.json", stored.record.sequence).as_str()),
						"legacy archive filename/sequence mismatch"
					);
					index.insert(&stored, Location::Legacy(file), &mut event_ids, max_records)?;
				} else {
					let batch = Self::batch(&file)?;
					for (offset, stored) in batch.records.iter().enumerate() {
						index.insert(
							stored,
							Location::Batch {
								path: file.clone(),
								index: offset,
							},
							&mut event_ids,
							max_records,
						)?;
					}
				}
			}
		}
		Ok(index)
	}

	fn batch(path: &Path) -> Result<StoredBatch> {
		let batch: StoredBatch = read_json(path, MAX_ARCHIVE_BYTES)?;
		ensure!(
			batch.archive_version == edd_journal_archive::ARCHIVE_VERSION
				&& !batch.records.is_empty()
				&& batch.records.len() <= MAX_BATCH_RECORDS,
			"unsupported or invalid archive batch"
		);
		Ok(batch)
	}

	fn insert(
		&mut self,
		stored: &StoredRecord,
		location: Location,
		events: &mut HashMap<String, u64>,
		max_records: usize,
	) -> Result<()> {
		validate(stored)?;
		let sha256 = digest(stored)?;
		if let Some(existing) = self.records.get(&stored.record.sequence) {
			ensure!(
				existing.sha256 == sha256,
				"conflicting source sequence in archive"
			);
			return Ok(()); // exact duplicate facts are harmless; never overwrite
		}
		ensure!(
			!events.contains_key(&stored.record.event_id),
			"source event identity assigned to multiple sequences"
		);
		ensure!(
			self.records.len() < max_records,
			"archive metadata index reached configured record bound"
		);
		events.insert(stored.record.event_id.clone(), stored.record.sequence);
		self.records
			.insert(stored.record.sequence, Metadata { sha256, location });
		Ok(())
	}

	/// How many different records the archive had.
	#[must_use]
	pub fn source_records(&self) -> usize {
		self.records.len()
	}
	/// The highest number of a record in the archive, or 0 if it is empty.
	///
	/// There can be gaps below it, so this can be more than
	/// [`source_records`](Self::source_records).
	#[must_use]
	pub fn highest_sequence(&self) -> u64 {
		self.records
			.last_key_value()
			.map_or(0, |(sequence, _)| *sequence)
	}

	fn read_record(&mut self, sequence: u64) -> Result<StoredRecord> {
		let meta = self
			.records
			.get(&sequence)
			.context("source record unavailable")?;
		let expected = meta.sha256.clone();
		let stored = match meta.location.clone() {
			Location::Legacy(path) => read_json(&path, MAX_ARCHIVE_BYTES)?,
			Location::Batch { path, index } => {
				if self
					.cache
					.as_ref()
					.is_none_or(|(cached, _)| cached != &path)
				{
					self.cache = Some((path.clone(), Self::batch(&path)?.records));
				}
				self.cache
					.as_ref()
					.and_then(|(_, records)| records.get(index))
					.cloned()
					.context("archive locator became invalid")?
			}
		};
		ensure!(
			digest(&stored)? == expected,
			"source record changed after archive snapshot"
		);
		Ok(stored)
	}

	fn contiguous_batch(&mut self, after: u64, max_records: usize) -> Result<Vec<StoredRecord>> {
		let mut output = Vec::new();
		let mut bytes = 0usize;
		let mut sequence = after;
		while output.len() < max_records {
			let Some(next) = sequence.checked_add(1) else {
				break;
			};
			if !self.records.contains_key(&next) {
				break;
			}
			let record = self.read_record(next)?;
			if bytes + record.record.raw_line.len() > MAX_TRANSACTION_RAW_BYTES {
				break;
			}
			bytes += record.record.raw_line.len();
			output.push(record);
			sequence = next;
		}
		Ok(output)
	}
}

/// Convenience metadata is explicitly secondary to the exact raw bytes.
struct Facts {
	raw_line: Option<String>,
	payload: Option<String>,
	parse_status: &'static str,
	event_kind: Option<String>,
	observed_at: Option<String>,
}

fn text_hint(value: Option<&Value>) -> Option<String> {
	value
		.and_then(Value::as_str)
		.filter(|text| text.len() <= 128 && !text.contains('\0'))
		.map(str::to_owned)
}

impl Facts {
	fn from_record(stored: &StoredRecord) -> Self {
		let raw = &stored.record.raw_line;
		let parsed = serde_json::from_str::<Value>(raw).ok();
		Self {
			raw_line: (!raw.contains('\0')).then(|| raw.clone()),
			payload: parsed.as_ref().map(|_| raw.clone()),
			parse_status: if parsed.is_some() {
				"json"
			} else {
				"malformed_json"
			},
			event_kind: parsed
				.as_ref()
				.and_then(|value| text_hint(value.get("event"))),
			observed_at: parsed
				.as_ref()
				.and_then(|value| text_hint(value.get("timestamp"))),
		}
	}
}

/// Creates the tables of the mirror in the schema `edda_private`. If they are there
/// already, it changes nothing.
///
/// # Errors
///
/// Returns an error if the tables were created by a version of Eddington that defines
/// them differently, or if a database operation fails.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock(734781942)")
		.execute(&mut *tx)
		.await?;
	sqlx::raw_sql(
		"CREATE SCHEMA IF NOT EXISTS edda_private; REVOKE ALL ON SCHEMA edda_private \
		FROM PUBLIC; CREATE TABLE IF NOT EXISTS edda_private.schema_migration(version \
		integer PRIMARY KEY,sha256 text NOT NULL);",
	)
	.execute(&mut *tx)
	.await?;
	let sha256 = format!("{:x}", Sha256::digest(MIGRATION.as_bytes()));
	let existing: Option<String> =
		sqlx::query_scalar("SELECT sha256 FROM edda_private.schema_migration WHERE version=1")
			.fetch_optional(&mut *tx)
			.await?;
	if let Some(existing) = existing {
		ensure!(
			existing == sha256,
			"private migration checksum differs; refusing schema drift"
		);
	} else {
		sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
		sqlx::query("INSERT INTO edda_private.schema_migration VALUES(1,$1)")
			.bind(sha256)
			.execute(&mut *tx)
			.await?;
	}
	tx.commit().await?;
	Ok(())
}

/// What one call of [`project_once`] did.
#[derive(Debug, Serialize)]
pub struct ProjectionReport {
	/// The collector of the archive, from its [`Enrollment`].
	pub collector_id: String,
	/// The stream of the archive, from its [`Enrollment`].
	pub stream_id: String,
	/// The mirror has every record up to this number: a decimal number, or `0` if it has
	/// none.
	///
	/// It is text because the number can be too large for a JSON number.
	pub projected_through: String,
	/// How many different records the archive had when it was scanned.
	pub source_records: usize,
	/// How many records this call added to the mirror.
	pub inserted: u64,
	/// How many records were already in the table although the mirror had not counted
	/// them as copied. They were compared with the archive and are correct.
	///
	/// Normally 0, since a record and the count are saved together.
	pub duplicates: u64,
	/// How many records were copied before and compared with the archive again. A call
	/// does this for all of them.
	pub verified_existing: u64,
	/// The number of the missing record that holds back later ones, in decimal. `None` if
	/// the archive has nothing after `projected_through`.
	pub waiting_for_sequence: Option<String>,
	/// Which side counts if the two differ. Always `filesystem_archive`.
	pub raw_authority: &'static str,
	/// What the mirror holds. Always `raw_facts_only`: the lines, but no conclusions from
	/// them.
	pub projection: &'static str,
}

const ROW_COLUMNS: &str = "source_sequence::text AS sequence,event_id,file_id,byte_offset::text AS byte_offset,received_at_unix::text AS received_at_unix,archive_record_sha256,raw_bytes,raw_line,payload::text AS payload,parse_status,event_kind,observed_at";

fn verify_row(row: &sqlx::postgres::PgRow, archive: &ArchiveIndex) -> Result<u64> {
	let sequence: u64 = row.try_get::<String, _>("sequence")?.parse()?;
	let bytes: Vec<u8> = row.try_get("raw_bytes")?;
	let stored = StoredRecord {
		record: JournalRecord {
			sequence,
			event_id: row.try_get("event_id")?,
			file_id: row.try_get("file_id")?,
			byte_offset: row.try_get::<String, _>("byte_offset")?.parse()?,
			raw_line: String::from_utf8(bytes).context("SQL raw facts contain non-UTF8 bytes")?,
		},
		received_at_unix: row.try_get::<String, _>("received_at_unix")?.parse()?,
	};
	validate(&stored)?;
	let expected = archive
		.records
		.get(&sequence)
		.context("already-projected source history is missing from archive")?;
	let stored_hash: String = row.try_get("archive_record_sha256")?;
	ensure!(
		digest(&stored)? == expected.sha256 && stored_hash == expected.sha256,
		"archive/SQL fact conflict; no cursor or facts overwritten"
	);
	let facts = Facts::from_record(&stored);
	ensure!(
		row.try_get::<Option<String>, _>("raw_line")? == facts.raw_line
			&& row.try_get::<Option<String>, _>("payload")? == facts.payload
			&& row.try_get::<String, _>("parse_status")? == facts.parse_status
			&& row.try_get::<Option<String>, _>("event_kind")? == facts.event_kind
			&& row.try_get::<Option<String>, _>("observed_at")? == facts.observed_at,
		"SQL convenience fields conflict with authoritative raw facts"
	);
	Ok(sequence)
}

async fn verify_prefix(
	db: &mut PgConnection,
	archive: &ArchiveIndex,
	mut after: u64,
	through: u64,
	batch_size: usize,
) -> Result<u64> {
	let mut verified = 0;
	while after < through {
		// At most 16 MiB raw source per verification query even for maximum-size lines.
		let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
			"SELECT {ROW_COLUMNS} FROM edda_private.journal_event \
			WHERE collector_id=$1 AND stream_id=$2 \
			AND source_sequence>($3::text)::numeric \
			AND source_sequence<=($4::text)::numeric \
			ORDER BY source_sequence LIMIT $5"
		)))
		.bind(&archive.enrollment.collector_id)
		.bind(&archive.enrollment.stream_id)
		.bind(after.to_string())
		.bind(through.to_string())
		.bind(i64::try_from(batch_size.min(16))?)
		.fetch_all(&mut *db)
		.await?;
		ensure!(
			!rows.is_empty(),
			"SQL cursor exceeds its stored contiguous facts"
		);
		for row in rows {
			let sequence = verify_row(&row, archive)?;
			ensure!(
				after.checked_add(1) == Some(sequence),
				"SQL fact prefix contains a gap"
			);
			after = sequence;
			verified += 1;
		}
	}
	Ok(verified)
}

/// Whether the database has the tables of the mirror. It does not check what is in them.
///
/// # Errors
///
/// Returns an error if the database query fails.
pub async fn archive_mirror_present(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_private.journal_stream') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}
/// What [`verify_archive_mirror`] returns when the database has no mirror. A restore
/// compares this report with the one in the backup.
#[must_use]
pub fn no_archive_mirror() -> Value {
	json!({"present":false,"raw_authority":"filesystem_archive"})
}
/// Compares every record of the mirror with the archive, for a backup. It changes
/// nothing.
///
/// Nothing should write to the archive or the mirror meanwhile. The caller must see to
/// that.
///
/// A database that is backed up can mirror only one stream. If it has several commanders,
/// that must be the one who was enrolled first.
///
/// The result is a JSON report. `present` tells whether there is a mirror, and
/// `raw_authority` is as in [`ProjectionReport`]. If there is a mirror, the report also
/// has `projected_through`, `verified_records`, `source_records` and the `schema_sha256`
/// of its tables. A mirror that is behind the archive is fine.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - a record differs from the archive or is missing in one of them, below
///   `projected_through`,
/// - the mirror holds records above `projected_through`,
/// - the mirror also holds the journal of another collector or stream, since one archive
///   cannot confirm that,
/// - the tables are from another version.
pub async fn verify_archive_mirror(db: &mut PgConnection, archive: &ArchiveIndex) -> Result<Value> {
	if !archive_mirror_present(db).await? {
		return Ok(no_archive_mirror());
	}
	let sha: Option<String> =
		sqlx::query_scalar("SELECT sha256 FROM edda_private.schema_migration WHERE version=1")
			.fetch_optional(&mut *db)
			.await?;
	ensure!(
		sha.as_deref() == Some(format!("{:x}", Sha256::digest(MIGRATION.as_bytes())).as_str()),
		"private mirror migration does not match backup reader"
	);
	let other: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_private.journal_stream WHERE (collector_id,\
		stream_id)<>($1,$2))",
	)
	.bind(&archive.enrollment.collector_id)
	.bind(&archive.enrollment.stream_id)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!other,
		"single-archive backup cannot cover another private stream"
	);
	let cursor: Option<String> = sqlx::query_scalar(
		"SELECT projected_through::text \
		FROM edda_private.journal_stream WHERE collector_id=$1 \
		AND stream_id=$2",
	)
	.bind(&archive.enrollment.collector_id)
	.bind(&archive.enrollment.stream_id)
	.fetch_optional(&mut *db)
	.await?;
	let through: u64 = cursor.as_deref().unwrap_or("0").parse()?;
	let outside: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_private.journal_event WHERE \
		source_sequence>($1::text)::numeric)",
	)
	.bind(through.to_string())
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!outside,
		"private mirror facts exceed their contiguous checkpoint"
	);
	let verified = verify_prefix(db, archive, 0, through, 16).await?;
	Ok(json!({
		"present":true,
		"projected_through":through.to_string(),
		"verified_records":verified,
		"source_records":archive.source_records(),
		"raw_authority":"filesystem_archive",
		"schema_sha256":sha
	}))
}

/// Copies the records of `archive` that the mirror lacks, in order, until none is left or
/// one is missing.
///
/// First it compares all records that were copied before with the archive, so a call
/// takes time even if there is nothing new. It then adds up to `batch_size` records per
/// transaction: 1 to 256, and fewer if their lines are long. If it stops with an error,
/// the finished transactions stay, and the next call goes on from there.
///
/// Two calls for the same stream do not disturb each other: one waits while the other's
/// transaction runs. The index is mutable only because it keeps the last file that it
/// read. It can be used for several calls.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - `batch_size` is out of range,
/// - [`migrate`] was not called before,
/// - a record in the mirror differs from the archive, or the archive no longer has it,
/// - a file of the archive was changed after the scan.
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
pub async fn project_once(
	db: &mut PgConnection,
	archive: &mut ArchiveIndex,
	batch_size: usize,
) -> Result<ProjectionReport> {
	ensure!((1..=256).contains(&batch_size), "batch size must be 1–256");
	let mut report = ProjectionReport {
		collector_id: archive.enrollment.collector_id.clone(),
		stream_id: archive.enrollment.stream_id.clone(),
		projected_through: "0".into(),
		source_records: archive.source_records(),
		inserted: 0,
		duplicates: 0,
		verified_existing: 0,
		waiting_for_sequence: None,
		raw_authority: "filesystem_archive",
		projection: "raw_facts_only",
	};
	let lock_key = stream_lock_key(&report.collector_id, &report.stream_id);
	let mut verified_through = 0u64;
	loop {
		let mut tx = db.begin().await?;
		sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
			.bind(&lock_key)
			.execute(&mut *tx)
			.await?;
		sqlx::query(
			"INSERT INTO edda_private.journal_stream(collector_id,stream_id) \
			VALUES($1,$2) ON CONFLICT DO NOTHING",
		)
		.bind(&report.collector_id)
		.bind(&report.stream_id)
		.execute(&mut *tx)
		.await
		.context("open private stream; run the explicit projector migrate command first")?;
		let cursor: String = sqlx::query_scalar(
			"SELECT projected_through::text \
			FROM edda_private.journal_stream WHERE collector_id=$1 \
			AND stream_id=$2 FOR UPDATE",
		)
		.bind(&report.collector_id)
		.bind(&report.stream_id)
		.fetch_one(&mut *tx)
		.await?;
		let cursor: u64 = cursor.parse()?;
		ensure!(
			cursor >= verified_through,
			"private cursor moved backwards during projection"
		);
		report.verified_existing +=
			verify_prefix(&mut tx, archive, verified_through, cursor, batch_size).await?;
		let records = archive.contiguous_batch(cursor, batch_size)?;
		if records.is_empty() {
			report.projected_through = cursor.to_string();
			if archive.highest_sequence() > cursor {
				report.waiting_for_sequence =
					cursor.checked_add(1).map(|sequence| sequence.to_string());
			}
			tx.commit().await?;
			return Ok(report);
		}
		let mut last = cursor;
		let mut inserted = 0;
		let mut duplicates = 0;
		for stored in records {
			let record = &stored.record;
			let facts = Facts::from_record(&stored);
			let result = sqlx::query(
				"INSERT INTO edda_private.journal_event(collector_id,stream_id,\
				source_sequence,event_id,file_id,byte_offset,received_at_unix,\
				archive_record_sha256,raw_bytes,raw_line,payload,parse_status,event_kind,\
				observed_at) \
				VALUES($1,$2,($3::text)::numeric,$4,$5,($6::text)::numeric,\
				($7::text)::numeric,$8,$9,$10,($11::text)::json,$12,$13,$14) \
				ON CONFLICT DO NOTHING",
			)
			.bind(&report.collector_id)
			.bind(&report.stream_id)
			.bind(record.sequence.to_string())
			.bind(&record.event_id)
			.bind(&record.file_id)
			.bind(record.byte_offset.to_string())
			.bind(stored.received_at_unix.to_string())
			.bind(digest(&stored)?)
			.bind(record.raw_line.as_bytes())
			.bind(&facts.raw_line)
			.bind(&facts.payload)
			.bind(facts.parse_status)
			.bind(&facts.event_kind)
			.bind(&facts.observed_at)
			.execute(&mut *tx)
			.await?;
			if result.rows_affected() == 1 {
				inserted += 1;
			} else {
				let existing = sqlx::query(sqlx::AssertSqlSafe(format!(
					"SELECT {ROW_COLUMNS} FROM edda_private.journal_event \
					WHERE collector_id=$1 AND stream_id=$2 \
					AND source_sequence=($3::text)::numeric"
				)))
				.bind(&report.collector_id)
				.bind(&report.stream_id)
				.bind(record.sequence.to_string())
				.fetch_optional(&mut *tx)
				.await?
				.context("event identity is already assigned to a different SQL sequence")?;
				verify_row(&existing, archive)?;
				duplicates += 1;
			}
			last = record.sequence;
		}
		let updated = sqlx::query(
			"UPDATE edda_private.journal_stream \
			SET projected_through=($3::text)::numeric,updated_at=now() \
			WHERE collector_id=$1 AND stream_id=$2 \
			AND projected_through=($4::text)::numeric",
		)
		.bind(&report.collector_id)
		.bind(&report.stream_id)
		.bind(last.to_string())
		.bind(cursor.to_string())
		.execute(&mut *tx)
		.await?;
		ensure!(
			updated.rows_affected() == 1,
			"private cursor changed concurrently"
		);
		tx.commit().await?;
		report.inserted += inserted;
		report.duplicates += duplicates;
		// Facts from this transaction are already verified against the source.
		verified_through = last;
	}
}

/// Reports how far the mirror of one stream is. It does not look at the archive.
///
/// The result is JSON with `collector_id`, `stream_id`, `projected_through` (`null` if
/// the stream was never copied), `stored_events` (the number of records), and
/// `raw_authority` and `projection` as in [`ProjectionReport`].
///
/// # Errors
///
/// Returns an error if an ID is empty, too long or has a NUL character, or if the
/// database query fails. It also fails if [`migrate`] was not called before.
pub async fn status(db: &mut PgConnection, collector_id: &str, stream_id: &str) -> Result<Value> {
	ensure!(
		identifier(collector_id, 128) && identifier(stream_id, 128),
		"invalid private stream identity"
	);
	let cursor: Option<String> = sqlx::query_scalar(
		"SELECT projected_through::text \
		FROM edda_private.journal_stream WHERE collector_id=$1 \
		AND stream_id=$2",
	)
	.bind(collector_id)
	.bind(stream_id)
	.fetch_optional(&mut *db)
	.await?;
	let stored: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_private.journal_event \
		WHERE collector_id=$1 AND stream_id=$2",
	)
	.bind(collector_id)
	.bind(stream_id)
	.fetch_one(&mut *db)
	.await?;
	Ok(
		json!({"collector_id":collector_id,"stream_id":stream_id,"projected_through":cursor,
        "stored_events":stored,"raw_authority":"filesystem_archive","projection":"raw_facts_only"}),
	)
}

/// Projectors of every version must hash the same key to exclude each other.
fn stream_lock_key(collector_id: &str, stream_id: &str) -> String {
	format!(
		"edda-private-journal:{}:{collector_id}:{stream_id}",
		collector_id.len()
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_journal_protocol::event_id;

	#[test]
	fn stream_lock_key_matches_earlier_projectors() {
		assert_eq!(
			format!(
				"{:x}",
				Sha256::digest(stream_lock_key("synthetic", "stream"))
			),
			"20b3deb59303285b32decc9459cc6dde797d5ac19db58bf2808f221d67f29e36"
		);
	}

	struct Temp(PathBuf);
	impl Temp {
		fn new() -> Self {
			let path = std::env::temp_dir()
				.join(format!("edd-private-journal-test-{}", uuid::Uuid::new_v4()));
			fs::create_dir_all(path.join("records")).unwrap();
			fs::create_dir_all(path.join("batches")).unwrap();
			fs::write(
				path.join("enrollment.json"),
				br#"{"collector_id":"synthetic","stream_id":"stream"}"#,
			)
			.unwrap();
			Self(path)
		}
		fn legacy(&self, stored: &StoredRecord) {
			fs::write(
				self.0
					.join("records")
					.join(format!("{:020}.json", stored.record.sequence)),
				serde_json::to_vec(stored).unwrap(),
			)
			.unwrap();
		}
		fn batch(&self, records: Vec<StoredRecord>) {
			fs::write(
				self.0
					.join("batches")
					.join(format!("{}.json", uuid::Uuid::new_v4())),
				serde_json::to_vec(&StoredBatch {
					archive_version: 1,
					records,
				})
				.unwrap(),
			)
			.unwrap();
		}
	}
	impl Drop for Temp {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	fn record(sequence: u64, raw: &str) -> StoredRecord {
		let raw_line = format!("{raw}\n");
		let file_id = "synthetic-file".to_owned();
		let byte_offset = sequence * 100;
		StoredRecord {
			record: JournalRecord {
				sequence,
				event_id: event_id(&file_id, byte_offset, &raw_line),
				file_id,
				byte_offset,
				raw_line,
			},
			received_at_unix: 1_000,
		}
	}

	#[test]
	fn mixed_archives_plan_only_contiguous_bounded_prefix_and_reopen_idempotently() {
		let temp = Temp::new();
		temp.legacy(&record(
			1,
			r#"{"event":"Location","SystemAddress":18446744073709551615}"#,
		));
		temp.batch(vec![
			record(2, r#"{"event":"Materials"}"#),
			record(4, r#"{"event":"Future"}"#),
		]);
		fs::write(temp.0.join("batches/.unfinished.tmp"), b"partial write").unwrap();
		let mut archive = ArchiveIndex::scan(&temp.0, 100).unwrap();
		assert_eq!(archive.source_records(), 3);
		assert_eq!(archive.highest_sequence(), 4);
		let first = archive.contiguous_batch(0, 256).unwrap();
		assert_eq!(
			first.iter().map(|r| r.record.sequence).collect::<Vec<_>>(),
			vec![1, 2]
		);
		assert_eq!(archive.contiguous_batch(0, 1).unwrap().len(), 1);
		assert_eq!(
			archive.contiguous_batch(2, 256).unwrap(),
			[] as [StoredRecord; 0]
		);
		temp.batch(vec![record(3, r#"{"event":"Bounty","TotalReward":12}"#)]);
		let mut reopened = ArchiveIndex::scan(&temp.0, 100).unwrap();
		assert_eq!(
			reopened
				.contiguous_batch(2, 256)
				.unwrap()
				.iter()
				.map(|r| r.record.sequence)
				.collect::<Vec<_>>(),
			vec![3, 4]
		);
		assert_eq!(first[0], reopened.read_record(1).unwrap());
	}

	#[test]
	fn conflicts_and_invalid_input_fail_before_projection_planning() {
		let temp = Temp::new();
		let first = record(1, r#"{"event":"One"}"#);
		temp.legacy(&first);
		temp.batch(vec![first.clone()]); // exact source duplication is idempotent
		assert_eq!(
			ArchiveIndex::scan(&temp.0, 100).unwrap().source_records(),
			1
		);
		temp.batch(vec![record(1, r#"{"event":"Changed"}"#)]);
		ArchiveIndex::scan(&temp.0, 100).unwrap_err();

		let temp = Temp::new();
		let mut duplicate_identity = first.clone();
		duplicate_identity.record.sequence = 2;
		temp.batch(vec![first.clone(), duplicate_identity]);
		ArchiveIndex::scan(&temp.0, 100).unwrap_err();

		let temp = Temp::new();
		let mut invalid = record(2, r#"{"event":"Two"}"#);
		invalid.record.event_id = "bad-digest".into();
		temp.batch(vec![first, invalid]);
		ArchiveIndex::scan(&temp.0, 100).unwrap_err();
	}

	#[test]
	fn source_rewrite_after_snapshot_fails_without_advancing_any_cursor() {
		let temp = Temp::new();
		temp.legacy(&record(1, r#"{"event":"Original"}"#));
		let mut archive = ArchiveIndex::scan(&temp.0, 100).unwrap();
		temp.legacy(&record(1, r#"{"event":"Rewritten"}"#));
		archive.contiguous_batch(0, 256).unwrap_err();
		// Planning has no cursor mutation or source writes; a fresh scan explicitly
		// sees a different digest which SQL prefix verification must reject.
		let replacement = ArchiveIndex::scan(&temp.0, 100).unwrap();
		assert_ne!(archive.records[&1].sha256, replacement.records[&1].sha256);
	}

	#[test]
	fn metadata_and_artifact_limits_bound_memory_without_dropping_records() {
		let temp = Temp::new();
		temp.batch(vec![record(1, "{}"), record(2, "{}")]);
		ArchiveIndex::scan(&temp.0, 1).unwrap_err();
		let temp = Temp::new();
		fs::write(
			temp.0.join("batches/oversized.json"),
			vec![b' '; usize::try_from(MAX_ARCHIVE_BYTES).unwrap() + 1],
		)
		.unwrap();
		ArchiveIndex::scan(&temp.0, 100).unwrap_err();
	}

	#[test]
	fn unknown_json_numbers_and_nul_fields_remain_lossless_raw_facts() {
		let raw = r#"{"event":"Future","unknown":{"number":1e100000,"text":"\u0000"}}"#;
		let stored = record(1, raw);
		let facts = Facts::from_record(&stored);
		assert_eq!(facts.parse_status, "json");
		assert_eq!(
			facts.payload.as_deref(),
			Some(stored.record.raw_line.as_str())
		);
		assert_eq!(facts.event_kind.as_deref(), Some("Future"));
		let malformed = record(2, "bad JSON\0");
		let facts = Facts::from_record(&malformed);
		assert_eq!(facts.parse_status, "malformed_json");
		assert!(facts.raw_line.is_none() && facts.payload.is_none());
		assert!(malformed.record.raw_line.as_bytes().contains(&0));
		let facts = Facts::from_record(&record(3, r#"{"event":"\u0000","timestamp":"\u0000"}"#));
		assert_eq!(facts.parse_status, "json");
		assert!(facts.event_kind.is_none() && facts.observed_at.is_none());
		assert!(facts.payload.is_some());
	}
}
