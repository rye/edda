//! The writing side: batches committed in sequence.
use super::{
	counters,
	lock::CaptureLock,
	ready,
	record::Record,
	sqlite::{confirm, connection_waiting, name_lock_refusal, name_refusal},
};
use crate::{
	locks::{self, Index},
	retry::{Gate, QuotaReached, Step},
	storage::is_dir,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::time::SystemTime;
use std::{
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};

/// How long a commit waits for SQLite's write lock before capture counts a
/// failed attempt, looks at its own state and tries again.
pub(super) const CAPTURE_LOCK_WAIT: Duration = Duration::from_secs(2);

/// How full the queue is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
	/// How many bytes the messages take. The files on the disk are larger.
	pub bytes: u64,
	/// How many bytes they can take, from [`Limits::quota`].
	pub quota: u64,
}

/// A commit whose result is unknown.
struct Doubt {
	first: i64,
	checksums: Vec<[u8; 32]>,
}

/// How much a [`Queue`] can store, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// The most that all messages can take, including handled ones that are still kept.
	pub quota: u64,
	/// What must stay free on the disk.
	pub reserve: u64,
}

impl Limits {
	/// Limits only the messages. The disk may fill up.
	#[must_use]
	pub const fn quota(quota: u64) -> Self {
		Self { quota, reserve: 0 }
	}
}

/// The writing side of a spool, for the one process that captures messages.
///
/// It holds the [`CaptureLock`] for as long as it exists. A [`Listener`](crate::Listener) uses
/// it as its [`Sink`](crate::Sink).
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

impl std::fmt::Debug for Queue {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Queue")
			.field("root", &self.root)
			.field("failed", &self.failed)
			.field("usage", &self.usage)
			.finish_non_exhaustive()
	}
}

impl Queue {
	/// Locks the spool for capture, and opens its queue.
	///
	/// # Errors
	/// Returns an error if the capture lock or queue database cannot be opened.
	pub fn open(root: &Path, limits: Limits) -> Result<Self> {
		Self::open_locked(&CaptureLock::acquire(root)?, limits)
	}

	/// Opens the queue of a spool that is already locked for capture.
	///
	/// # Errors
	/// Returns an error if the queue database cannot be opened for this capture lock.
	pub fn open_locked(lock: &CaptureLock, limits: Limits) -> Result<Self> {
		let root = lock.root.as_path();
		let db = Self::connect(root, CAPTURE_LOCK_WAIT)?;
		let bytes = counters(&db.0)?.1;
		Ok(Self {
			root: root.into(),
			db: Some(db),
			failed: false,
			doubt: None,
			usage: Usage {
				bytes,
				quota: limits.quota,
			},
			reserve: limits.reserve,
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
				"SELECT captured_at FROM messages WHERE captured_at <= ?1 \
				ORDER BY sequence DESC LIMIT 1",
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

#[cfg(test)]
mod tests;
