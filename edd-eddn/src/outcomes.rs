//! A ledger of what became of each message, so that handled messages can be deleted.
//!
//! The worker writes it, in the file [`FILE`] of the spool. The listener does not use it, so it
//! never waits for it.
//!
//! The ledger answers one question for [`retention`](crate::retention): may this acknowledged
//! message be deleted? It keeps the ranges of sequences that have an outcome, and a list of the
//! messages that are **held**. A message in a range that is not held can go. A message outside
//! the ranges is *untracked*: nothing is known about it, so it stays.
//!
//! For each kind of message and outcome the ledger also keeps a count. The counts remain when
//! the messages are deleted.
//!
//! # Order of the calls
//!
//! The worker opens the ledger with [`Ledger::open`] and makes sure with
//! [`Ledger::check_queue`] that it belongs to the queue. After each batch of work it calls
//! [`Ledger::commit`], and only then writes the acknowledgment. A program that only reads uses
//! [`Ledger::open_existing`].
mod rejections;
pub use rejections::{Rejection, RejectionSample};

use crate::{
	spool::{self, Reader},
	storage,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{
	Connection, OptionalExtension, Transaction, TransactionBehavior, params,
	types::{FromSql, FromSqlError, FromSqlResult, ValueRef},
};
use std::{
	collections::{BTreeMap, HashSet},
	fs,
	io::ErrorKind,
	ops::RangeInclusive,
	path::Path,
	time::Duration,
};

/// The name of the ledger's file in the spool.
pub const FILE: &str = "outcomes.sqlite";
const UNFINISHED: &str = "outcomes.new";
const APPLICATION_ID: i64 = 1_162_105_167;
/// Ledgers of this version are in use. A change to `outcomes.sql` needs the next
/// version and an upgrade of existing files in [`Ledger::open_existing`].
const VERSION: i64 = 1;
const SCHEMA: &str = include_str!("outcomes.sql");
/// Distinct kinds kept; further ones are counted under [`OTHER`], so hostile
/// schema or event names cannot grow the ledger.
const MAX_KINDS: i64 = 512;
/// The schema name under which further kinds are counted when the ledger already has 512.
///
/// The names come from the messages of strangers, so their number has to have a limit.
pub const OTHER: &str = "(other)";
const NAME_BYTES: usize = 96;
const REASON_BYTES: usize = 256;

/// What the worker decided about a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Classification {
	/// The message was used, or its data waits in the worker's database until it can be used.
	Applied,
	/// The same message was already used before.
	///
	/// The worker in `edd-galaxy-sync` does not use this outcome at present.
	Duplicate,
	/// The message has nothing that the worker stores. The reason says why.
	Ignored,
	/// The name or position of the system does not fit its address, or its name is not the one that
	/// is stored for this address.
	IdentityConflict,
	/// The message was only a test of a sender.
	///
	/// This is rare, because the listener drops messages with a test schema before the queue.
	TestMessage,
	/// This version of the worker does not know the schema of the message.
	UnsupportedSchema,
	/// This version of the worker does not know the event in the message.
	UnsupportedEvent,
	/// The message is about a system or a station that the worker does not know, and its data could
	/// not wait in the worker's database either.
	Deferred,
	/// The message is about something that the worker was not asked to collect.
	///
	/// The worker in `edd-galaxy-sync` does not use this outcome at present.
	OutsideScope,
	/// The worker could not use the content of the message, or the database refused its data.
	///
	/// The message itself is valid JSON. One that the listener cannot read never gets a sequence
	/// or an outcome.
	Rejected,
}

impl Classification {
	/// All outcomes.
	pub const ALL: [Self; 10] = [
		Self::Applied,
		Self::Duplicate,
		Self::Ignored,
		Self::IdentityConflict,
		Self::TestMessage,
		Self::UnsupportedSchema,
		Self::UnsupportedEvent,
		Self::Deferred,
		Self::OutsideScope,
		Self::Rejected,
	];

	/// The name of the outcome in the ledger and in reports.
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Applied => "applied",
			Self::Duplicate => "duplicate",
			Self::Ignored => "ignored",
			Self::IdentityConflict => "identity_conflict",
			Self::TestMessage => "test_message",
			Self::UnsupportedSchema => "unsupported_schema",
			Self::UnsupportedEvent => "unsupported_event",
			Self::Deferred => "deferred_unlocated_or_ambiguous",
			Self::OutsideScope => "ignored_outside_scope",
			Self::Rejected => "rejected",
		}
	}

	/// The outcome with this name, or `None` if there is no such outcome.
	#[must_use]
	pub fn parse(text: &str) -> Option<Self> {
		Self::ALL.into_iter().find(|value| value.as_str() == text)
	}

	/// Whether a message with this outcome stays in the queue.
	///
	/// This is so for [`UnsupportedSchema`](Self::UnsupportedSchema),
	/// [`UnsupportedEvent`](Self::UnsupportedEvent), [`Deferred`](Self::Deferred) and
	/// [`Rejected`](Self::Rejected).
	///
	/// Such a message still has information that was not used. It is kept until it is replayed with
	/// another outcome, or until somebody discards it.
	#[must_use]
	pub fn held(self) -> bool {
		matches!(
			self,
			Self::UnsupportedSchema | Self::UnsupportedEvent | Self::Deferred | Self::Rejected
		)
	}
}

