//! The queue on disk, in which messages wait for the worker.
//!
//! The spool is a directory. Its queue is the SQLite database `queue.sqlite`. The [crate
//! page](crate) lists the other files.
//!
//! - One listener writes, with a [`Queue`]. The [`CaptureLock`] makes sure that there is only
//!   one.
//! - Any number of programs read, with a [`Reader`].
//! - [`retention`](crate::retention) deletes.
//!
//! Each message has a **sequence**, a number that starts at 1 and grows by one with each stored
//! message. A message keeps its number. Deleted messages leave holes, so a hole does not mean
//! that EDDN lost something.
//!
//! Call [`initialize`] once before the first capture. A queue in the earlier format has a file
//! for each message in the folder `queue`. A [`Reader`] can still read it. Before a listener can
//! use such a spool, `scripts/galaxy-queue-migrate.py` has to convert it.
//!
//! ```
//! use edd_eddn::spool::{self, Limits, Queue, Reader, Record};
//! use std::time::{Duration, UNIX_EPOCH};
//!
//! # let directory = tempfile::tempdir()?;
//! # let root = directory.path();
//! spool::initialize(root)?;
//!
//! // A listener does this part.
//! let mut queue = Queue::open(root, Limits::quota(1024 * 1024))?;
//! let report = serde_json::json!({"$schemaRef": "https://example.test/schema/1"});
//! let received_at = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
//! queue.push_batch(&[Record::encode(&report, received_at)?])?;
//!
//! // The worker does this part. Nothing has been acknowledged yet.
//! let reader = Reader::open(root)?;
//! let message = reader.message(1)?.expect("the first message has the sequence 1");
//! assert_eq!(message.captured_at, 1_800_000_000);
//! assert_eq!(serde_json::from_slice::<serde_json::Value>(&message.payload)?, report);
//! # Ok::<(), anyhow::Error>(())
//! ```
mod lock;
mod message;
mod queue;
mod reader;
mod record;
mod sqlite;
#[cfg(test)]
mod tests;

pub use crate::events::CaptureEventKind;
pub use lock::CaptureLock;
pub use message::Message;
pub use queue::{Limits, Queue, Usage};
pub use reader::{QueueSummary, Reader, Retained, SpoolUsage};
pub use record::Record;
pub(crate) use sqlite::{
	LOCK_WAIT, confirm, connection, database, name_lock_refusal, name_refusal,
};

use crate::storage::{self, is_dir, is_file};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;

const SCHEMA: &str = include_str!("spool.sql");
const FENCE: &[u8] = b"EDDN queue format 2: messages are in queue.sqlite. This file prevents legacy binaries from recreating the flat-file queue.\n";

/// Whether a spool has a queue in either format, or a conversion between them has started.
///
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

/// Creates the queue of a spool, or leaves one that is there in the current format.
///
/// The directory must exist. If the spool has an acknowledgment, the numbers of new messages
/// start after it.
///
/// # Errors
/// Returns an error if there is a queue in the [earlier format](self), or if the files cannot be
/// created.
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

/// The oldest (`ASC`) or newest (`DESC`) retained message.
pub(crate) fn edge(db: &Connection, order: &str) -> Result<Option<Retained>> {
	Ok(db
		.query_row(
			&format!(
				"SELECT sequence, captured_at FROM messages \
				ORDER BY sequence {order} LIMIT 1"
			),
			[],
			|r| {
				Ok(Retained {
					sequence: r.get::<_, i64>(0)?.unsigned_abs(),
					captured_at: r.get(1)?,
				})
			},
		)
		.optional()?)
}
