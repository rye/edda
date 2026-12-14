//! Durable indexed capture spool. SQLite WAL/FULL commits replace per-message
//! files; source payloads and sequence numbers survive migration unchanged.
use crate::storage;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
	collections::HashSet,
	fs,
	path::{Path, PathBuf},
	sync::Arc,
	time::{Duration, SystemTime, UNIX_EPOCH},
};

const APPLICATION_ID: i64 = 1_162_105_138;
const SCHEMA: &str = include_str!("spool.sql");
const FENCE: &[u8] = b"EDDN queue format 2: messages are in queue.sqlite. This file prevents legacy binaries from recreating the flat-file queue.\n";

#[must_use]
pub fn exists(root: &Path) -> bool {
	root.join("queue.sqlite").is_file()
		|| root.join("queue").is_dir()
		|| root.join("queue-migration.json").is_file()
}
fn ready(root: &Path) -> Result<()> {
	let marker = root.join("queue-migration.json");
	if marker.exists() {
		let state: Value = storage::load(&marker)?;
		ensure!(
			state["phase"] == "complete",
			"queue conversion is incomplete; resume scripts/galaxy-queue-migrate.py"
		);
		ensure!(
			root.join("queue.sqlite").is_file(),
			"completed queue database unavailable; refusing empty replacement"
		);
	}
	Ok(())
}
/// Open a spool-side database with the spool's durability and symlink rules.
pub(crate) fn database(path: &Path, create: bool, label: &str) -> Result<Connection> {
	if path.exists() {
		ensure!(
			!fs::symlink_metadata(path)?.file_type().is_symlink(),
			"{label} must not be a symlink"
		);
	}
	let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
		| OpenFlags::SQLITE_OPEN_NO_MUTEX
		| OpenFlags::SQLITE_OPEN_NOFOLLOW;
	if create {
		flags |= OpenFlags::SQLITE_OPEN_CREATE;
	}
	// macOS /var is itself a symlink. Resolve trusted parents while keeping
	// NOFOLLOW protection for the database file itself.
	let path = fs::canonicalize(path.parent().context("database parent missing")?)?
		.join(path.file_name().context("database filename missing")?);
	let db = Connection::open_with_flags(path, flags)?;
	db.busy_timeout(Duration::from_secs(30))?;
	db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA wal_autocheckpoint=1000;")?;
	Ok(db)
}
pub(crate) fn connection(path: &Path, create: bool) -> Result<Connection> {
	let db = database(path, create, "queue database")?;
	if !create {
		let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
		let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
		ensure!(
			app == APPLICATION_ID && version == 2,
			"unknown queue database format"
		);
	}
	Ok(db)
}
/// # Errors
/// Returns an error if the spool database or its format marker cannot be initialized.
pub fn initialize(root: &Path) -> Result<()> {
	ready(root)?;
	ensure!(
		!root.join("queue").is_dir(),
		"legacy queue requires scripts/galaxy-queue-migrate.py before capture"
	);
	if root.join("queue.sqlite").exists() {
		if !root.join("queue").exists() {
			storage::atomic_raw(&root.join("queue"), FENCE)?;
		}
		return Ok(());
	}
	ensure!(
		!root.join("queue").exists(),
		"unknown queue fence without database"
	);
	let db = connection(&root.join("queue.sqlite"), true)?;
	db.execute_batch(SCHEMA)?;
	let next = storage::ack(root)?
		.checked_add(1)
		.context("queue sequence overflow")?;
	db.execute(
		"UPDATE queue_meta SET next_sequence=?1",
		[i64::try_from(next)?],
	)?;
	drop(db);
	storage::atomic_raw(&root.join("queue"), FENCE)
}

pub struct Record {
	payload: Vec<u8>,
	checksum: [u8; 32],
	pub captured_at: chrono::DateTime<chrono::Utc>,
}

impl Record {
	/// # Errors
	/// Returns an error if the record cannot be encoded or the timestamp precedes the Unix epoch.
	pub fn encode(value: &Value, received_at: SystemTime) -> Result<Self> {
		received_at.duration_since(UNIX_EPOCH)?;
		let mut payload = serde_json::to_vec(value)?;
		payload.push(b'\n');
		Ok(Self {
			checksum: Sha256::digest(&payload).into(),
			payload,
			captured_at: received_at.into(),
		})
	}

