//! Durable indexed capture spool. SQLite WAL/FULL commits replace per-message
//! files; source payloads and sequence numbers survive migration unchanged.
use crate::storage;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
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
fn connection(path: &Path, create: bool) -> Result<Connection> {
	if path.exists() {
		ensure!(
			!fs::symlink_metadata(path)?.file_type().is_symlink(),
			"queue database must not be a symlink"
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
	let path = fs::canonicalize(path.parent().context("queue parent missing")?)?
		.join(path.file_name().context("queue filename missing")?);
	let db = Connection::open_with_flags(path, flags)?;
	db.busy_timeout(Duration::from_secs(30))?;
	db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA wal_autocheckpoint=1000;")?;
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
	/// Returns an error if the quarantine copy cannot be made durable.
	pub fn quarantine(&self, root: &Path, seq: u64, raw: &[u8], report: &Value) -> Result<()> {
		match self {
			Self::Sqlite(db) => {
				let changed=db.execute("INSERT INTO quarantine VALUES(?1,?2,?3,?4) ON CONFLICT(sequence) DO UPDATE SET error_json=excluded.error_json WHERE quarantine.sha256=excluded.sha256", params![i64::try_from(seq)?,raw,Sha256::digest(raw).to_vec(),serde_json::to_string(report)?])?;
				ensure!(changed == 1, "quarantine payload identity conflict");
			}
			Self::Legacy(_) => {
				fs::create_dir_all(root.join("quarantine"))?;
				let path = root.join("quarantine").join(format!("{seq:020}.json"));
				storage::atomic_raw(&path, raw)?;
				storage::atomic(&path.with_extension("error.json"), report)?;
			}
		}
		Ok(())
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
	/// # Errors
	/// Returns an error if eligible records cannot be identified or removed.
	pub fn cleanup(
		&mut self,
		root: &Path,
		ack: u64,
		older_than: u64,
		limit: usize,
		apply: bool,
	) -> Result<usize> {
		let now = SystemTime::now();
		match self {
			Self::Sqlite(db) => {
				let seconds = now.duration_since(UNIX_EPOCH)?.as_secs();
				let Some(before) = seconds.checked_sub(older_than) else {
					return Ok(0);
				};
				let mut stmt = db.prepare("SELECT sequence FROM messages WHERE sequence<=?1 AND captured_at<=?2 ORDER BY sequence LIMIT ?3")?;
				let ids = stmt
					.query_map(
						params![
							i64::try_from(ack)?,
							i64::try_from(before)?,
							i64::try_from(limit)?
						],
						|r| r.get::<_, i64>(0),
					)?
					.collect::<rusqlite::Result<Vec<_>>>()?;
				drop(stmt);
				if apply {
					for chunk in ids.chunks(1000) {
						let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
						for id in chunk {
							tx.execute("DELETE FROM messages WHERE sequence=?1", [id])?;
						}
						tx.commit()?;
					}
				}
				Ok(ids.len())
			}
			Self::Legacy(_) => {
				let mut eligible = Vec::new();
				for (seq, path) in storage::records(root)? {
					if seq > ack || eligible.len() == limit {
						break;
					}
					if storage::old_enough(&path, older_than, now)? {
						eligible.push(path);
					}
				}
				if apply {
					for path in &eligible {
						fs::remove_file(path)?;
					}
					storage::sync_dir(&root.join("queue"))?;
				}
				Ok(eligible.len())
			}
		}
	}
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
	fn legacy_cleanup_counts_only_eligible_acknowledged_files() -> Result<()> {
		let d = tempfile::tempdir()?;
		let queue = d.path().join("queue");
		fs::create_dir(&queue)?;
		for (seq, modified) in [
			(1, SystemTime::now()),
			(2, UNIX_EPOCH),
			(3, UNIX_EPOCH),
			(4, UNIX_EPOCH),
		] {
			let file = fs::File::create(queue.join(format!("{seq:020}.json")))?;
			file.set_modified(modified)?;
		}
		let mut reader = Reader::open(d.path())?;
		let alias = queue.join("2.json");
		fs::write(&alias, b"{}")?;
		assert!(reader.cleanup(d.path(), 3, 3600, 1, true).is_err());
		assert!(alias.is_file());
		assert!(reader.contains(2)?);
		fs::remove_file(alias)?;

		assert_eq!(reader.cleanup(d.path(), 3, 3600, 0, true)?, 0);
		assert_eq!(reader.cleanup(d.path(), 3, 3600, 1, false)?, 1);
		assert!(reader.contains(2)?);
		assert_eq!(reader.cleanup(d.path(), 3, 3600, 1, true)?, 1);
		assert!(reader.contains(1)?);
		assert!(!reader.contains(2)?);
		assert!(reader.contains(3)?);
		assert!(reader.contains(4)?);
		assert_eq!(reader.cleanup(d.path(), 3, 3600, 10, true)?, 1);
		assert!(reader.contains(1)?);
		assert!(!reader.contains(3)?);
		assert!(reader.contains(4)?);
		Ok(())
	}

	#[test]
	fn cleanup_preserves_future_unacked_and_quarantined_data_without_reusing_ids() -> Result<()> {
		let d = tempfile::tempdir()?;
		initialize(d.path())?;
		let mut q = Queue::open(d.path(), 1000, 0)?;
		for _ in 0..3 {
			q.push(&json!({"x":1}))?;
		}
		let mut reader = Reader::open(d.path())?;
		reader.quarantine(d.path(), 1, &reader.raw(1)?, &json!({"error":"fixture"}))?;
		if let Reader::Sqlite(db) = &reader {
			db.execute(
				"UPDATE messages SET captured_at=captured_at+100000 WHERE sequence=2",
				[],
			)?;
		}
		assert_eq!(reader.cleanup(d.path(), 2, 0, 100, true)?, 1);
		assert!(!reader.contains(1)?);
		assert!(reader.contains(2)?);
		assert!(reader.contains(3)?);
		assert!(matches!(
			reader.summary(2)?,
			QueueSummary::Sqlite {
				quarantine_records: 1,
				..
			}
		));
		assert_eq!(q.push(&json!({"x":2}))?, 4);
		if let Reader::Sqlite(db) = &reader {
			db.execute("UPDATE messages SET payload=X'00' WHERE sequence=3", [])?;
		}
		assert!(reader.raw(3).is_err());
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