impl FromSql for Classification {
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
		Self::parse(value.as_str()?).ok_or(FromSqlError::InvalidType)
	}
}

/// The outcome of one message, as the worker records it with [`Ledger::commit`].
///
/// The names and the reason are shortened when they are stored.
#[derive(Clone, Debug)]
pub struct Entry {
	/// The number of the message in the queue.
	pub sequence: u64,
	/// The address of the EDDN schema that the message names, or `None` if that is not known.
	pub schema: Option<String>,
	/// The name of the event in the message, for example `Docked`. `None` if it has none or it is not
	/// known.
	pub event: Option<String>,
	/// What was decided.
	pub classification: Classification,
	/// Why: a short fixed text for an ignored message, and an error text for a rejected one.
	pub reason: Option<String>,
	/// The size of the message in the queue, in bytes.
	pub bytes: u64,
	/// When the message was received, in Unix seconds by the clock of the listener.
	pub captured_at: i64,
	/// The payload's SHA-256, which ties the ledger to its queue.
	pub checksum: [u8; 32],
}

/// A message that stays in the queue although it is acknowledged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
	/// The number of the message in the queue.
	pub sequence: u64,
	/// The schema of the message, as in [`Entry::schema`].
	pub schema: Option<String>,
	/// The event of the message, as in [`Entry::event`].
	pub event: Option<String>,
	/// Why it is held. [`Classification::held`] is `true` for this value.
	pub classification: Classification,
	/// The text from [`Entry::reason`]. It can contain parts of the message.
	pub reason: Option<String>,
}

/// How many messages there were of one schema and event with one outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kind {
	/// The schema, or [`OTHER`] for the kinds that have no count of their own.
	pub schema: Option<String>,
	/// The event of these messages, as in [`Entry::event`].
	pub event: Option<String>,
	/// What was decided about them.
	pub classification: Classification,
	/// Why, if the outcome has a reason. For rejected messages it is a short code, or `None` if the
	/// error has no code.
	pub reason: Option<String>,
	/// How many messages were counted, including deleted ones.
	pub messages: u64,
	/// How many of them are still held.
	pub held: u64,
	/// The highest sequence among them.
	pub last_sequence: u64,
	/// When that message was received, in Unix seconds by the clock of the listener.
	pub last_at: i64,
}

/// The sums over all kinds, from [`Ledger::totals`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
	/// How many messages had each outcome, by its [name](Classification::as_str).
	///
	/// Each recorded message is counted once, and deleted ones stay in the count.
	pub counts: BTreeMap<String, u64>,
	/// How many messages are held now.
	pub held: u64,
	/// How many bytes the held messages take in the queue.
	pub held_bytes: u64,
	/// The lowest sequence with an outcome, or `None` if the ledger is empty.
	pub tracked_from: Option<u64>,
}

/// What the ledger says about deleting one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
	/// It has an outcome and is not held. Retention can delete it when it is acknowledged and old
	/// enough.
	Disposable,
	/// It is held and stays.
	Held,
	/// It has no outcome, so nobody knows whether it was used. It stays.
	Untracked,
}

/// What the ledger says about one range of sequences, read at one moment by
/// [`Ledger::window`].
#[derive(Debug)]
pub struct Window {
	recorded: Vec<(u64, u64)>,
	held: HashSet<u64>,
}

impl Window {
	/// What the ledger says about one message.
	///
	/// Ask only for sequences in the range that the window was read for. Others can look untracked
	/// although they are not.
	#[must_use]
	pub fn standing(&self, sequence: u64) -> Standing {
		if self.held.contains(&sequence) {
			return Standing::Held;
		}
		let index = self.recorded.partition_point(|range| range.0 <= sequence);
		if index > 0 && self.recorded[index - 1].1 >= sequence {
			Standing::Disposable
		} else {
			Standing::Untracked
		}
	}
}

/// An open ledger of outcomes.
///
/// One process at a time should write to it. Others can read it meanwhile.
pub struct Ledger {
	db: Connection,
}

impl std::fmt::Debug for Ledger {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Ledger").finish_non_exhaustive()
	}
}