	/// The encoded JSON line stored in SQLite and covered by the checksum.
	#[must_use]
	pub fn payload(&self) -> &[u8] {
		&self.payload
	}

	#[must_use]
	pub fn checksum(&self) -> &[u8; 32] {
		&self.checksum
	}

	/// Unix timestamp in seconds at receive time.
	#[must_use]
	pub fn captured_at(&self) -> i64 {
		self.captured_at.timestamp()
	}

	#[must_use]
	pub fn payload_len(&self) -> usize {
		self.payload.len()
	}
}

/// Exclusive ownership of one capture spool, shared with its writer.
#[derive(Clone)]
pub struct CaptureLock {
	root: PathBuf,
	_file: Arc<fs::File>,
}

impl CaptureLock {
	/// Acquire exclusive access to this spool's capture log and writer.
	///
	/// # Errors
	/// Returns an error if the lock is held or cannot be acquired.
	pub fn acquire(root: &Path) -> Result<Self> {
		let file = storage::lock(root, "capture.lock").map_err(|error| {
			if error.downcast_ref::<std::io::Error>().is_some_and(|io| {
				io.kind() == std::io::ErrorKind::WouldBlock
					|| io.raw_os_error() == fs2::lock_contended_error().raw_os_error()
			}) {
				anyhow::anyhow!("capture lock is held by another process")
			} else {
				error.context("acquire capture lock")
			}
		})?;
		Ok(Self {
			root: root.to_owned(),
			_file: Arc::new(file),
		})
	}

	/// Append an event to the capture log while holding the spool lock.
	///
	/// # Errors
	/// Returns an error if the event cannot be written and synchronized.
	pub fn record_event(
		&self,
		kind: &str,
		detail: &str,
		at: chrono::DateTime<chrono::Utc>,
		last_durable_at: Option<chrono::DateTime<chrono::Utc>>,
	) -> Result<()> {
		crate::events::write_capture_event(&self.root, kind, detail, at, last_durable_at)
	}
}

pub struct Queue {
	root: PathBuf,
	db: Connection,
	max: u64,
	reserve: u64,
	_lock: CaptureLock,
}
impl Queue {
	/// # Errors
	/// Returns an error if the capture lock or queue database cannot be opened.
	pub fn open(root: &Path, max: u64, reserve: u64) -> Result<Self> {
		Self::open_locked(&CaptureLock::acquire(root)?, max, reserve)
	}

	/// # Errors
	/// Returns an error if the queue database cannot be opened for this capture lock.
	pub fn open_locked(lock: &CaptureLock, max: u64, reserve: u64) -> Result<Self> {
		let root = lock.root.as_path();
		ready(root)?;
		ensure!(
			!root.join("queue").is_dir(),
			"legacy queue requires scripts/galaxy-queue-migrate.py before capture"
		);
		let db = connection(&root.join("queue.sqlite"), false)?;
		Ok(Self {
			root: root.into(),
			db,
			max,
			reserve,
			_lock: lock.clone(),
		})
	}

