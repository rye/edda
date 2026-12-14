//! Durable indexed capture spool. SQLite WAL/FULL commits replace per-message
//! files; source payloads and sequence numbers survive migration unchanged.
use crate::{
	locks::{self, Index},
	retry::{Gate, QuotaReached, Refused, Step},
	storage::{self, is_dir, is_file},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{
	Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, ffi, params,
};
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

/// How long a commit waits for SQLite's write lock before capture counts a
/// failed attempt, looks at its own state and tries again.
pub(crate) const CAPTURE_LOCK_WAIT: Duration = Duration::from_secs(2);
/// How long other users of these databases wait for a lock.
pub(crate) const LOCK_WAIT: Duration = Duration::from_secs(30);

/// # Errors
/// Returns an error if the system refuses to look.
pub fn exists(root: &Path) -> Result<bool> {
	Ok(is_file(&root.join("queue.sqlite"))?
		|| is_dir(&root.join("queue"))?
		|| is_file(&root.join("queue-migration.json"))?)
}
fn ready(root: &Path) -> Result<()> {
	let marker = root.join("queue-migration.json");
	if marker.try_exists()? {
		let state: Value = storage::load(&marker)?;
		ensure!(
			state["phase"] == "complete",
			"queue conversion is incomplete; resume scripts/galaxy-queue-migrate.py"
		);
		ensure!(
			is_file(&root.join("queue.sqlite"))?,
			"completed queue database unavailable; refusing empty replacement"
		);
	}
	Ok(())
}
/// Open a spool-side database with the spool's durability and symlink rules.
pub(crate) fn database(
	path: &Path,
	create: bool,
	label: &str,
	lock_wait: Duration,
) -> Result<Connection> {
	if path.try_exists()? {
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
	let db = match Connection::open_with_flags(&path, flags) {
		Ok(db) => db,
		Err(error) => {
			let error = anyhow::Error::from(error);
			let refused = if extended_code(&error) == Some(ffi::SQLITE_IOERR_ACCESS) {
				path.to_str().is_some_and(lookup_refused)
			} else {
				open_refused(&path, flags)
			};
			return Err(if refused {
				error.context(Refused)
			} else {
				error
			});
		}
	};
	db.busy_timeout(lock_wait)?;
	let configured = db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA wal_autocheckpoint=1000;");
	configured.map_err(|error| name_refusal(&db, error.into()))?;
	Ok(db)
}
fn is_refused(errno: i32) -> bool {
	std::io::Error::from_raw_os_error(errno).kind() == std::io::ErrorKind::PermissionDenied
}
/// Whether the system refuses to open a database. `rusqlite` drops the cause
/// together with the failed connection, so this opens it once more. Only SQLite
/// may do that: closing another descriptor would drop this process's locks.
fn open_refused(path: &Path, flags: OpenFlags) -> bool {
	let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
		return false;
	};
	let mut db = std::ptr::null_mut();
	// SAFETY: the path is a C string, and the handle is closed even after an
	// error, as SQLite requires.
	unsafe {
		let code = ffi::sqlite3_open_v2(path.as_ptr(), &raw mut db, flags.bits(), std::ptr::null());
		let errno = ffi::sqlite3_system_errno(db);
		ffi::sqlite3_close(db);
		code & 0xff == ffi::SQLITE_CANTOPEN && is_refused(errno)
	}
}
/// Whether the system refuses to look for a database or its WAL. Apple's SQLite
/// reports such a failure, but not its cause.
fn lookup_refused(path: &str) -> bool {
	[path.into(), format!("{path}-wal")].iter().any(|path| {
		fs::symlink_metadata(path)
			.is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
	})
}
fn extended_code(error: &anyhow::Error) -> Option<i32> {
	let error = error.downcast_ref::<rusqlite::Error>()?.sqlite_error()?;
	Some(error.extended_code)
}
/// Say so if the system refused permission for the operation that just failed
/// on `db`.
pub(crate) fn name_refusal(db: &Connection, error: anyhow::Error) -> anyhow::Error {
	let code = error
		.downcast_ref::<rusqlite::Error>()
		.and_then(rusqlite::Error::sqlite_error_code);
	// SQLite records the cause for these two results only.
	if !matches!(
		code,
		Some(ErrorCode::CannotOpen | ErrorCode::SystemIoFailure)
	) {
		return error;
	}
	let refused = if extended_code(&error) == Some(ffi::SQLITE_IOERR_ACCESS) {
		db.path().is_some_and(lookup_refused)
	} else {
		// SAFETY: the connection is open.
		is_refused(unsafe { ffi::sqlite3_system_errno(db.handle()) })
	};
	if refused {
		error.context(Refused)
	} else {
		error
	}
}
/// Replace a result that blames another process for a lock if the system does
/// not let this process use locks.
pub(crate) fn name_lock_refusal(root: &Path, error: anyhow::Error) -> anyhow::Error {
	let code = error
		.downcast_ref::<rusqlite::Error>()
		.and_then(rusqlite::Error::sqlite_error_code);
	if !matches!(
		code,
		Some(
			ErrorCode::DatabaseBusy
				| ErrorCode::DatabaseLocked
				| ErrorCode::FileLockingProtocolFailed
		)
	) {
		return error;
	}
	match locks::open(&locks::path(root)).map(|index| index.refusal()) {
		Ok(Some(refusal)) => anyhow::Error::from(refusal).context("lock the queue"),
		_ => error,
	}
}
pub(crate) fn connection(path: &Path, create: bool) -> Result<Connection> {
	connection_waiting(path, create, LOCK_WAIT)
}
fn connection_waiting(path: &Path, create: bool, lock_wait: Duration) -> Result<Connection> {
	let db = database(path, create, "queue database", lock_wait)?;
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
/// Commit a page unconditionally, which syncs the WAL. Everything this
/// connection can see is durable afterwards, including a commit whose own
/// sync reported an error.
pub(crate) fn confirm(db: &Connection) -> Result<()> {
	let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
	// SQLite skips page writes for updates that change nothing, but not here.
	Ok(db.pragma_update(None, "user_version", version)?)
}
/// # Errors
/// Returns an error if the spool database or its format marker cannot be initialized.
pub fn initialize(root: &Path) -> Result<()> {
	ready(root)?;
	ensure!(
		!is_dir(&root.join("queue"))?,
		"legacy queue requires scripts/galaxy-queue-migrate.py before capture"
	);
	if root.join("queue.sqlite").try_exists()? {
		if !root.join("queue").try_exists()? {
			storage::atomic_raw(&root.join("queue"), FENCE)?;
		}
		return Ok(());
	}
	ensure!(
		!root.join("queue").try_exists()?,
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

/// Payload bytes the spool holds, and how many it may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
	pub bytes: u64,
	pub quota: u64,
}

/// A commit whose result is unknown.
struct Doubt {
	first: i64,
	checksums: Vec<[u8; 32]>,
}

pub struct Queue {
	root: PathBuf,
	/// `None` until a failed connection could be replaced.
	db: Option<(Connection, Arc<Index>)>,
	/// The connection failed and must be replaced before the next write.
	failed: bool,
	doubt: Option<Doubt>,
	usage: Usage,
	reserve: u64,
	lock_wait: Duration,
	gate: Gate,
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
		let db = Self::connect(root, CAPTURE_LOCK_WAIT)?;
		let bytes = counters(&db.0)?.1;
		Ok(Self {
			root: root.into(),
			db: Some(db),
			failed: false,
			doubt: None,
			usage: Usage { bytes, quota: max },
			reserve,
			lock_wait: CAPTURE_LOCK_WAIT,
			gate: Gate::default(),
			_lock: lock.clone(),
		})
	}

	fn connect(root: &Path, lock_wait: Duration) -> Result<(Connection, Arc<Index>)> {
		ready(root)?;
		ensure!(
			!is_dir(&root.join("queue"))?,
			"legacy queue requires scripts/galaxy-queue-migrate.py before capture"
		);
		let db = connection_waiting(&root.join("queue.sqlite"), false, lock_wait)?;
		// The first read creates the WAL-index.
		counters(&db)?;
		let index = locks::open(&locks::path(root))?;
		Ok((db, index))
	}

	fn db(&self) -> Result<&Connection> {
		let (db, _) = self.db.as_ref().context("queue database is not open")?;
		Ok(db)
	}

	/// Usage as of the last write attempt.
	#[must_use]
	pub fn usage(&self) -> Usage {
		self.usage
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
			.db()?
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
		Ok(self.db()?.busy_handler(Some(handler))?)
	}

	#[cfg(test)]
	pub(crate) fn with_faults(mut self, gate: Gate, lock_wait: Duration) -> Result<Self> {
		self.db()?.busy_timeout(lock_wait)?;
		(self.gate, self.lock_wait) = (gate, lock_wait);
		Ok(self)
	}

	#[cfg(test)]
	/// # Errors
	/// Returns an error if the record cannot be encoded or committed.
	pub fn push(&mut self, value: &Value) -> Result<u64> {
		self.push_batch(&[Record::encode(value, SystemTime::now())?])
	}

	/// Commit a nonempty ordered batch, returning its first sequence.
	///
	/// After an error the same batch may be pushed again. If the failed commit
	/// turns out to have succeeded, it is not repeated.
	///
	/// # Errors
	/// Returns an error if the batch is empty, violates a space limit, or
	/// cannot be committed, or if the result of an earlier commit cannot be
	/// determined.
	pub fn push_batch(&mut self, records: &[Record]) -> Result<u64> {
		ensure!(!records.is_empty(), "empty capture batch");
		self.write(records)
			.map_err(|error| name_lock_refusal(&self.root, error))
	}

	fn write(&mut self, records: &[Record]) -> Result<u64> {
		if let Some(first) = self.recover(records)? {
			return Ok(first);
		}
		let (_, index) = self.db.as_ref().context("queue database is not open")?;
		let index = Arc::clone(index);
		let _writing = index.writing();
		let result = self.insert(records);
		self.failed = self.doubt.is_some()
			|| result
				.as_ref()
				.is_err_and(|error| error.downcast_ref::<rusqlite::Error>().is_some());
		let result = match &self.db {
			Some((db, _)) => result.map_err(|error| name_refusal(db, error)),
			None => result,
		};
		// SQLite reports no refused unlock, and a later commit would find the
		// queue busy. Every error above counts, even a busy queue: a lock left
		// by this process looks like one held by another, and after refused
		// calls a connection can stay busy although nobody holds a lock.
		if self.failed || index.leaked(locks::ALL).unwrap_or(true) {
			self.failed = true;
			// Closing releases the lock at once, unless another connection of
			// this process is open. That connection then keeps it.
			self.db = None;
		}
		result
	}

	/// Replace a failed connection and settle a commit of unknown result. The
	/// capture lock makes this queue the only allocator of sequences, so the
	/// next sequence shows whether that commit took effect. Returns the first
	/// sequence of `records` if they are already durable.
	fn recover(&mut self, records: &[Record]) -> Result<Option<u64>> {
		if !self.failed {
			return Ok(None);
		}
		// Connections within a process share SQLite's view of the WAL, so the
		// old one must be gone before a new one looks at the files.
		self.db = None;
		self.gate.pass(Step::Reopen)?;
		let (db, index) = Self::connect(&self.root, self.lock_wait)?;
		let durable = self
			.settle(&db, records)
			.map_err(|error| name_refusal(&db, error))?;
		(self.db, self.failed) = (Some((db, index)), false);
		Ok(durable)
	}

	fn settle(&mut self, db: &Connection, records: &[Record]) -> Result<Option<u64>> {
		// Nothing may fail once the doubt is settled, or the batch is written again.
		self.usage.bytes = counters(db)?.1;
		let mut durable = None;
		// A commit that did not take effect stays in doubt: its frames can still
		// be in the WAL, and count again if the WAL is recovered before a later
		// commit overwrites them.
		if let Some(Doubt { first, checksums }) = &self.doubt {
			let next: i64 =
				db.query_row("SELECT next_sequence FROM queue_meta WHERE id=1", [], |r| {
					r.get(0)
				})?;
			if next != *first {
				let end = first + i64::try_from(checksums.len())?;
				let mut stored =
					db.prepare("SELECT sequence,sha256 FROM messages WHERE sequence>=?1")?;
				let mut rows = stored.query([first])?;
				let mut matches = next == end;
				// Retention may already have deleted some of them.
				while let Some(row) = rows.next()? {
					let index = usize::try_from(row.get::<_, i64>(0)? - first)?;
					let stored = row.get_ref(1)?.as_blob().unwrap_or_default();
					matches &= checksums.get(index).is_some_and(|sum| sum == stored);
				}
				ensure!(
					matches,
					"queue changed while the result of a commit was unknown; capture stopped"
				);
				confirm(db)?;
				if checksums.iter().eq(records.iter().map(Record::checksum)) {
					durable = Some(u64::try_from(*first)?);
				}
				self.doubt = None;
			}
		}
		Ok(durable)
	}

	fn insert(&mut self, records: &[Record]) -> Result<u64> {
		let batch_bytes: u64 = records
			.iter()
			.map(|record| record.payload_len() as u64)
			.sum();
		self.gate.pass(Step::FreeSpace)?;
		ensure!(
			fs2::available_space(&self.root)? >= self.reserve.saturating_add(batch_bytes),
			"LOSS RISK: free disk reserve reached; capture stopped"
		);
		self.gate.pass(Step::Begin)?;
		let (db, _) = self.db.as_mut().context("queue database is not open")?;
		let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
		let (seq, bytes): (i64, i64) = tx.query_row(
			"SELECT next_sequence, logical_bytes FROM queue_meta WHERE id=1",
			[],
			|r| Ok((r.get(0)?, r.get(1)?)),
		)?;
		let used = u64::try_from(bytes)?;
		self.usage.bytes = used;
		let quota = self.usage.quota;
		let total = used.saturating_add(batch_bytes);
		if total > quota {
			ensure!(
				batch_bytes <= quota,
				"LOSS RISK: queue quota reached: one batch needs {batch_bytes} of {quota} bytes; capture stopped"
			);
			return Err(QuotaReached { used, quota }.into());
		}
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
		self.gate.pass(Step::Commit)?;
		self.doubt = Some(Doubt {
			first: seq,
			checksums: records.iter().map(|record| *record.checksum()).collect(),
		});
		tx.commit()?;
		self.gate.pass(Step::Committed)?;
		self.doubt = None;
		self.usage.bytes = total;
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
		if root.join("queue.sqlite").try_exists()? {
			ensure!(
				!is_dir(&root.join("queue"))?,
				"ambiguous legacy and SQLite queues; capture remains stopped"
			);
			Ok(Self::Sqlite(connection(&root.join("queue.sqlite"), false)?))
		} else {
			ensure!(is_dir(&root.join("queue"))?, "queue unavailable; run init");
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
			Self::Legacy(root) => Ok(is_file(
				&root.join("queue").join(format!("{seq:020}.json")),
			)?),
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
	pub fn usage(&self) -> Result<SpoolUsage> {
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
		Ok(SpoolUsage {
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

pub struct SpoolUsage {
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
	use crate::{
		locks::tests::{Other, refuse_unlocks},
		retry,
	};
	use serde_json::json;
	use std::{
		ffi::c_int,
		sync::{
			OnceLock,
			atomic::{AtomicBool, Ordering::Relaxed},
		},
	};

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
			.db()?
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

	fn batch(numbers: std::ops::RangeInclusive<u64>) -> Result<Vec<Record>> {
		numbers
			.map(|n| Record::encode(&json!({"n": n}), UNIX_EPOCH))
			.collect()
	}

	/// A queue whose commit took effect but reported an error.
	fn doubtful(root: &Path, records: &[Record]) -> Result<Queue> {
		initialize(root)?;
		let failed = std::sync::atomic::AtomicBool::new(false);
		let gate = Gate::new(move |step| {
			let first =
				step == Step::Committed && !failed.swap(true, std::sync::atomic::Ordering::Relaxed);
			if first {
				return Err(std::io::ErrorKind::TimedOut.into());
			}
			Ok(())
		});
		let mut queue =
			Queue::open(root, 1_000_000, 0)?.with_faults(gate, Duration::from_millis(50))?;
		let error = queue.push_batch(records).unwrap_err();
		assert!(crate::retry::is_transient(&error), "{error:#}");
		Ok(queue)
	}

	#[test]
	fn a_commit_of_unknown_result_is_settled_before_the_next_write() -> Result<()> {
		// Offered again: found, not inserted twice.
		let dir = tempfile::tempdir()?;
		let records = batch(1..=3)?;
		let mut queue = doubtful(dir.path(), &records)?;
		assert_eq!(queue.push_batch(&records)?, 1);
		assert_eq!(queue.push_batch(&batch(4..=5)?)?, 4);
		assert_eq!(Reader::open(dir.path())?.latest()?, 5);

		// A different batch follows the settled one.
		let dir = tempfile::tempdir()?;
		let mut queue = doubtful(dir.path(), &records)?;
		assert_eq!(queue.push_batch(&batch(4..=5)?)?, 4);
		assert_eq!(Reader::open(dir.path())?.latest()?, 5);

		// Retention may delete settled messages at any time.
		for delete in ["sequence = 1", "sequence <= 3"] {
			let dir = tempfile::tempdir()?;
			let mut queue = doubtful(dir.path(), &records)?;
			let Reader::Sqlite(db) = Reader::open(dir.path())? else {
				unreachable!()
			};
			db.execute(&format!("DELETE FROM messages WHERE {delete}"), [])?;
			assert_eq!(queue.push_batch(&records)?, 1);
			assert_eq!(queue.push_batch(&batch(4..=4)?)?, 4);
		}

		// Anything else in those sequences is not this queue's work.
		for change in [
			"UPDATE messages SET sha256 = zeroblob(32) WHERE sequence = 2",
			"UPDATE queue_meta SET next_sequence = 9",
		] {
			let dir = tempfile::tempdir()?;
			let mut queue = doubtful(dir.path(), &records)?;
			let Reader::Sqlite(db) = Reader::open(dir.path())? else {
				unreachable!()
			};
			db.execute(change, [])?;
			let error = queue.push_batch(&records).unwrap_err();
			assert!(format!("{error:#}").contains("queue changed"), "{error:#}");
			assert!(!crate::retry::is_transient(&error));
		}
		Ok(())
	}

	type Sync = unsafe extern "C" fn(*mut ffi::sqlite3_file, c_int) -> c_int;
	static SYNC: OnceLock<Sync> = OnceLock::new();
	static SYNC_REFUSED: AtomicBool = AtomicBool::new(false);

	unsafe extern "C" fn sync(file: *mut ffi::sqlite3_file, flags: c_int) -> c_int {
		if SYNC_REFUSED.swap(false, Relaxed) {
			return ffi::SQLITE_IOERR_FSYNC;
		}
		// SAFETY: these are the arguments SQLite passed for this file.
		unsafe { SYNC.get().unwrap()(file, flags) }
	}

	/// Refuse the next sync of the WAL of `db`.
	fn refuse_wal_sync(db: &Connection) {
		let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
		// SAFETY: the connection is open, and SQLite stores its WAL's file
		// pointer. The replaced method table is leaked, so it outlives the file.
		unsafe {
			let code = ffi::sqlite3_file_control(
				db.handle(),
				c"main".as_ptr(),
				ffi::SQLITE_FCNTL_JOURNAL_POINTER,
				(&raw mut file).cast(),
			);
			assert_eq!(code, ffi::SQLITE_OK);
			let mut methods = std::ptr::read((*file).pMethods);
			SYNC.get_or_init(|| methods.xSync.unwrap());
			methods.xSync = Some(sync);
			(*file).pMethods = Box::leak(Box::new(methods));
		}
		SYNC_REFUSED.store(true, Relaxed);
	}

	#[test]
	fn a_failed_commit_that_returns_with_the_wal_is_not_repeated() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		initialize(root)?;
		let mut queue = Queue::open(root, 1_000_000, 0)?
			.with_faults(Gate::default(), Duration::from_millis(50))?;
		queue.push_batch(&batch(1..=2)?)?;
		// A worker that has the queue open keeps the WAL from being recovered.
		let mut worker = Other::start(root);
		worker.begin();
		worker.rollback();
		let records = batch(3..=5)?;
		// The frames of this commit reach the WAL, but not its index.
		refuse_wal_sync(queue.db()?);
		queue.push_batch(&records).unwrap_err();
		assert!(!SYNC_REFUSED.load(Relaxed));
		// The queue does not show the commit yet, and cannot repeat it now.
		worker.begin();
		let error = format!("{:#}", queue.push_batch(&records).unwrap_err());
		assert!(error.contains("database is locked"), "{error}");
		// Without the worker, the next connection recovers the WAL.
		drop(worker);
		assert_eq!(queue.push_batch(&records)?, 3);
		assert_eq!(queue.push_batch(&batch(6..=6)?)?, 6);
		assert_eq!(Reader::open(root)?.latest()?, 6);
		Ok(())
	}

	#[test]
	fn a_lock_sqlite_failed_to_release_ends_with_the_write() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		initialize(root)?;
		let mut queue = Queue::open(root, 100, 0)?;
		let mut other = Other::start(root);
		let mut worker_can_write = || {
			other.begin();
			other.rollback();
		};
		// A commit.
		refuse_unlocks(queue.db()?, 1);
		assert_eq!(queue.push(&json!(1))?, 1);
		worker_can_write();
		assert_eq!(queue.push(&json!(2))?, 2);
		// A rollback at the quota.
		refuse_unlocks(queue.db()?, 1);
		queue.usage.quota = 4;
		let error = queue.push(&json!(3)).unwrap_err();
		assert!(error.is::<QuotaReached>());
		worker_can_write();
		queue.usage.quota = 6;
		assert_eq!(queue.push(&json!(3))?, 3);
		Ok(())
	}

	#[test]
	fn capture_recovers_once_no_other_connection_keeps_a_lock_alive() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		initialize(root)?;
		let mut queue =
			Queue::open(root, 100, 0)?.with_faults(Gate::default(), Duration::from_millis(50))?;
		queue.push(&json!(1))?;
		let reader = Reader::open(root)?;
		reader.latest()?;
		refuse_unlocks(queue.db()?, 1);
		assert_eq!(queue.push(&json!(2))?, 2);
		let error = queue.push(&json!(3)).unwrap_err();
		assert!(format!("{error:#}").contains("database is locked"));
		assert!(retry::is_transient(&error));
		drop(reader);
		assert_eq!(queue.push(&json!(3))?, 3);
		Ok(())
	}

	/// The batch is written again if its result is settled but not returned.
	#[test]
	fn a_failure_after_confirming_a_commit_leaves_it_in_doubt() -> Result<()> {
		let dir = tempfile::tempdir()?;
		initialize(dir.path())?;
		let records = batch(1..=3)?;
		let mut queue = Queue::open(dir.path(), 1_000_000, 0)?;
		queue.push_batch(&records)?;
		queue.doubt = Some(Doubt {
			first: 1,
			checksums: records.iter().map(|record| *record.checksum()).collect(),
		});
		let db = Connection::open(dir.path().join("queue.sqlite"))?;
		let bytes = counters(&db)?.1;
		// Only the read of the counters fails.
		db.execute("UPDATE queue_meta SET logical_bytes = 'unreadable'", [])?;
		assert!(queue.settle(&db, &records).is_err());
		assert!(queue.doubt.is_some());
		db.execute("UPDATE queue_meta SET logical_bytes = ?1", [bytes])?;
		assert_eq!(queue.settle(&db, &records)?, Some(1));
		assert!(queue.doubt.is_none());
		Ok(())
	}

	#[test]
	fn confirming_a_commit_always_writes_and_syncs_the_wal() -> Result<()> {
		let dir = tempfile::tempdir()?;
		initialize(dir.path())?;
		let mut queue = Queue::open(dir.path(), 1_000_000, 0)?;
		queue.push_batch(&batch(1..=1)?)?;
		let wal = || Ok::<_, anyhow::Error>(dir.path().join("queue.sqlite-wal").metadata()?.len());
		for _ in 0..3 {
			let before = wal()?;
			confirm(queue.db()?)?;
			assert!(wal()? > before);
		}
		assert_eq!(Reader::open(dir.path())?.latest()?, 1);
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn a_refused_lookup_never_reads_as_a_missing_file() -> Result<()> {
		use std::os::unix::fs::PermissionsExt;
		let dir = tempfile::tempdir()?;
		let root = dir.path().join("spool");
		fs::create_dir(&root)?;
		initialize(&root)?;
		storage::atomic(&root.join("ack.json"), &7u64)?;
		fs::set_permissions(&root, fs::Permissions::from_mode(0o000))?;
		// A privileged user is not refused.
		let refused = fs::metadata(root.join("ack.json")).is_err();
		let ack = storage::ack(&root);
		let found = exists(&root);
		let reader = Reader::open(&root);
		let lock = CaptureLock::acquire(&root);
		fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
		if refused {
			for error in [
				ack.unwrap_err(),
				found.unwrap_err(),
				reader.err().context("opened")?,
				lock.err().context("locked")?,
			] {
				assert!(crate::retry::is_transient(&error), "{error:#}");
			}
		}
		assert_eq!(storage::ack(&root)?, 7);
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn a_failed_search_for_a_file_says_whether_it_was_refused() -> Result<()> {
		use std::os::unix::fs::PermissionsExt;
		let dir = tempfile::tempdir()?;
		let root = dir.path().join("spool");
		fs::create_dir(&root)?;
		initialize(&root)?;
		let db = connection(&root.join("queue.sqlite"), false)?;
		let failed = || {
			let error = ffi::Error::new(ffi::SQLITE_IOERR_ACCESS);
			name_refusal(&db, rusqlite::Error::SqliteFailure(error, None).into())
		};
		// For example a timeout of the volume.
		assert!(!failed().is::<Refused>());
		fs::set_permissions(&root, fs::Permissions::from_mode(0o000))?;
		// A privileged user is not refused.
		let refused = fs::metadata(root.join("queue.sqlite")).is_err();
		let error = failed();
		fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
		assert_eq!(error.is::<Refused>(), refused);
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
