//! Writes to the capture spool by any process other than capture.
//!
//! Capture shares SQLite's single write lock with these writes. While it waits,
//! messages pile up in memory, and it stops when that lasts too long. Storage
//! syncs can stall, so a transaction here never syncs while it holds the lock:
//!
//! - the connection uses `synchronous=NORMAL`, so a commit appends to the WAL
//!   without syncing it. Capture's next commit syncs the same file, and a
//!   power loss before that can only undo this connection's own write;
//! - SQLite would still sync the WAL header in the first commit after a
//!   complete checkpoint, because that commit restarts the WAL. The WAL-index
//!   shows this state once the lock is held, and the transaction is then
//!   rolled back until capture itself has restarted the WAL. A caller that
//!   must also work while capture commits nothing sets a limit to that wait;
//! - checkpoints run separately, without the write lock.
//!
//! After each transaction and checkpoint the writer confirms that SQLite
//! released its locks. Otherwise capture would wait for this process.
use crate::{
	connections::Connections,
	locks::{self, Index, Leaked},
	spool,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
	fs,
	io::{ErrorKind, Read, Seek, SeekFrom},
	path::{Path, PathBuf},
	sync::{Arc, PoisonError},
	time::{Duration, Instant, SystemTime},
};

/// These writes give way to capture instead of queueing behind it.
const BUSY_TIMEOUT: Duration = Duration::from_millis(250);
const STUCK: Duration = Duration::from_secs(1);
/// The listener rewrites `listener.json` every second from the thread that
/// commits. After this long without an update it is taken to be stopped.
pub(crate) const CAPTURE_STOPPED: Duration = Duration::from_secs(600);

/// What `listener.json` says about the capture process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Capture {
	/// No status file: capture has never run on this spool.
	Absent,
	/// Time since the last update.
	Updated(Duration),
	/// The file exists but cannot be examined, so capture may be running.
	Unknown,
}

impl Capture {
	pub(crate) fn read(root: &Path) -> Self {
		match fs::metadata(root.join("listener.json")).and_then(|file| file.modified()) {
			Ok(at) => Self::Updated(SystemTime::now().duration_since(at).unwrap_or_default()),
			Err(error) if error.kind() == ErrorKind::NotFound => Self::Absent,
			Err(_) => Self::Unknown,
		}
	}

	/// Capture certainly is not running, so nobody waits for the write lock.
	fn stopped(self) -> bool {
		match self {
			Self::Absent => true,
			Self::Updated(age) => age >= CAPTURE_STOPPED,
			Self::Unknown => false,
		}
	}
}

/// The SQLite WAL-index fields that tell a full WAL from a checkpointed one.
/// The layout is part of SQLite's documented file format.
struct WalIndex(Arc<Index>);

impl WalIndex {
	const VERSION: u32 = 3_007_000;

	/// Frames in the WAL, and how many of them are already in the database.
	fn frames(&self) -> Result<(u32, u32)> {
		let mut header = [0; 100];
		let mut file = self.0.file.lock().unwrap_or_else(PoisonError::into_inner);
		file.seek(SeekFrom::Start(0))?;
		file.read_exact(&mut header)?;
		let word = |at: usize| {
			u32::from_ne_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
		};
		ensure!(word(0) == Self::VERSION, "unknown SQLite WAL-index format");
		Ok((word(16), word(96)))
	}
}

pub(crate) enum Attempt<T> {
	/// Committed, and how long the write lock was held.
	Done(T, Duration),
	/// Another writer holds the lock, or this commit would restart the WAL.
	NotNow,
}

pub(crate) struct Writer {
	pub(crate) db: Connection,
	root: PathBuf,
	index: WalIndex,
	/// Restart the WAL after capture left that undone for this long.
	restart_after: Option<Duration>,
	waiting: Option<Instant>,
	/// Since when every attempt found the write lock taken.
	busy: Option<Instant>,
}

impl Writer {
	pub(crate) fn open(root: &Path) -> Result<Self> {
		let db = spool::connection(&root.join("queue.sqlite"), false)?;
		db.busy_timeout(BUSY_TIMEOUT)?;
		db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA wal_autocheckpoint=0;")?;
		// The first read creates the WAL-index.
		spool::counters(&db)?;
		Ok(Self {
			db,
			root: root.to_owned(),
			index: WalIndex(locks::open(&locks::path(root))?),
			restart_after: None,
			waiting: None,
			busy: None,
		})
	}

	/// Begin a new wait for capture to restart the WAL, limited to `limit`.
	/// Capture that stopped at its quota commits nothing until space is freed,
	/// so whoever frees it cannot wait forever.
	pub(crate) fn restart_after(&mut self, limit: Option<Duration>) {
		self.restart_after = limit;
		self.waiting = None;
	}

