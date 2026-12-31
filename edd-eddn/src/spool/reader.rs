//! The reading side, for SQLite queues and the flat files before them.
use super::{counters, edge, message::Message, ready, sqlite::connection};
use crate::storage::{self, is_dir, is_file};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
	collections::HashSet,
	fs,
	ops::RangeInclusive,
	path::{Path, PathBuf},
};

/// The reading side of a spool, for the worker and for reports.
///
/// It can be used while a listener writes. Each call reads the current state. If a spool has a
/// queue in the earlier format, most methods work, and the others return an error.
pub enum Reader {
	/// The current format. The value is the connection to `queue.sqlite`.
	Sqlite(Connection),
	/// The earlier format, with a file for each message. The value is the directory of the spool.
	Legacy(PathBuf),
}

impl std::fmt::Debug for Reader {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Sqlite(_) => f.write_str("Sqlite"),
			Self::Legacy(root) => f.debug_tuple("Legacy").field(root).finish(),
		}
	}
}

/// How many messages a queue holds, from [`Reader::summary`].
///
/// In JSON the field `format` says which format the queue has.
#[derive(Debug, Serialize)]
#[serde(tag = "format")]
pub enum QueueSummary {
	/// A queue in the current format.
	#[serde(rename = "sqlite-wal-v2")]
	Sqlite {
		/// The number of messages in the queue, including handled ones.
		queue_records: i64,
		/// How many bytes these messages take.
		queue_bytes: i64,
		/// How many of them are not acknowledged yet.
		pending: i64,
		/// How many messages have a copy made by [`Quarantine`](crate::Quarantine).
		quarantine_records: i64,
	},
	/// A queue in the earlier format. The fields mean the same.
	#[serde(rename = "legacy-files")]
	Legacy {
		/// The number of messages in the queue, including handled ones.
		queue_records: usize,
		/// How many bytes these messages take.
		queue_bytes: u64,
		/// How many of them are not acknowledged yet.
		pending: usize,
	},
}

impl Reader {
	/// Opens the queue of a spool for reading, in the current or the earlier format.
	///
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
			ensure!(
				is_dir(&root.join("queue"))?,
				"there is no EDDN queue in {}; run `eddington galaxy init` for this root first",
				root.display()
			);
			Ok(Self::Legacy(root.into()))
		}
	}
	/// Whether the queue still has a message.
	///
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
	/// The sequence of the newest message in the queue, or 0 if it is empty.
	///
	/// It can be lower than the acknowledgment, because retention deletes handled messages. For the
	/// number of waiting messages use [`summary`](Self::summary).
	///
	/// # Errors
	/// Returns an error if the queue cannot be read.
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
	/// Reads a message as it was stored, after checking its checksum.
	///
	/// A queue in the [earlier format](crate::spool) has no checksums to check.
	///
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
	/// Counts the messages of the queue, and those after `ack`.
	///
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
	/// Reads the schemas of up to `limit` messages after `ack`.
	///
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
					"SELECT payload FROM messages WHERE sequence>?1 \
					ORDER BY sequence LIMIT ?2",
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
						"SELECT payload, sha256, captured_at FROM messages \
						WHERE sequence = ?1",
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
	/// The first retained sequence in `range`.
	///
	/// # Errors
	/// Returns an error if the queue cannot be read.
	pub fn next_retained(&self, range: RangeInclusive<u64>) -> Result<Option<u64>> {
		match self {
			Self::Sqlite(db) => Ok(db
				.query_row(
					"SELECT min(sequence) FROM messages WHERE sequence BETWEEN ?1 AND ?2",
					[i64::try_from(*range.start())?, i64::try_from(*range.end())?],
					|r| r.get::<_, Option<i64>>(0),
				)?
				.map(i64::unsigned_abs)),
			Self::Legacy(root) => Ok(storage::records(root)?
				.into_iter()
				.map(|record| record.0)
				.find(|sequence| range.contains(sequence))),
		}
	}
	/// Reads up to `limit` retained messages in `range`, in order.
	///
	/// It stops after about `bytes` of messages, but returns at least one if there is one. It does
	/// not check the checksums, so call [`Message::verify`] for each message. Read a long range in
	/// several calls, because the files of the queue can grow during a long read.
	///
	/// # Errors
	/// Returns an error for a queue in the [earlier format](crate::spool), or if the queue cannot
	/// be read.
	pub fn page(
		&self,
		range: RangeInclusive<u64>,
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
			i64::try_from(*range.start())?,
			i64::try_from(*range.end())?,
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
	/// The oldest retained message.
	///
	/// # Errors
	/// Returns an error if the queue cannot be read.
	pub fn oldest(&self) -> Result<Option<Retained>> {
		match self {
			Self::Sqlite(db) => edge(db, "ASC"),
			Self::Legacy(root) => storage::records(root)?
				.first()
				.map(|(sequence, path)| {
					Ok(Retained {
						sequence: *sequence,
						captured_at: modified(path)?,
					})
				})
				.transpose(),
		}
	}
	/// What the spool holds, from counters, an index and file sizes.
	///
	/// # Errors
	/// Returns an error for a queue in the [earlier format](crate::spool), or if the queue cannot
	/// be read.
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
	/// Which of the sequences in `range` have a quarantine copy.
	///
	/// # Errors
	/// Returns an error for a queue in the [earlier format](crate::spool), or if the queue cannot
	/// be read.
	pub fn quarantined(&self, range: RangeInclusive<u64>) -> Result<HashSet<u64>> {
		match self {
			Self::Sqlite(db) => Ok(db
				.prepare_cached("SELECT sequence FROM quarantine WHERE sequence BETWEEN ?1 AND ?2")?
				.query_map(
					[i64::try_from(*range.start())?, i64::try_from(*range.end())?],
					|r| Ok(r.get::<_, i64>(0)?.unsigned_abs()),
				)?
				.collect::<rusqlite::Result<_>>()?),
			Self::Legacy(_) => anyhow::bail!("quarantine lookup requires a SQLite queue"),
		}
	}
}

/// How much the queue holds, from [`Reader::usage`].
#[derive(Debug)]
pub struct SpoolUsage {
	/// Payload bytes, which the capture quota limits.
	pub bytes: u64,
	/// Size of the database and its WAL on disk.
	pub file_bytes: u64,
	/// The oldest message in the queue, or `None` if the queue is empty.
	pub oldest: Option<Retained>,
}

/// Which message the spool still has, without what is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retained {
	/// The number of the message in the queue.
	pub sequence: u64,
	/// When it was received, in Unix seconds by the clock of the listener.
	pub captured_at: i64,
}

fn modified(path: &Path) -> Result<i64> {
	Ok(chrono::DateTime::<chrono::Utc>::from(fs::metadata(path)?.modified()?).timestamp())
}