	/// Find the last retained receipt stamped before `at`.
	///
	/// # Errors
	/// Returns an error if the spool cannot be read.
	pub fn last_capture_before(
		&self,
		at: chrono::DateTime<chrono::Utc>,
	) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
		let timestamp: Option<i64> = self
			.db
			.query_row(
				"SELECT captured_at FROM messages WHERE captured_at <= ?1 ORDER BY sequence DESC LIMIT 1",
				[at.timestamp()],
				|row| row.get(0),
			)
			.optional()?;
		Ok(timestamp
			.and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
			.filter(|time| *time < at))
	}
	#[cfg(test)]
	/// # Errors
	/// Returns an error if SQLite refuses the busy handler.
	pub fn set_busy_handler(&self, handler: fn(i32) -> bool) -> Result<()> {
		Ok(self.db.busy_handler(Some(handler))?)
	}

	#[cfg(test)]
	/// # Errors
	/// Returns an error if the record cannot be encoded or committed.
	pub fn push(&mut self, value: &Value) -> Result<u64> {
		self.push_batch(&[Record::encode(value, SystemTime::now())?])
	}

	/// Commit a nonempty ordered batch, returning its first sequence.
	///
	/// # Errors
	/// Returns an error if the batch is empty, violates a space limit, or cannot be committed.
	pub fn push_batch(&mut self, records: &[Record]) -> Result<u64> {
		ensure!(!records.is_empty(), "empty capture batch");
		let batch_bytes: u64 = records
			.iter()
			.map(|record| record.payload_len() as u64)
			.sum();
		ensure!(
			fs2::available_space(&self.root)? >= self.reserve.saturating_add(batch_bytes),
			"LOSS RISK: free disk reserve reached; capture stopped"
		);
		let tx = self
			.db
			.transaction_with_behavior(TransactionBehavior::Immediate)?;
		let (seq, bytes): (i64, i64) = tx.query_row(
			"SELECT next_sequence, logical_bytes FROM queue_meta WHERE id=1",
			[],
			|r| Ok((r.get(0)?, r.get(1)?)),
		)?;
		ensure!(
			u64::try_from(bytes)
				.ok()
				.and_then(|bytes| bytes.checked_add(batch_bytes))
				.is_some_and(|n| n <= self.max),
			"LOSS RISK: queue quota reached; capture stopped"
		);
		let sequence = u64::try_from(seq)?;
		let next = seq
			.checked_add(i64::try_from(records.len())?)
			.context("queue sequence overflow")?;
		{
			let mut insert = tx.prepare_cached("INSERT INTO messages VALUES(?1,?2,?3,?4)")?;
			for (sequence, record) in (seq..next).zip(records) {
				insert.execute(params![
					sequence,
					record.payload(),
					record.checksum().as_slice(),
					record.captured_at()
				])?;
			}
		}
		tx.execute("UPDATE queue_meta SET next_sequence=?1 WHERE id=1", [next])?;
		tx.commit()?;
		Ok(sequence)
	}
}

pub enum Reader {
	Sqlite(Connection),
	Legacy(PathBuf),
}

#[derive(Serialize)]
#[serde(tag = "format")]
pub enum QueueSummary {
	#[serde(rename = "sqlite-wal-v2")]
	Sqlite {
		queue_records: i64,
		queue_bytes: i64,
		pending: i64,
		quarantine_records: i64,
	},
	#[serde(rename = "legacy-files")]
	Legacy {
		queue_records: usize,
		queue_bytes: u64,
		pending: usize,
	},
}

