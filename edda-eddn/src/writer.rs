//! Writes to the capture spool by any process other than capture.
//!
//! Capture shares SQLite's single write lock with these writes, and stops when
//! it waits longer than its 30-second busy timeout. Storage syncs can stall
//! for that long, so a transaction here never syncs while it holds the lock:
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
use crate::spool;
use anyhow::{Result, ensure};
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
	fs::{self, File},
	io::{Read, Seek, SeekFrom},
	mem::ManuallyDrop,
	path::{Path, PathBuf},
	time::{Duration, Instant, SystemTime},
};

/// These writes give way to capture instead of queueing behind it.
const BUSY_TIMEOUT: Duration = Duration::from_millis(250);
/// The listener rewrites `listener.json` every second from the thread that
/// commits. After this long without an update it is taken to be stopped.
pub(crate) const CAPTURE_STOPPED: Duration = Duration::from_secs(600);

/// How long ago the listener last updated its status file.
pub(crate) fn capture_age(root: &Path) -> Duration {
	fs::metadata(root.join("listener.json"))
		.and_then(|metadata| metadata.modified())
		.ok()
		.map_or(Duration::MAX, |at| {
			SystemTime::now().duration_since(at).unwrap_or_default()
		})
}

/// The SQLite WAL-index fields that tell a full WAL from a checkpointed one.
/// The layout is part of SQLite's documented file format.
struct WalIndex {
	// POSIX drops all of a process's locks on a file when any descriptor for
	// it closes. SQLite locks this file, so the descriptor is never closed.
	file: ManuallyDrop<File>,
}

impl WalIndex {
	const VERSION: u32 = 3_007_000;

	fn open(root: &Path) -> Result<Self> {
		Ok(Self {
			file: ManuallyDrop::new(File::open(root.join("queue.sqlite-shm"))?),
		})
	}

	/// Frames in the WAL, and how many of them are already in the database.
	fn frames(&self) -> Result<(u32, u32)> {
		let mut header = [0; 100];
		let mut file = &*self.file;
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
			index: WalIndex::open(root)?,
			restart_after: None,
			waiting: None,
		})
	}

	/// Begin a new wait for capture to restart the WAL, limited to `limit`.
	/// Capture that stopped at its quota commits nothing until space is freed,
	/// so whoever frees it cannot wait forever.
	pub(crate) fn restart_after(&mut self, limit: Option<Duration>) {
		self.restart_after = limit;
		self.waiting = None;
	}

	pub(crate) fn attempt<T>(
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
				return Ok(Attempt::NotNow);
			}
			Err(error) => return Err(error.into()),
		};
		let started = Instant::now();
		// No frame can be added by others now, so frames still missing from the
		// database prove that this transaction started before any restart point.
		let (frames, copied) = self.index.frames()?;
		if copied >= frames && capture_age(&self.root) < CAPTURE_STOPPED {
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
			.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
		Ok(started.elapsed())
	}

	/// WAL frames that are not in the database yet.
	pub(crate) fn pending_frames(&self) -> Result<u32> {
		let (frames, copied) = self.index.frames()?;
		Ok(frames.saturating_sub(copied))
	}
}

/// Copies of messages whose projection failed, kept for diagnosis. The message
/// itself stays in the queue, held by the outcome ledger, so a copy that
/// cannot be written without delaying capture is skipped.
pub struct Quarantine {
	root: PathBuf,
	writer: Option<Writer>,
}

impl Quarantine {
	const PATIENCE: Duration = Duration::from_secs(2);

	#[must_use]
	pub fn new(root: &Path) -> Self {
		Self {
			root: root.to_owned(),
			writer: None,
		}
	}

	/// Store a copy and its error report. Returns whether it was stored.
	///
	/// # Errors
	/// Returns an error if the write fails or a different payload is stored
	/// under the same sequence.
	pub fn store(&mut self, sequence: u64, raw: &[u8], report: &Value) -> Result<bool> {
		if !self.root.join("queue.sqlite").is_file() {
			let directory = self.root.join("quarantine");
			fs::create_dir_all(&directory)?;
			let path = directory.join(format!("{sequence:020}.json"));
			crate::storage::atomic_raw(&path, raw)?;
			crate::storage::atomic(&path.with_extension("error.json"), report)?;
			return Ok(true);
		}
		if self.writer.is_none() {
			self.writer = Some(Writer::open(&self.root)?);
		}
		let Some(writer) = &mut self.writer else {
			unreachable!("opened above");
		};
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
	use crate::spool::Queue;
	use serde_json::json;

	#[test]
	fn a_commit_never_restarts_the_wal_under_a_running_capture() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let mut queue = Queue::open(root, 10_000, 0)?;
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

	#[test]
	fn quarantine_gives_way_to_capture_and_refuses_another_payload() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let mut queue = Queue::open(root, 10_000, 0)?;
		queue.push(&json!({"n": 1}))?;
		let mut quarantine = Quarantine::new(root);
		assert!(quarantine.store(1, b"raw", &json!({"error": "one"}))?);
		assert!(quarantine.store(1, b"raw", &json!({"error": "two"}))?);
		assert!(quarantine.store(1, b"other", &json!({})).is_err());
		fs::write(root.join("listener.json"), b"{}")?;
		let spool::Reader::Sqlite(mut holder) = spool::Reader::open(root)? else {
			unreachable!()
		};
		let held = holder.transaction_with_behavior(TransactionBehavior::Immediate)?;
		assert!(!quarantine.store(2, b"raw", &json!({}))?);
		drop(held);
		assert!(quarantine.store(2, b"raw", &json!({}))?);
		Ok(())
	}
}