fn signed(sequence: u64) -> Result<i64> {
	i64::try_from(sequence).context("queue sequence exceeds the ledger range")
}

fn unsigned(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
	let value: i64 = row.get(index)?;
	u64::try_from(value).map_err(|_negative| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

/// A stored name: control characters removed and cut at a character boundary.
fn name(text: Option<&str>, limit: usize) -> Option<String> {
	let mut out = String::new();
	for c in text?.chars().filter(|c| !c.is_control()) {
		if out.len() + c.len_utf8() > limit {
			break;
		}
		out.push(c);
	}
	(!out.is_empty()).then_some(out)
}

/// The form in which the ledger stores a schema or event, for comparisons.
#[must_use]
pub fn stored_name(text: &str) -> Option<String> {
	name(Some(text), NAME_BYTES)
}

fn remove_unfinished(root: &Path) -> Result<()> {
	for suffix in ["", "-wal", "-shm"] {
		match fs::remove_file(root.join(format!("{UNFINISHED}{suffix}"))) {
			Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
			_ => {}
		}
	}
	Ok(())
}

impl Ledger {
	/// Opens the ledger of a spool, or creates an empty one.
	///
	/// # Errors
	/// Returns an error if the file is a symlink, has another format, or cannot be opened.
	pub fn open(root: &Path) -> Result<Self> {
		if let Some(ledger) = Self::open_existing(root)? {
			return Ok(ledger);
		}
		// Another process may open the ledger at any moment, and SQLite neither
		// hides a half-created database nor waits for the switch to WAL. Finish
		// the file under another name first.
		let _creating = storage::lock_waiting(root, "outcomes.lock", Duration::from_secs(30))
			.context("another process is creating the outcome ledger")?;
		if let Some(ledger) = Self::open_existing(root)? {
			return Ok(ledger);
		}
		let unfinished = root.join(UNFINISHED);
		remove_unfinished(root)?;
		let db = spool::database(&unfinished, true, "outcome ledger", spool::LOCK_WAIT)?;
		db.execute_batch(&format!(
			"BEGIN; PRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = {VERSION}; {SCHEMA} COMMIT;"
		))?;
		let busy: bool = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
		ensure!(!busy, "new outcome ledger could not be completed");
		db.close().map_err(|(_, error)| error)?;
		fs::rename(&unfinished, root.join(FILE))?;
		// Some SQLite builds keep the emptied WAL file after the last close.
		remove_unfinished(root)?;
		storage::sync_dir(root)?;
		Self::open_existing(root)?.context("new outcome ledger is missing")
	}

	/// Opens the ledger of a spool, or returns `None` if there is none.
	///
	/// # Errors
	/// Returns an error if the ledger exists but is unreadable.
	pub fn open_existing(root: &Path) -> Result<Option<Self>> {
		let path = root.join(FILE);
		match fs::symlink_metadata(&path) {
			Ok(_) => Self::checked(spool::database(
				&path,
				false,
				"outcome ledger",
				spool::LOCK_WAIT,
			)?)
			.map(Some),
			Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
			Err(error) => Err(error).context("inspect outcome ledger"),
		}
	}

	/// An empty in-memory ledger: every message reads as untracked.
	///
	/// # Errors
	/// Returns an error if SQLite cannot allocate it.
	pub fn empty() -> Result<Self> {
		let db = Connection::open_in_memory()?;
		db.execute_batch(SCHEMA)?;
		Ok(Self { db })
	}

	/// Say so if the system refused permission for the operation that just failed
	/// on this ledger.
	#[must_use]
	pub fn name_refusal(&self, error: anyhow::Error) -> anyhow::Error {
		spool::name_refusal(&self.db, error)
	}

	fn checked(db: Connection) -> Result<Self> {
		let application: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
		let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
		ensure!(
			application == APPLICATION_ID && version == VERSION,
			"unknown outcome ledger format"
		);
		Ok(Self { db })
	}

	/// Makes sure that everything in the ledger is on the disk.
	///
	/// Call it before you write the acknowledgment if an earlier [`commit`](Self::commit) reported
	/// an error, or if the program has just opened the ledger again after a crash. The earlier
	/// batch can be in the ledger although it is not safely on the disk, and repeating it would
	/// find nothing to write.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be synced.
	pub fn confirm(&self) -> Result<()> {
		spool::confirm(&self.db)
	}

	/// Records the outcomes of a batch of messages and writes them to the disk.
	///
	/// A sequence can be repeated and is never counted twice. A held message gets its new outcome.
	/// Any other recorded message keeps its first one, but it becomes held if the new outcome is
	/// one that [holds](Classification::held) messages.
	///
	/// # Errors
	/// Returns an error if the batch cannot be committed; none of it is then recorded.
	pub fn commit(&mut self, entries: &[Entry]) -> Result<()> {
		if entries.is_empty() {
			return Ok(());
		}
		let now = chrono::Utc::now().timestamp();
		let tx = self
			.db
			.transaction_with_behavior(TransactionBehavior::Immediate)?;
		for entry in entries {
			apply(&tx, entry, now)?;
		}
		tx.execute("DELETE FROM kind WHERE messages = 0 AND held = 0", [])?;
		if let Some(last) = entries.iter().max_by_key(|entry| entry.sequence) {
			tx.execute(
				"INSERT INTO anchor VALUES(1, ?1, ?2) ON CONFLICT(id) DO UPDATE
				SET sequence = excluded.sequence, sha256 = excluded.sha256
				WHERE excluded.sequence >= anchor.sequence",
				params![signed(last.sequence)?, last.checksum],
			)?;
		}
		tx.commit()?;
		Ok(())
	}

	/// Refuses a queue that this ledger and `ack` do not describe.
	///
	/// That can be an older copy restored beside them. Capture numbers such a copy's new
	/// messages with sequences that are already acknowledged and recorded.
	///
	/// A queue in the [earlier format](crate::spool) is not checked.
	///
	/// # Errors
	/// Returns an error if the queue is another one or cannot be read.
	pub fn check_queue(&self, queue: &Reader, ack: u64) -> Result<()> {
		match queue {
			Reader::Sqlite(db) => self.check(db, ack),
			Reader::Legacy(_) => Ok(()),
		}
	}

	pub(crate) fn check(&self, queue: &Connection, ack: u64) -> Result<()> {
		// Read the ledger first: a worker may record a newer message meanwhile,
		// and then the queue's end, read later, already covers it.
		let anchor: Option<(i64, Vec<u8>)> = self
			.db
			.query_row("SELECT sequence, sha256 FROM anchor", [], |r| {
				Ok((r.get(0)?, r.get(1)?))
			})
			.optional()?;
		let next = spool::next_sequence(queue)?;
		ensure!(
			next > ack,
			"the queue ends at sequence {} but {ack} is acknowledged: queue.sqlite does not belong to ack.json",
			next - 1
		);
		let Some((sequence, checksum)) = anchor else {
			return Ok(());
		};
		let stored: Option<Vec<u8>> = queue
			.query_row(
				"SELECT sha256 FROM messages WHERE sequence = ?1",
				[sequence],
				|r| r.get(0),
			)
			.optional()?;
		ensure!(
			next > sequence.unsigned_abs() && stored.is_none_or(|stored| stored == checksum),
			"{FILE} describes another queue: message {sequence} differs or does not exist yet"
		);
		Ok(())
	}

	/// Stop holding messages that were explicitly discarded. They stay recorded
	/// and counted.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be updated.
	pub fn release(&mut self, sequences: &[u64]) -> Result<u64> {
		let mut released = 0;
		for batch in sequences.chunks(1_024) {
			let tx = self
				.db
				.transaction_with_behavior(TransactionBehavior::Immediate)?;
			for &sequence in batch {
				let sequence = signed(sequence)?;
				if let Some(held) = held_row(&tx, sequence)? {
					remove_held(&tx, sequence, &held)?;
					released += 1;
				}
			}
			tx.execute("DELETE FROM kind WHERE messages = 0 AND held = 0", [])?;
			tx.commit()?;
		}
		Ok(released)
	}

	/// The last sequence of the recorded range containing `sequence`.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn recorded_through(&self, sequence: u64) -> Result<Option<u64>> {
		let sequence = signed(sequence)?;
		Ok(range_before(&self.db, sequence)?
			.filter(|range| range.1 >= sequence)
			.map(|range| range.1.unsigned_abs()))
	}

	/// How many sequences in `range` have no recorded outcome.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn unrecorded(&self, range: RangeInclusive<u64>) -> Result<u64> {
		if range.is_empty() {
			return Ok(0);
		}
		let (from, through) = range.into_inner();
		let covered = self.db.query_row(
			"SELECT coalesce(sum(min(last, ?2) - max(first, ?1) + 1), 0)
			FROM recorded WHERE first <= ?2 AND last >= ?1",
			params![signed(from)?, signed(through)?],
			|r| unsigned(r, 0),
		)?;
		Ok((through - from + 1).saturating_sub(covered))
	}

	/// What is recorded about the sequences in `range`.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn window(&mut self, range: RangeInclusive<u64>) -> Result<Window> {
		let (from, through) = (signed(*range.start())?, signed(*range.end())?);
		let tx = self.db.transaction()?;
		let mut recorded: Vec<(u64, u64)> = range_before(&tx, from)?
			.into_iter()
			.map(|(first, last)| (first.unsigned_abs(), last.unsigned_abs()))
			.collect();
		recorded.extend(
			tx.prepare_cached(
				"SELECT first, last FROM recorded WHERE first > ?1 \
				AND first <= ?2 ORDER BY first",
			)?
			.query_map([from, through], |r| Ok((unsigned(r, 0)?, unsigned(r, 1)?)))?
			.collect::<rusqlite::Result<Vec<_>>>()?,
		);
		let held = tx
			.prepare_cached("SELECT sequence FROM held WHERE sequence BETWEEN ?1 AND ?2")?
			.query_map([from, through], |r| unsigned(r, 0))?
			.collect::<rusqlite::Result<_>>()?;
		tx.commit()?;
		Ok(Window { recorded, held })
	}

	/// The first `limit` held messages in `range`, in sequence order.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn held(&self, range: RangeInclusive<u64>, limit: usize) -> Result<Vec<Held>> {
		Ok(self
			.db
			.prepare_cached(
				"SELECT sequence, schema, event, classification, reason FROM held
				WHERE sequence BETWEEN ?1 AND ?2 ORDER BY sequence LIMIT ?3",
			)?
			.query_map(
				params![
					signed(*range.start())?,
					signed(*range.end())?,
					i64::try_from(limit)?
				],
				|r| {
					Ok(Held {
						sequence: unsigned(r, 0)?,
						schema: r.get(1)?,
						event: r.get(2)?,
						classification: r.get(3)?,
						reason: r.get(4)?,
					})
				},
			)?
			.collect::<rusqlite::Result<_>>()?)
	}

	/// The sums over all kinds. This is quick, because the ledger keeps counters.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn totals(&self) -> Result<Totals> {
		let mut totals = Totals::default();
		let mut statement = self.db.prepare_cached(
			"SELECT classification, sum(messages), sum(held), sum(held_bytes) \
			FROM kind GROUP BY classification",
		)?;
		let mut rows = statement.query([])?;
		while let Some(row) = rows.next()? {
			totals.counts.insert(row.get(0)?, unsigned(row, 1)?);
			totals.held += unsigned(row, 2)?;
			totals.held_bytes += unsigned(row, 3)?;
		}
		totals.tracked_from = self
			.db
			.query_row("SELECT min(first) FROM recorded", [], |r| {
				r.get::<_, Option<i64>>(0)
			})?
			.map(i64::unsigned_abs);
		Ok(totals)
	}

	/// The kinds with the most held messages, then the most messages.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn kinds(&self, limit: usize) -> Result<Vec<Kind>> {
		Ok(self
			.db
			.prepare_cached(
				"SELECT nullif(schema, ''), nullif(event, ''), classification, nullif(reason, ''),
					messages, held, last_sequence, last_at
				FROM kind ORDER BY held DESC, messages DESC, id LIMIT ?1",
			)?
			.query_map([i64::try_from(limit)?], |r| {
				Ok(Kind {
					schema: r.get(0)?,
					event: r.get(1)?,
					classification: r.get(2)?,
					reason: r.get(3)?,
					messages: unsigned(r, 4)?,
					held: unsigned(r, 5)?,
					last_sequence: unsigned(r, 6)?,
					last_at: r.get(7)?,
				})
			})?
			.collect::<rusqlite::Result<_>>()?)
	}
}