impl Reader {
	/// # Errors
	/// Returns an error if the spool is missing, ambiguous, or unreadable.
	pub fn open(root: &Path) -> Result<Self> {
		ready(root)?;
		if root.join("queue.sqlite").exists() {
			ensure!(
				!root.join("queue").is_dir(),
				"ambiguous legacy and SQLite queues; capture remains stopped"
			);
			Ok(Self::Sqlite(connection(&root.join("queue.sqlite"), false)?))
		} else {
			ensure!(root.join("queue").is_dir(), "queue unavailable; run init");
			Ok(Self::Legacy(root.into()))
		}
	}
	/// # Errors
	/// Returns an error if the queue cannot be inspected.
	pub fn contains(&self, seq: u64) -> Result<bool> {
		match self {
			Self::Sqlite(db) => Ok(db
				.query_row(
					"SELECT 1 FROM messages WHERE sequence=?1",
					[i64::try_from(seq)?],
					|_| Ok(()),
				)
				.optional()?
				.is_some()),
			Self::Legacy(root) => Ok(root.join("queue").join(format!("{seq:020}.json")).is_file()),
		}
	}
	/// # Errors
	/// Returns an error if the queue watermark cannot be read.
	pub fn latest(&self) -> Result<u64> {
		match self {
			Self::Sqlite(db) => Ok(u64::try_from(db.query_row(
				"SELECT coalesce(max(sequence),0) FROM messages",
				[],
				|r| r.get::<_, i64>(0),
			)?)?),
			Self::Legacy(root) => Ok(storage::records(root)?.last().map_or(0, |r| r.0)),
		}
	}
	/// Up to `limit` retained messages after `after` and through `through`, in
	/// order. Deleted sequences are skipped. Each call is its own short read
	/// transaction, so a long scan does not keep capture's WAL from shrinking.
	///
	/// # Errors
	/// Returns an error for a legacy queue, or if a message is unreadable or corrupted.
	pub fn retained_after(
		&self,
		after: u64,
		through: u64,
		limit: usize,
	) -> Result<Vec<(u64, Vec<u8>)>> {
		let Self::Sqlite(db) = self else {
			anyhow::bail!("scanning a legacy queue requires scripts/galaxy-queue-migrate.py");
		};
		db.prepare_cached(
			"SELECT sequence,payload,sha256 FROM messages WHERE sequence>?1 AND sequence<=?2 ORDER BY sequence LIMIT ?3",
		)?
		.query_map(
			params![
				i64::try_from(after)?,
				i64::try_from(through)?,
				i64::try_from(limit)?
			],
			|r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get::<_, Vec<u8>>(2)?)),
		)?
		.map(|row| {
			let (sequence, payload, hash): (i64, Vec<u8>, Vec<u8>) = row?;
			ensure!(
				Sha256::digest(&payload).as_slice() == hash,
				"queue payload checksum mismatch at {sequence}"
			);
			Ok((u64::try_from(sequence)?, payload))
		})
		.collect()
	}
	/// # Errors
	/// Returns an error if the sequence is absent, unreadable, or corrupted.
	pub fn raw(&self, seq: u64) -> Result<Vec<u8>> {
		match self {
			Self::Sqlite(db) => {
				let (payload, hash): (Vec<u8>, Vec<u8>) = db
					.query_row(
						"SELECT payload,sha256 FROM messages WHERE sequence=?1",
						[i64::try_from(seq)?],
						|r| Ok((r.get(0)?, r.get(1)?)),
					)
					.with_context(|| format!("queue sequence gap at {seq}"))?;
				ensure!(
					Sha256::digest(&payload).as_slice() == hash,
					"queue payload checksum mismatch at {seq}"
				);
				Ok(payload)
			}
			Self::Legacy(root) => Ok(fs::read(
				root.join("queue").join(format!("{seq:020}.json")),
			)?),
		}
	}
	/// # Errors
	/// Returns an error if the queue cannot be inspected.
	pub fn summary(&self, ack: u64) -> Result<QueueSummary> {
		match self {
			Self::Sqlite(db) => {
				let (count, bytes): (i64, i64) = db.query_row(
					"SELECT record_count,logical_bytes FROM queue_meta WHERE id=1",
					[],
					|r| Ok((r.get(0)?, r.get(1)?)),
				)?;
				let pending: i64 = db.query_row(
					"SELECT count(*) FROM messages WHERE sequence>?1",
					[i64::try_from(ack)?],
					|r| r.get(0),
				)?;
				let quarantined: i64 =
					db.query_row("SELECT count(*) FROM quarantine", [], |r| r.get(0))?;
				Ok(QueueSummary::Sqlite {
					queue_records: count,
					queue_bytes: bytes,
					pending,
					quarantine_records: quarantined,
				})
			}
			Self::Legacy(root) => {
				let rows = storage::records(root)?;
				let bytes: u64 = rows
					.iter()
					.map(|(_, p)| p.metadata().map(|m| m.len()))
					.collect::<std::io::Result<Vec<_>>>()?
					.into_iter()
					.sum();
				Ok(QueueSummary::Legacy {
					queue_records: rows.len(),
					queue_bytes: bytes,
					pending: rows.iter().filter(|r| r.0 > ack).count(),
				})
			}
		}
	}
	/// # Errors
	/// Returns an error if the pending queue cannot be inspected.
	pub fn pending_schemas(&self, ack: u64, limit: usize) -> Result<Vec<String>> {
		fn schema(raw: &[u8]) -> String {
			serde_json::from_slice::<Value>(raw)
				.ok()
				.and_then(|v| v["$schemaRef"].as_str().map(str::to_owned))
				.unwrap_or_else(|| "malformed/missing".into())
		}
		match self {
			Self::Sqlite(db) => Ok(db
				.prepare(
					"SELECT payload FROM messages WHERE sequence>?1 ORDER BY sequence LIMIT ?2",
				)?
				.query_map(params![i64::try_from(ack)?, i64::try_from(limit)?], |r| {
					r.get::<_, Vec<u8>>(0).map(|raw| schema(&raw))
				})?
				.collect::<rusqlite::Result<Vec<_>>>()?),
			Self::Legacy(root) => storage::records(root)?
				.into_iter()
				.filter(|r| r.0 > ack)
				.take(limit)
				.map(|(_, p)| Ok(schema(&fs::read(p)?)))
				.collect(),
		}
	}
	/// The message at `sequence`, or `None` if the queue does not hold it.
	///
	/// # Errors
	/// Returns an error if the message is unreadable or fails its checksum.
	pub fn message(&self, sequence: u64) -> Result<Option<Message>> {
		match self {
			Self::Sqlite(db) => {
				let row: Option<(Vec<u8>, Vec<u8>, i64)> = db
					.prepare_cached(
						"SELECT payload, sha256, captured_at FROM messages WHERE sequence = ?1",
					)?
					.query_row([i64::try_from(sequence)?], |r| {
						Ok((r.get(0)?, r.get(1)?, r.get(2)?))
					})
					.optional()?;
				let Some((payload, hash, captured_at)) = row else {
					return Ok(None);
				};
				let checksum: [u8; 32] = Sha256::digest(&payload).into();
				ensure!(
					checksum.as_slice() == hash,
					"queue payload checksum mismatch at {sequence}"
				);
				Ok(Some(Message {
					sequence,
					payload,
					captured_at,
					checksum,
				}))
			}
			Self::Legacy(root) => {
				let path = root.join("queue").join(format!("{sequence:020}.json"));
				let payload = match fs::read(&path) {
					Ok(payload) => payload,
					Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
					Err(error) => return Err(error.into()),
				};
				Ok(Some(Message {
					sequence,
					checksum: Sha256::digest(&payload).into(),
					payload,
					captured_at: modified(&path)?,
				}))
			}
		}
	}
	/// The first retained sequence in `from..=through`.
	///
	/// # Errors
	/// Returns an error if the queue cannot be read.
	pub fn next_retained(&self, from: u64, through: u64) -> Result<Option<u64>> {
		match self {
			Self::Sqlite(db) => Ok(db
				.query_row(
					"SELECT min(sequence) FROM messages WHERE sequence BETWEEN ?1 AND ?2",
					[i64::try_from(from)?, i64::try_from(through)?],
					|r| r.get::<_, Option<i64>>(0),
				)?
				.map(i64::unsigned_abs)),
			Self::Legacy(root) => Ok(storage::records(root)?
				.into_iter()
				.map(|record| record.0)
				.find(|sequence| (from..=through).contains(sequence))),
		}
	}
	/// Up to `limit` consecutive retained messages, stopping after about
	/// `bytes` of payload. Payload checksums are not verified here. Each call
	/// is its own read transaction, so a long scan never pins the WAL that
	/// capture is appending to.
	///
	/// # Errors
	/// Returns an error for a legacy queue, or if the queue cannot be read.
	pub fn page(
		&self,
		from: u64,
		through: u64,
		limit: usize,
		bytes: usize,
	) -> Result<Vec<Message>> {
		let Self::Sqlite(db) = self else {
			anyhow::bail!("scanning a legacy queue requires scripts/galaxy-queue-migrate.py");
		};
		let mut statement = db.prepare_cached(
			"SELECT sequence, payload, captured_at, sha256 FROM messages
			WHERE sequence BETWEEN ?1 AND ?2 ORDER BY sequence LIMIT ?3",
		)?;
		let mut rows = statement.query(params![
			i64::try_from(from)?,
			i64::try_from(through)?,
			i64::try_from(limit)?
		])?;
		let mut page = Vec::new();
		let mut total = 0;
		while total < bytes
			&& let Some(row) = rows.next()?
		{
			let payload: Vec<u8> = row.get(1)?;
			total += payload.len();
			page.push(Message {
				sequence: row.get::<_, i64>(0)?.unsigned_abs(),
				payload,
				captured_at: row.get(2)?,
				checksum: row.get(3)?,
			});
		}
		Ok(page)
	}
	/// The oldest retained sequence and its capture time.
	///
	/// # Errors
	/// Returns an error if the queue cannot be read.
	pub fn oldest(&self) -> Result<Option<(u64, i64)>> {
		match self {
			Self::Sqlite(db) => edge(db, "ASC"),
			Self::Legacy(root) => storage::records(root)?
				.first()
				.map(|(sequence, path)| Ok((*sequence, modified(path)?)))
				.transpose(),
		}
	}
	/// What the spool holds, from counters, an index and file sizes.
	///
	/// # Errors
	/// Returns an error for a legacy queue, or if the queue cannot be read.
	pub fn usage(&self) -> Result<Usage> {
		let Self::Sqlite(db) = self else {
			anyhow::bail!("usage requires a SQLite queue");
		};
		let path = db.path().context("queue database path")?;
		let mut file_bytes = fs::metadata(path)?.len();
		match fs::metadata(format!("{path}-wal")) {
			Ok(wal) => file_bytes += wal.len(),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
			Err(error) => return Err(error.into()),
		}
		Ok(Usage {
			bytes: counters(db)?.1,
			file_bytes,
			oldest: edge(db, "ASC")?,
		})
	}
	/// Which of the sequences in `from..=through` have a quarantine copy.
	///
	/// # Errors
	/// Returns an error if the queue cannot be read.
	pub fn quarantined(&self, from: u64, through: u64) -> Result<HashSet<u64>> {
		match self {
			Self::Sqlite(db) => Ok(db
				.prepare_cached("SELECT sequence FROM quarantine WHERE sequence BETWEEN ?1 AND ?2")?
				.query_map([i64::try_from(from)?, i64::try_from(through)?], |r| {
					Ok(r.get::<_, i64>(0)?.unsigned_abs())
				})?
				.collect::<rusqlite::Result<_>>()?),
			Self::Legacy(_) => anyhow::bail!("quarantine lookup requires a SQLite queue"),
		}
	}
}