	/// Whether the write lock has been taken for long. Usually capture holds it,
	/// but after a refused call SQLite can report that although nobody does,
	/// until all connections of this process are closed.
	pub(crate) fn stuck(&self) -> bool {
		self.busy.is_some_and(|since| since.elapsed() >= STUCK)
	}

	/// Run `work` in a transaction. After [`Leaked`], the transaction may have
	/// been committed, and all connections of this process must be closed.
	pub(crate) fn attempt<T>(
		&mut self,
		work: impl FnOnce(&Transaction<'_>, Instant) -> Result<T>,
	) -> Result<Attempt<T>> {
		let index = Arc::clone(&self.index.0);
		let _writing = index.writing();
		let result = self
			.transact(work)
			.map_err(|error| spool::name_refusal(&self.db, error));
		if index.leaked(locks::WRITE)? {
			return Err(Leaked.into());
		}
		result
	}

	fn transact<T>(
		&mut self,
		work: impl FnOnce(&Transaction<'_>, Instant) -> Result<T>,
	) -> Result<Attempt<T>> {
		let tx = match self
			.db
			.transaction_with_behavior(TransactionBehavior::Immediate)
		{
			Ok(tx) => tx,
			Err(error)
				if matches!(
					error.sqlite_error_code(),
					Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
				) =>
			{
				self.busy.get_or_insert_with(Instant::now);
				return Ok(Attempt::NotNow);
			}
			Err(error) => return Err(error.into()),
		};
		self.busy = None;
		let started = Instant::now();
		// No frame can be added by others now, so frames still missing from the
		// database prove that this transaction started before any restart point.
		let (frames, copied) = self.index.frames()?;
		if copied >= frames && !Capture::read(&self.root).stopped() {
			let waited = self.waiting.get_or_insert(started).elapsed();
			if self.restart_after.is_none_or(|limit| waited < limit) {
				tx.rollback()?;
				return Ok(Attempt::NotNow);
			}
		}
		self.waiting = None;
		let value = work(&tx, started)?;
		tx.commit()?;
		Ok(Attempt::Done(value, started.elapsed()))
	}

	/// Copy committed WAL pages into the database. Writers are not blocked.
	pub(crate) fn checkpoint(&self) -> Result<Duration> {
		let started = Instant::now();
		self.db
			.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))
			.map_err(|error| spool::name_refusal(&self.db, error.into()))?;
		let took = started.elapsed();
		if self.index.0.leaked(locks::CHECKPOINT)? {
			return Err(Leaked.into());
		}
		Ok(took)
	}

	/// WAL frames that are not in the database yet.
	pub(crate) fn pending_frames(&self) -> Result<u32> {
		let (frames, copied) = self.index.frames()?;
		Ok(frames.saturating_sub(copied))
	}
}

/// Keeps copies of messages that the worker could not use, with the error, so that people can
/// look at them.
///
/// The message itself stays in the queue, because its outcome is held. The copy is only an
/// extra: if it cannot be written without delaying the listener, it is left out.
pub struct Quarantine(Connections);

impl std::fmt::Debug for Quarantine {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Quarantine").finish_non_exhaustive()
	}
}

impl Quarantine {
	const PATIENCE: Duration = Duration::from_secs(2);

	/// For a program that uses the queue in no other way.
	#[must_use]
	pub fn new(root: &Path) -> Self {
		Self::sharing(&Connections::new(root))
	}

	/// For a worker, so that this connection closes together with the others of the process.
	#[must_use]
	pub fn sharing(connections: &Connections) -> Self {
		Self(connections.clone())
	}

	/// Stores a copy of a message and a report of its error. Returns whether it was stored.
	///
	/// `raw` is the payload from the queue. Storing the same payload again replaces its report, so a
	/// failed call may be repeated.
	///
	/// # Errors
	/// Returns an error if the write fails or a different payload is stored
	/// under the same sequence.
	pub fn store(&mut self, sequence: u64, raw: &[u8], report: &Value) -> Result<bool> {
		let root = self.0.root();
		if !crate::storage::is_file(&root.join("queue.sqlite"))? {
			let directory = root.join("quarantine");
			fs::create_dir_all(&directory)?;
			let path = directory.join(format!("{sequence:020}.json"));
			crate::storage::atomic_raw(&path, raw)?;
			crate::storage::atomic(&path.with_extension("error.json"), report)?;
			return Ok(true);
		}
		self.0
			.quarantine(|writer| Self::write(writer, sequence, raw, report))
	}