fn range_before(db: &Connection, sequence: i64) -> Result<Option<(i64, i64)>> {
	Ok(db
		.prepare_cached(
			"SELECT first, last FROM recorded WHERE first <= ?1 \
			ORDER BY first DESC LIMIT 1",
		)?
		.query_row([sequence], |r| Ok((r.get(0)?, r.get(1)?)))
		.optional()?)
}

struct HeldRow {
	kind: i64,
	bytes: i64,
	counted: bool,
	classification: Classification,
	reason: Option<String>,
}

fn held_row(tx: &Transaction<'_>, sequence: i64) -> Result<Option<HeldRow>> {
	Ok(tx
		.prepare_cached(
			"SELECT kind, bytes, counted, classification, reason \
			FROM held WHERE sequence = ?1",
		)?
		.query_row([sequence], |r| {
			Ok(HeldRow {
				kind: r.get(0)?,
				bytes: r.get(1)?,
				counted: r.get(2)?,
				classification: r.get(3)?,
				reason: r.get(4)?,
			})
		})
		.optional()?)
}

fn remove_held(tx: &Transaction<'_>, sequence: i64, held: &HeldRow) -> Result<()> {
	tx.prepare_cached("DELETE FROM held WHERE sequence = ?1")?
		.execute([sequence])?;
	tx.prepare_cached(
		"UPDATE kind SET held = held - 1, held_bytes = held_bytes - ?2 WHERE id = ?1",
	)?
	.execute([held.kind, held.bytes])?;
	Ok(())
}