/// One retained message.
pub struct Message {
	pub sequence: u64,
	pub payload: Vec<u8>,
	/// Unix seconds.
	pub captured_at: i64,
	/// SHA-256 of the payload.
	pub checksum: [u8; 32],
}

impl Message {
	/// Check the payload of a message read by [`Reader::page`].
	///
	/// # Errors
	/// Returns an error if the payload does not have its recorded checksum.
	pub fn verify(&self) -> Result<()> {
		ensure!(
			Sha256::digest(&self.payload).as_slice() == self.checksum,
			"queue payload checksum mismatch at {}",
			self.sequence
		);
		Ok(())
	}
}

pub struct Usage {
	/// Payload bytes, which the capture quota limits.
	pub bytes: u64,
	/// Size of the database and its WAL on disk.
	pub file_bytes: u64,
	/// The oldest retained sequence and its capture time.
	pub oldest: Option<(u64, i64)>,
}

/// The sequence capture assigns next.
pub(crate) fn next_sequence(db: &Connection) -> Result<u64> {
	Ok(db.query_row(
		"SELECT next_sequence FROM queue_meta WHERE id = 1",
		[],
		|r| Ok(r.get::<_, i64>(0)?.unsigned_abs()),
	)?)
}

/// Retained messages and their payload bytes, from trigger-kept counters.
pub(crate) fn counters(db: &Connection) -> Result<(u64, u64)> {
	Ok(db.query_row(
		"SELECT record_count, logical_bytes FROM queue_meta WHERE id = 1",
		[],
		|r| {
			Ok((
				r.get::<_, i64>(0)?.unsigned_abs(),
				r.get::<_, i64>(1)?.unsigned_abs(),
			))
		},
	)?)
}