	fn write(writer: &mut Writer, sequence: u64, raw: &[u8], report: &Value) -> Result<bool> {
		let sequence = i64::try_from(sequence)?;
		let hash = Sha256::digest(raw).to_vec();
		let report = serde_json::to_string(report)?;
		let deadline = Instant::now() + Self::PATIENCE;
		loop {
			let attempt = writer.attempt(|tx, _| {
				let changed = tx.execute(
					"INSERT INTO quarantine VALUES(?1, ?2, ?3, ?4)
					ON CONFLICT(sequence) DO UPDATE SET error_json = excluded.error_json
					WHERE quarantine.sha256 = excluded.sha256",
					params![sequence, raw, hash, report],
				)?;
				ensure!(changed == 1, "quarantine payload identity conflict");
				Ok(())
			})?;
			if matches!(attempt, Attempt::Done(..)) {
				return Ok(true);
			}
			if Instant::now() >= deadline {
				return Ok(false);
			}
			std::thread::sleep(Duration::from_millis(20));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		locks::tests::Other,
		spool::{Limits, Queue},
	};
	use serde_json::json;

	#[test]
	fn a_commit_never_restarts_the_wal_under_a_running_capture() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let mut queue = Queue::open(root, Limits::quota(10_000))?;
		queue.push(&json!({"n": 1}))?;
		let mut writer = Writer::open(root)?;
		let write = |writer: &mut Writer| {
			writer.attempt(|tx, _| {
				tx.execute("UPDATE queue_meta SET record_count = record_count", [])?;
				Ok(())
			})
		};
		fs::write(root.join("listener.json"), b"{}")?;
		assert!(matches!(write(&mut writer)?, Attempt::Done(..)));
		writer.checkpoint()?;
		assert_eq!(writer.pending_frames()?, 0);
		assert!(matches!(write(&mut writer)?, Attempt::NotNow));
		// A limited wait ends with this connection restarting the WAL.
		writer.restart_after(Some(Duration::from_millis(50)));
		assert!(matches!(write(&mut writer)?, Attempt::NotNow));
		std::thread::sleep(Duration::from_millis(60));
		assert!(matches!(write(&mut writer)?, Attempt::Done(..)));
		writer.restart_after(None);
		writer.checkpoint()?;
		assert!(matches!(write(&mut writer)?, Attempt::NotNow));
		// Capture restarts the WAL with its own commit.
		queue.push(&json!({"n": 2}))?;
		assert!(writer.pending_frames()? > 0);
		assert!(matches!(write(&mut writer)?, Attempt::Done(..)));
		// Nobody waits for the lock once capture has stopped.
		writer.checkpoint()?;
		fs::File::options()
			.write(true)
			.open(root.join("listener.json"))?
			.set_modified(SystemTime::now() - CAPTURE_STOPPED)?;
		assert!(matches!(write(&mut writer)?, Attempt::Done(..)));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn an_unreadable_capture_status_never_counts_as_stopped() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		assert!(Capture::read(root).stopped());
		// A symlink loop fails with an error other than "not found".
		let status = root.join("listener.json");
		std::os::unix::fs::symlink(&status, &status)?;
		assert_eq!(Capture::read(root), Capture::Unknown);
		spool::initialize(root)?;
		let mut queue = Queue::open(root, Limits::quota(10_000))?;
		queue.push(&json!({"n": 1}))?;
		let mut writer = Writer::open(root)?;
		writer.checkpoint()?;
		assert!(matches!(writer.attempt(|_, _| Ok(()))?, Attempt::NotNow));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn reopened_writers_share_one_index_descriptor() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let _queue = Queue::open(root, Limits::quota(10_000))?;
		let first = Writer::open(root)?;
		let second = Writer::open(root)?;
		assert!(Arc::ptr_eq(&first.index.0, &second.index.0));
		Ok(())
	}

	#[test]
	fn quarantine_gives_way_to_capture_and_refuses_another_payload() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let mut queue = Queue::open(root, Limits::quota(10_000))?;
		queue.push(&json!({"n": 1}))?;
		let mut quarantine = Quarantine::new(root);
		assert!(quarantine.store(1, b"raw", &json!({"error": "one"}))?);
		assert!(quarantine.store(1, b"raw", &json!({"error": "two"}))?);
		quarantine.store(1, b"other", &json!({})).unwrap_err();
		fs::write(root.join("listener.json"), b"{}")?;
		let mut capture = Other::start(root);
		capture.begin();
		assert!(!quarantine.store(2, b"raw", &json!({}))?);
		capture.rollback();
		assert!(quarantine.store(2, b"raw", &json!({}))?);
		Ok(())
	}
}