/// Add one sequence to the recorded ranges, joining its neighbors. Returns
/// whether it was new.
fn record(tx: &Transaction<'_>, sequence: i64) -> Result<bool> {
	let before = range_before(tx, sequence)?;
	if before.is_some_and(|range| range.1 >= sequence) {
		return Ok(false);
	}
	let after: Option<i64> = tx
		.prepare_cached("SELECT last FROM recorded WHERE first = ?1")?
		.query_row([sequence + 1], |r| r.get(0))
		.optional()?;
	if after.is_some() {
		tx.prepare_cached("DELETE FROM recorded WHERE first = ?1")?
			.execute([sequence + 1])?;
	}
	let first = before
		.filter(|range| range.1 + 1 == sequence)
		.map_or(sequence, |range| range.0);
	tx.prepare_cached(
		"INSERT INTO recorded VALUES(?1, ?2) ON CONFLICT(first) \
		DO UPDATE SET last = excluded.last",
	)?
	.execute([first, after.unwrap_or(sequence)])?;
	Ok(true)
}

fn kind_id(tx: &Transaction<'_>, entry: &Entry) -> Result<i64> {
	let schema = name(entry.schema.as_deref(), NAME_BYTES).unwrap_or_default();
	let event = name(entry.event.as_deref(), NAME_BYTES).unwrap_or_default();
	// Never publish raw errors. They can contain arbitrary message content.
	// Only a recognized diagnostic may add a fixed category to the totals.
	let reason = if entry.classification == Classification::Rejected {
		rejections::category(&schema, entry.reason.as_deref()).map(str::to_owned)
	} else {
		name(entry.reason.as_deref(), NAME_BYTES)
	}
	.unwrap_or_default();
	let classification = entry.classification.as_str();
	let find = |schema: &str, event: &str, reason: &str| -> Result<Option<i64>> {
		Ok(tx
			.prepare_cached(
				"SELECT id FROM kind WHERE schema = ?1 AND event = ?2 \
				AND classification = ?3 AND reason = ?4",
			)?
			.query_row([schema, event, classification, reason], |r| r.get(0))
			.optional()?)
	};
	if let Some(id) = find(&schema, &event, &reason)? {
		return Ok(id);
	}
	let kinds: i64 = tx
		.prepare_cached("SELECT count(*) FROM kind")?
		.query_row([], |r| r.get(0))?;
	let (schema, event) = if kinds >= MAX_KINDS {
		if let Some(id) = find(OTHER, "", &reason)? {
			return Ok(id);
		}
		(OTHER, "")
	} else {
		(schema.as_str(), event.as_str())
	};
	tx.prepare_cached(
		"INSERT INTO kind(schema, event, classification, reason) VALUES(?1, ?2, ?3, ?4)",
	)?
	.execute([schema, event, classification, &reason])?;
	Ok(tx.last_insert_rowid())
}