/// The oldest (`ASC`) or newest (`DESC`) retained sequence and its capture time.
pub(crate) fn edge(db: &Connection, order: &str) -> Result<Option<(u64, i64)>> {
	Ok(db
		.query_row(
			&format!(
				"SELECT sequence, captured_at FROM messages ORDER BY sequence {order} LIMIT 1"
			),
			[],
			|r| Ok((r.get::<_, i64>(0)?.unsigned_abs(), r.get(1)?)),
		)
		.optional()?)
}

fn modified(path: &Path) -> Result<i64> {
	Ok(chrono::DateTime::<chrono::Utc>::from(fs::metadata(path)?.modified()?).timestamp())
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn committed_rows_are_visible_and_files_do_not_grow_per_message() -> Result<()> {
		let d = tempfile::tempdir()?;
		initialize(d.path())?;
		let mut capture = Queue::open(d.path(), 1_000_000, 0)?;
		let reader = Reader::open(d.path())?;
		for n in 1..=250 {
			assert_eq!(capture.push(&json!({"n":n,"id":u64::MAX}))?, n);
		}
		assert_eq!(reader.latest()?, 250);
		assert_eq!(
			serde_json::from_slice::<Value>(&reader.raw(250)?)?["id"],
			json!(u64::MAX)
		);
		assert!(d.path().join("queue").is_file());
		assert!(fs::read_dir(d.path())?.count() <= 5);
		if let Reader::Sqlite(db) = &reader {
			assert_eq!(
				db.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))?,
				2
			);
			assert_eq!(
				db.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))?,
				"wal"
			);
			#[cfg(target_os = "macos")]
			assert_eq!(
				db.pragma_query_value(None, "fullfsync", |r| r.get::<_, i64>(0))?,
				1
			);
		}
		Ok(())
	}

	#[test]
	fn retained_pages_skip_deleted_sequences_and_stay_in_range() -> Result<()> {
		let dir = tempfile::tempdir()?;
		initialize(dir.path())?;
		let mut queue = Queue::open(dir.path(), 1_000_000, 0)?;
		for n in 1..=6 {
			queue.push(&json!({ "n": n }))?;
		}
		queue
			.db
			.execute("DELETE FROM messages WHERE sequence IN (1, 3)", [])?;
		let reader = Reader::open(dir.path())?;
		let page = |after, limit| -> Result<Vec<u64>> {
			Ok(reader
				.retained_after(after, 5, limit)?
				.into_iter()
				.map(|(sequence, _)| sequence)
				.collect())
		};
		assert_eq!(page(0, 2)?, [2, 4]);
		assert_eq!(page(4, 2)?, [5]);
		assert_eq!(page(5, 2)?, Vec::<u64>::new());
		Ok(())
	}

	#[test]
	fn rejected_batch_leaves_sequence_and_quota_unchanged() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		initialize(root)?;
		let records = [
			Record::encode(&json!({"n": 1}), UNIX_EPOCH)?,
			Record::encode(&json!({"n": 2}), UNIX_EPOCH)?,
		];
		let mut queue = Queue::open(root, records[0].payload_len() as u64, 0)?;
		let reader = Reader::open(root)?;
		assert!(queue.push_batch(&records).is_err());
		assert_eq!(reader.latest()?, 0);
		assert_eq!(queue.push_batch(&records[..1])?, 1);
		assert_eq!(reader.raw(1)?, b"{\"n\":1}\n");
		Ok(())
	}

	#[test]
	fn incomplete_conversion_fences_clients_and_real_converter_preserves_bytes() -> Result<()> {
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("queue"))?;
		storage::atomic(&d.path().join("ack.json"), &2u64)?;
		let raw = b"{\"id\":18446744073709551615, \"untouched\": true}\n";
		for n in 1..=4 {
			fs::write(d.path().join("queue").join(format!("{n:020}.json")), raw)?;
		}
		assert!(Queue::open(d.path(), 10000, 0).is_err());
		let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/galaxy-queue-migrate.py");
		let output = std::process::Command::new("python3")
			.arg(&tool)
			.args([
				"--root",
				d.path().to_str().unwrap(),
				"--apply",
				"--reserve-bytes",
				"0",
				"--keep-originals",
			])
			.output()?;
		ensure!(
			output.status.success(),
			"converter failed: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		assert!(Reader::open(d.path()).is_err());
		assert!(Queue::open(d.path(), 10000, 0).is_err());
		let output = std::process::Command::new("python3")
			.arg(tool)
			.args([
				"--root",
				d.path().to_str().unwrap(),
				"--apply",
				"--reserve-bytes",
				"0",
			])
			.output()?;
		ensure!(
			output.status.success(),
			"converter failed: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		let reader = Reader::open(d.path())?;
		assert_eq!(reader.raw(4)?, raw);
		assert_eq!(storage::ack(d.path())?, 2);
		assert!(matches!(
			reader.summary(2)?,
			QueueSummary::Sqlite { pending: 2, .. }
		));
		assert_eq!(
			Queue::open(d.path(), 10000, 0)?.push(&json!({"next":true}))?,
			5
		);
		Ok(())
	}
}