fn apply(tx: &Transaction<'_>, entry: &Entry, now: i64) -> Result<()> {
	let sequence = signed(entry.sequence)?;
	let bytes = i64::try_from(entry.bytes)?;
	let reason = name(entry.reason.as_deref(), REASON_BYTES);
	let new = record(tx, sequence)?;
	let previous = held_row(tx, sequence)?;
	if let Some(held) = &previous {
		if held.classification == entry.classification && held.reason == reason {
			return Ok(());
		}
		remove_held(tx, sequence, held)?;
		if held.counted {
			tx.prepare_cached("UPDATE kind SET messages = messages - 1 WHERE id = ?1")?
				.execute([held.kind])?;
		}
	} else if !new && !entry.classification.held() {
		return Ok(());
	}
	// A recorded message that was not held keeps its first count, because the
	// ledger does not know which kind that was.
	let counted = new || previous.is_some_and(|held| held.counted);
	let kind = kind_id(tx, entry)?;
	if counted {
		tx.prepare_cached(
			"UPDATE kind SET messages = messages + 1,
				last_at = CASE WHEN ?2 > last_sequence THEN ?3 ELSE last_at END,
				last_sequence = max(last_sequence, ?2) WHERE id = ?1",
		)?
		.execute([kind, sequence, entry.captured_at])?;
	}
	if entry.classification.held() {
		tx.prepare_cached(
			"UPDATE kind SET held = held + 1, held_bytes = held_bytes + ?2,
				last_at = CASE WHEN ?3 > last_sequence THEN ?4 ELSE last_at END,
				last_sequence = max(last_sequence, ?3) WHERE id = ?1",
		)?
		.execute([kind, bytes, sequence, entry.captured_at])?;
		tx.prepare_cached("INSERT INTO held VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?
			.execute(params![
				sequence,
				kind,
				name(entry.schema.as_deref(), NAME_BYTES),
				name(entry.event.as_deref(), NAME_BYTES),
				entry.classification.as_str(),
				reason,
				bytes,
				counted,
				now
			])?;
	}
	Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	pub(crate) fn entry(sequence: u64, classification: Classification) -> Entry {
		Entry {
			sequence,
			schema: Some("fixture/1".into()),
			event: None,
			classification,
			reason: None,
			bytes: 10,
			captured_at: 1_000 + i64::try_from(sequence).unwrap(),
			checksum: [0; 32],
		}
	}

	fn ranges(ledger: &Ledger) -> Vec<(u64, u64)> {
		ledger
			.db
			.prepare("SELECT first, last FROM recorded ORDER BY first")
			.unwrap()
			.query_map([], |r| Ok((unsigned(r, 0)?, unsigned(r, 1)?)))
			.unwrap()
			.collect::<rusqlite::Result<_>>()
			.unwrap()
	}

	#[test]
	fn ranges_merge_in_any_order_and_expose_gaps() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut ledger = Ledger::open(d.path())?;
		for sequence in [5, 3, 9, 4, 1, 10, 5] {
			ledger.commit(&[entry(sequence, Classification::Applied)])?;
		}
		assert_eq!(ranges(&ledger), [(1, 1), (3, 5), (9, 10)]);
		assert_eq!(ledger.unrecorded(1..=10)?, 4);
		assert_eq!(ledger.unrecorded(4..=9)?, 3);
		assert_eq!(ledger.unrecorded(RangeInclusive::new(7, 6))?, 0);
		ledger.commit(&[entry(2, Classification::Applied)])?;
		assert_eq!(ranges(&ledger), [(1, 5), (9, 10)]);
		let window = ledger.window(2..=9)?;
		assert_eq!(window.standing(2), Standing::Disposable);
		assert_eq!(window.standing(6), Standing::Untracked);
		assert_eq!(window.standing(9), Standing::Disposable);
		assert_eq!(ledger.totals()?.counts["applied"], 7);
		drop(ledger);
		assert_eq!(
			ranges(&Ledger::open_existing(d.path())?.unwrap()),
			[(1, 5), (9, 10)]
		);
		Ok(())
	}

	#[test]
	fn replays_move_held_messages_and_never_count_twice() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut ledger = Ledger::open(d.path())?;
		let batch: Vec<_> = [
			Classification::UnsupportedSchema,
			Classification::Deferred,
			Classification::Applied,
			Classification::TestMessage,
			Classification::Rejected,
		]
		.into_iter()
		.zip(1..)
		.map(|(classification, sequence)| entry(sequence, classification))
		.collect();
		ledger.commit(&batch)?;
		let first = ledger.totals()?;
		assert_eq!((first.held, first.held_bytes), (3, 30));
		assert_eq!(first.tracked_from, Some(1));
		// A crash after the ledger commit repeats the whole batch.
		ledger.commit(&batch)?;
		assert_eq!(ledger.totals()?, first);
		assert_eq!(ledger.window(1..=5)?.standing(2), Standing::Held);
		// Held messages move; a projected message keeps its first outcome.
		ledger.commit(&[
			entry(1, Classification::Applied),
			entry(2, Classification::UnsupportedEvent),
			entry(3, Classification::Duplicate),
		])?;
		let moved = ledger.totals()?;
		assert_eq!(moved.counts.values().sum::<u64>(), 5);
		assert_eq!(moved.counts["applied"], 2);
		assert_eq!(moved.counts["unsupported_event"], 1);
		assert!(!moved.counts.contains_key("duplicate"));
		assert!(!moved.counts.contains_key("unsupported_schema"));
		assert_eq!((moved.held, moved.held_bytes), (2, 20));
		// A projected message that is now rejected is held without a new count,
		// and leaving again restores the same totals.
		ledger.commit(&[entry(3, Classification::Rejected)])?;
		let rejected = ledger.totals()?;
		assert_eq!(rejected.held, 3);
		assert_eq!(rejected.counts, moved.counts);
		ledger.commit(&[entry(3, Classification::Applied)])?;
		assert_eq!(ledger.totals()?, moved);
		assert_eq!(ledger.release(&[2, 3, 5])?, 2);
		assert_eq!(ledger.totals()?.held, 0);
		assert_eq!(ledger.totals()?.counts, moved.counts);
		assert_eq!(ledger.window(1..=5)?.standing(5), Standing::Disposable);
		Ok(())
	}

	#[test]
	fn a_known_location_error_has_a_public_category_but_the_text_stays_local() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut ledger = Ledger::open(d.path())?;
		let error = "journal/1: the position is outside the cube of the system address";
		let rejected = |sequence, reason: &str| Entry {
			schema: Some("journal/1".into()),
			reason: Some(reason.to_owned()),
			..entry(sequence, Classification::Rejected)
		};
		ledger.commit(&[
			rejected(1, error),
			rejected(2, "arbitrary text"),
			rejected(3, &format!("{error} extra")),
		])?;
		let kinds = ledger.kinds(10)?;
		assert_eq!(kinds.len(), 2);
		assert!(
			kinds
				.iter()
				.any(|k| k.reason.as_deref() == Some("position_address_mismatch") && k.held == 1)
		);
		assert!(kinds.iter().any(|k| k.reason.is_none() && k.held == 2));
		assert_eq!(ledger.held(1..=3, 3)?[0].reason.as_deref(), Some(error));
		Ok(())
	}

	#[test]
	fn names_and_kinds_are_bounded() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut ledger = Ledger::open(d.path())?;
		let batch: Vec<_> = (1..=600)
			.map(|n| Entry {
				schema: Some(format!("hostile\0/{n}/{}", "é".repeat(200))),
				..entry(n, Classification::UnsupportedSchema)
			})
			.collect();
		ledger.commit(&batch)?;
		let kinds = ledger.kinds(1_000)?;
		assert_eq!(kinds.len(), usize::try_from(MAX_KINDS)? + 1);
		assert_eq!(kinds[0].schema.as_deref(), Some(OTHER));
		assert_eq!(kinds[0].held, 88);
		assert!(
			kinds
				.iter()
				.all(|kind| kind.schema.as_ref().unwrap().len() <= NAME_BYTES)
		);
		// A rejected message's error is kept on its held row, not as a kind.
		ledger.commit(&[Entry {
			reason: Some("x".repeat(1_000)),
			..entry(601, Classification::Rejected)
		}])?;
		let held = ledger.held(601..=700, 10)?;
		assert_eq!(held[0].reason.as_ref().map(String::len), Some(REASON_BYTES));
		assert_eq!(ledger.totals()?.held, 601);
		Ok(())
	}

	#[test]
	fn two_connections_write_the_same_ledger() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		Ledger::open(root)?;
		std::thread::scope(|scope| {
			let writers: Vec<_> = [1, 2]
				.into_iter()
				.map(|offset| {
					scope.spawn(move || -> Result<()> {
						let mut ledger = Ledger::open(root)?;
						for n in 0..50 {
							ledger.commit(&[entry(offset + 2 * n, Classification::Applied)])?;
						}
						Ok(())
					})
				})
				.collect();
			writers.into_iter().try_for_each(|w| w.join().unwrap())
		})?;
		let ledger = Ledger::open(root)?;
		assert_eq!(ranges(&ledger), [(1, 100)]);
		assert_eq!(ledger.totals()?.counts["applied"], 100);
		Ok(())
	}

	#[test]
	fn concurrent_creators_and_readers_see_only_a_finished_ledger() -> Result<()> {
		for _ in 0..20 {
			let d = tempfile::tempdir()?;
			let root = d.path();
			std::thread::scope(|scope| {
				let threads: Vec<_> = (1..=6)
					.map(|n| {
						scope.spawn(move || -> Result<()> {
							if n % 2 == 0 {
								Ledger::open_existing(root)?;
							}
							Ledger::open(root)?.commit(&[entry(n, Classification::Applied)])
						})
					})
					.collect();
				threads.into_iter().try_for_each(|t| t.join().unwrap())
			})?;
			assert_eq!(ranges(&Ledger::open(root)?), [(1, 6)]);
		}
		Ok(())
	}

	#[test]
	fn foreign_files_are_refused_and_an_interrupted_creation_is_finished() -> Result<()> {
		let d = tempfile::tempdir()?;
		assert!(Ledger::open_existing(d.path())?.is_none());
		fs::write(d.path().join(UNFINISHED), b"interrupted")?;
		assert!(Ledger::open_existing(d.path())?.is_none());
		Ledger::open(d.path())?;
		assert!(Ledger::open_existing(d.path())?.is_some());

		let other = tempfile::tempdir()?;
		fs::write(
			other.path().join(FILE),
			b"not a database, but long enough to fail",
		)?;
		Ledger::open(other.path()).unwrap_err();
		Ledger::open_existing(other.path()).unwrap_err();
		#[cfg(unix)]
		{
			let linked = tempfile::tempdir()?;
			std::os::unix::fs::symlink(d.path().join(FILE), linked.path().join(FILE))?;
			Ledger::open(linked.path()).unwrap_err();
			Ledger::open_existing(linked.path()).unwrap_err();
		}
		Ok(())
	}
}
