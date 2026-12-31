//! Deletes messages from the queue after they have been handled.
//!
//! A message is deleted only if it is acknowledged, old enough, has a recorded outcome and is
//! not held. Anything that cannot be proven handled stays. The one exception is
//! [`Cleanup::discard_held`]. [`outcomes`](crate::outcomes) explains these terms.
//!
//! Messages that stay count toward the quota of the queue too. If they fill it, the listener
//! stops, so look at why they stay. The background retention warns on stderr long before that.
//!
//! There are two ways to use this. [`cleanup`] is for a command that an operator runs.
//! [`Retention`] is for a worker that runs for a long time: it deletes in the background.
//!
//! # When the background retention deletes
//!
//! - Handled messages older than [`Policy::age_seconds`] go.
//! - If the queue uses half of its quota, younger ones go too, oldest first, until it uses 40
//!   percent. Messages from the last hour stay.
//! - If it uses 85 percent, messages from the last hour can go too. The listener would soon stop,
//!   which would lose more.
//!
//! If many messages cannot be deleted, the limits of 50 and 40 percent move up.
//! [`Reservation`](crate::reservation::Reservation) protects the messages that a running replay
//! still needs, unless the queue is over 85 percent.
//!
//! # Making way for the listener
//!
//! The listener and the deletion share one write lock, and waiting messages are only in memory.
//! Every deletion therefore uses short transactions, which do not wait for the disk while they
//! hold the lock.
use crate::{
	connections::Connections,
	outcomes::{Ledger, Standing},
	reservation,
	spool::{self, Reader},
	storage,
	writer::{Attempt, CAPTURE_STOPPED, Capture, Writer},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde::Serialize;
use std::{
	fs,
	path::{Path, PathBuf},
	sync::{Arc, Condvar, Mutex, PoisonError},
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The file whose lock says that somebody deletes messages.
///
/// A worker that moves its acknowledgment back takes it too, because it needs messages that
/// could be deleted otherwise.
pub const LOCK: &str = "retention.lock";
/// The default for [`Policy::age_seconds`]: one day.
pub const DEFAULT_AGE_SECONDS: u64 = 86_400;
/// How long the background retention leaves a handled message at least: one hour.
///
/// It does not apply if the queue is nearly full, and it does not apply to [`cleanup`].
pub const MIN_AGE_SECONDS: u64 = 3_600;

// Percentages of the capture quota.
/// Usage at which handled messages younger than the age limit go too.
const HIGH: u64 = 50;
/// Usage at which that stops.
const LOW: u64 = 40;
/// Above this even [`MIN_AGE_SECONDS`] yields: a stopped capture loses more
/// than the history of handled messages is worth.
const EMERGENCY: u64 = 85;
/// Handled history kept on top of messages that cannot be deleted.
const MARGIN: u64 = 10;
/// The raised low mark never exceeds this, leaving room below `EMERGENCY`.
const MAX_LOW: u64 = 75;

/// How long one deletion may hold the write lock before its batch shrinks.
const TARGET_HOLD: Duration = Duration::from_millis(25);
/// A hold this long ends the pass and delays the next one.
const SLOW_HOLD: Duration = Duration::from_millis(100);
const FIRST_BATCH: usize = 32;
const MAX_BATCH: usize = 256;
/// Pause between batches, at least this and at least four times the last hold.
const BATCH_PAUSE: Duration = Duration::from_millis(25);
/// WAL pages (64 MiB) that may wait for a checkpoint before deletion pauses,
/// for example because another connection keeps an old snapshot open.
const MAX_PENDING_FRAMES: u32 = 16_384;

const PASS_DELETES: usize = 2_048;
const PASS_EXAMINES: usize = 16_384;
/// A pass holds [`LOCK`], for which `cleanup` and a rewind wait 30 seconds. The
/// search may use half of it, so that some deletion always follows.
const PASS_TIME: Duration = Duration::from_secs(10);
const WINDOW: usize = 1_024;
/// How long a pass retries for a moment when it may write.
const PASS_PATIENCE: Duration = Duration::from_secs(2);
/// Near the quota, how long capture may go without a commit before this
/// connection restarts a checkpointed WAL itself. Capture that stopped at its
/// quota would otherwise never commit again.
const RESTART_PATIENCE: Duration = Duration::from_secs(1);
const BUSY_INTERVAL: Duration = Duration::from_secs(1);
const IDLE_INTERVAL: Duration = Duration::from_secs(10);
const FIRST_BACKOFF: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const EMERGENCY_BACKOFF: Duration = Duration::from_secs(5);
const WARN_INTERVAL: Duration = Duration::from_secs(600);
const LOG_INTERVAL: Duration = Duration::from_secs(600);
/// A retention thread that died is replaced at most this often.
const REVIVE_INTERVAL: Duration = Duration::from_secs(60);
/// A listener silent for this long may be stuck in a commit.
const CAPTURE_STALLED: Duration = Duration::from_secs(15);
/// Near the quota, how long to spare a silent listener. Its inserts are
/// repeated, so a wait for the write lock does not stop it.
const CAPTURE_GAVE_UP: Duration = Duration::from_secs(60);

fn unix_now() -> Result<u64> {
	Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// Deletes by primary key in short, adaptively sized transactions.
pub(crate) struct Deleter {
	pub(crate) writer: Writer,
	batch: usize,
	longest: Duration,
}

impl Deleter {
	fn open(root: &Path) -> Result<Self> {
		Ok(Self {
			writer: Writer::open(root)?,
			batch: FIRST_BATCH,
			longest: Duration::ZERO,
		})
	}

	/// Delete a prefix of `sequences`, at least one, in one transaction.
	fn delete(&mut self, sequences: &[u64]) -> Result<Attempt<usize>> {
		let batch = &sequences[..self.batch.min(sequences.len())];
		{
			// Deleting visits every page of a message. Reading them first keeps
			// that disk I/O out of the write lock.
			let mut read = self
				.writer
				.db
				.prepare_cached("SELECT payload FROM messages WHERE sequence = ?1")?;
			for &sequence in batch {
				let mut rows = read.query([i64::try_from(sequence)?])?;
				while let Some(row) = rows.next()? {
					row.get_ref(0)?;
				}
			}
		}
		let attempt = self.writer.attempt(|tx, started| {
			let mut done = 0;
			let mut delete = tx.prepare_cached("DELETE FROM messages WHERE sequence = ?1")?;
			for &sequence in batch {
				delete.execute([i64::try_from(sequence)?])?;
				done += 1;
				if started.elapsed() >= TARGET_HOLD {
					break;
				}
			}
			Ok(done)
		})?;
		if let Attempt::Done(done, hold) = &attempt {
			self.resize(*done, *hold);
		}
		Ok(attempt)
	}

	fn resize(&mut self, done: usize, hold: Duration) {
		self.longest = self.longest.max(hold);
		if hold >= SLOW_HOLD {
			self.batch = 1;
		} else if hold > TARGET_HOLD {
			self.batch = (self.batch / 2).max(1);
		} else if hold < TARGET_HOLD / 2 && done == self.batch {
			self.batch = (self.batch * 2).min(MAX_BATCH);
		}
	}
}

/// Takes [`LOCK`], waiting for a running retention pass to finish.
///
/// The lock lasts until the returned file is dropped.
///
/// # Errors
/// Returns an error if another command keeps the lock.
pub fn exclude(root: &Path) -> Result<fs::File> {
	storage::lock_waiting(root, LOCK, Duration::from_secs(30))
		.context("another cleanup is running, or the retention lock is unavailable")
}

struct Row {
	sequence: u64,
	captured_at: i64,
	bytes: u64,
}

fn rows(db: &Connection, after: u64, through: u64, limit: usize) -> Result<Vec<Row>> {
	Ok(db
		.prepare_cached(
			"SELECT sequence, captured_at, length(payload) FROM messages
			WHERE sequence > ?1 AND sequence <= ?2 ORDER BY sequence LIMIT ?3",
		)?
		.query_map(
			[
				i64::try_from(after)?,
				i64::try_from(through)?,
				i64::try_from(limit)?,
			],
			|r| {
				Ok(Row {
					sequence: r.get::<_, i64>(0)?.unsigned_abs(),
					captured_at: r.get(1)?,
					bytes: r.get::<_, i64>(2)?.unsigned_abs(),
				})
			},
		)?
		.collect::<rusqlite::Result<_>>()?)
}

/// What a [`cleanup`] should delete.
#[derive(Debug)]
pub struct Cleanup {
	/// Only messages that were received at least this long ago.
	pub older_than_seconds: u64,
	/// The largest number of messages to delete.
	pub limit: usize,
	/// Whether to delete. If it is `false`, `cleanup` only reports what it would do.
	pub apply: bool,
	/// Also delete held messages. They can then never be used.
	pub discard_held: bool,
}

/// What a [`cleanup`] found and did.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CleanupReport {
	/// Handled messages old enough to delete, up to the limit.
	pub eligible: u64,
	/// All messages that are held, whatever their age.
	pub held: u64,
	/// Acknowledged messages without a recorded outcome. They are kept.
	pub untracked: u64,
	/// Held messages that were selected because of [`Cleanup::discard_held`].
	pub held_selected: u64,
	/// How many messages were deleted. 0 without [`Cleanup::apply`].
	pub deleted: u64,
	/// Whether deleting was asked for, as in [`Cleanup::apply`].
	pub applied: bool,
	/// `available`, `missing` or `unreadable`. Nothing is eligible without it.
	pub ledger: &'static str,
}

/// Selects messages that can go and deletes them if [`Cleanup::apply`] says so.
///
/// It also works on a queue in the earlier format. It keeps the messages that a running replay
/// still needs.
///
/// # Errors
/// Returns an error if the queue cannot be read, if the ledger or the acknowledgment belongs to
/// another queue, or if a deletion fails.
pub fn cleanup(root: &Path, options: &Cleanup) -> Result<CleanupReport> {
	let _exclusive = options.apply.then(|| exclude(root)).transpose()?;
	let ack = storage::ack(root)?;
	let reader = Reader::open(root)?;
	let (mut ledger, state) = match Ledger::open_existing(root) {
		Ok(Some(ledger)) => (ledger, "available"),
		Ok(None) => (Ledger::empty()?, "missing"),
		Err(error) => {
			eprintln!(
				"warning: outcomes.sqlite cannot be read, so no message can be deleted: {error:#}"
			);
			(Ledger::empty()?, "unreadable")
		}
	};
	let cutoff = unix_now()?.checked_sub(options.older_than_seconds);
	ledger.check_queue(&reader, ack)?;
	let mut through = ack;
	if let Some(kept) = reservation::kept_from(root)?
		&& kept <= ack
	{
		eprintln!(
			"A running replay still needs the messages from sequence {kept} on, so they are kept"
		);
		through = kept - 1;
	}
	let mut selection = Selection {
		limit: options.limit,
		discard_held: options.discard_held,
		eligible: Vec::new(),
		held: Vec::new(),
	};
	let untracked = match &reader {
		Reader::Sqlite(db) => {
			let mut after = 0;
			while let Some(cutoff) = cutoff
				&& !selection.full()
			{
				let rows = rows(db, after, through, WINDOW)?;
				let Some(last) = rows.last() else { break };
				after = last.sequence;
				let window = ledger.window(rows[0].sequence..=after)?;
				for row in rows {
					if u64::try_from(row.captured_at).map_or(true, |at| at <= cutoff) {
						selection.add(row.sequence, window.standing(row.sequence));
					}
				}
			}
			match reader.oldest()? {
				Some(oldest) => ledger.unrecorded(oldest.sequence..=ack)?,
				None => 0,
			}
		}
		Reader::Legacy(_) => {
			let now = SystemTime::now();
			let mut unrecorded = 0;
			for (sequence, path) in storage::records(root)? {
				if sequence > ack {
					break;
				}
				let standing = ledger.window(sequence..=sequence)?.standing(sequence);
				unrecorded += u64::from(standing == Standing::Untracked);
				if sequence <= through
					&& storage::old_enough(
						&path,
						Duration::from_secs(options.older_than_seconds),
						now,
					)? {
					selection.add(sequence, standing);
				}
			}
			unrecorded
		}
	};
	let mut report = CleanupReport {
		eligible: selection.eligible.len() as u64,
		held: ledger.totals()?.held,
		untracked,
		held_selected: selection.held.len() as u64,
		deleted: 0,
		applied: options.apply,
		ledger: state,
	};
	if options.apply {
		// Discarding starts in the ledger: an interruption then leaves ordinary
		// deletable messages instead of held rows without a message.
		ledger.release(&selection.held)?;
		let mut sequences = selection.eligible;
		sequences.extend(selection.held);
		sequences.sort_unstable();
		report.deleted = match reader {
			Reader::Sqlite(_) => delete_all(root, &sequences)?,
			Reader::Legacy(_) => delete_files(root, &sequences)?,
		};
	}
	Ok(report)
}

struct Selection {
	limit: usize,
	discard_held: bool,
	eligible: Vec<u64>,
	held: Vec<u64>,
}

impl Selection {
	fn full(&self) -> bool {
		self.eligible.len() + self.held.len() >= self.limit
	}
	fn add(&mut self, sequence: u64, standing: Standing) {
		if self.full() {
			return;
		}
		match standing {
			Standing::Disposable => self.eligible.push(sequence),
			Standing::Held if self.discard_held => self.held.push(sequence),
			Standing::Held | Standing::Untracked => {}
		}
	}
}

/// How long an explicit cleanup keeps retrying for the write lock.
const CLEANUP_PATIENCE: Duration = Duration::from_secs(60);
const CLEANUP_RESTART_PATIENCE: Duration = Duration::from_secs(5);

fn delete_all(root: &Path, mut sequences: &[u64]) -> Result<u64> {
	let mut batches = Deleter::open(root)?;
	batches.writer.restart_after(Some(CLEANUP_RESTART_PATIENCE));
	let mut deleted = 0;
	let mut waiting = Instant::now();
	while !sequences.is_empty() {
		let pause = match batches
			.delete(sequences)
			.with_context(|| format!("cleanup stopped after {deleted} deletions"))?
		{
			Attempt::Done(done, hold) => {
				deleted += done as u64;
				sequences = &sequences[done..];
				waiting = Instant::now();
				hold * 4
			}
			Attempt::NotNow if waiting.elapsed() < CLEANUP_PATIENCE => Duration::from_millis(20),
			Attempt::NotNow => bail!(
				"cleanup stopped after {deleted} deletions: capture kept the queue busy; run it again"
			),
		};
		std::thread::sleep(pause);
	}
	batches.writer.checkpoint()?;
	Ok(deleted)
}

fn delete_files(root: &Path, sequences: &[u64]) -> Result<u64> {
	for sequence in sequences {
		fs::remove_file(root.join("queue").join(format!("{sequence:020}.json")))?;
	}
	storage::sync_dir(&root.join("queue"))?;
	Ok(sequences.len() as u64)
}

/// How long and how full the background [`Retention`] lets the queue get.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
	/// Handled messages older than this are deleted, in seconds. At least [`MIN_AGE_SECONDS`]
	/// applies.
	pub age_seconds: u64,
	/// The quota of the queue in bytes, as in [`Config::queue_bytes`](crate::Config::queue_bytes).
	///
	/// It should be the value that the listener uses. If the listener reports a smaller one, that
	/// one applies.
	pub quota_bytes: u64,
}

/// The quota that applies to a worker with this setting, and the one that the listener
/// reports, if any.
///
/// The smaller of the two applies.
#[must_use]
pub fn effective_quota(root: &Path, configured: u64) -> (u64, Option<u64>) {
	let reported = storage::load::<serde_json::Value>(&root.join("listener.json"))
		.ok()
		.and_then(|status| status["queue_bytes"].as_u64())
		.filter(|&bytes| bytes > 0);
	(
		reported.map_or(configured, |bytes| bytes.min(configured)),
		reported,
	)
}

/// What one pass found and may delete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pressure {
	bytes: u64,
	quota: u64,
	held: u64,
	untracked: u64,
	unacknowledged: u64,
}

impl Pressure {
	fn percent(&self, percent: u64) -> u64 {
		self.quota / 100 * percent
	}
	/// Bytes no deletion may touch.
	fn protected(&self) -> u64 {
		self.held
			.saturating_add(self.untracked)
			.saturating_add(self.unacknowledged)
	}
	/// Where draining stops and starts. Protected bytes raise both marks:
	/// deleting all handled history could not reach the normal ones.
	fn marks(&self) -> (u64, u64) {
		let low = self
			.protected()
			.saturating_add(self.percent(MARGIN))
			.min(self.percent(MAX_LOW))
			.max(self.percent(LOW));
		(low, low + self.percent(HIGH - LOW))
	}
	fn emergency(&self) -> bool {
		self.bytes > self.percent(EMERGENCY)
	}
	/// Retention alone can no longer reach its low mark.
	fn stuck(&self) -> bool {
		self.protected() > self.percent(LOW)
	}
}

/// What to do after a [`Pass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
	/// Nothing more to delete for now.
	Idle,
	/// The pass used its whole work allowance.
	More,
	/// The write lock was held too long; try again later.
	Slow,
	/// The pass did nothing on purpose. The text says why, for example that a cleanup is running.
	Skipped(&'static str),
}

/// What one [`Retention::pass`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pass {
	/// How many messages it deleted.
	pub deleted: u64,
	/// Whether and when to call it again.
	pub next: Next,
	/// Whether the queue is so full that messages from the last hour can go too.
	pub emergency: bool,
}

impl Pass {
	fn skipped(reason: &'static str) -> Self {
		Self {
			deleted: 0,
			next: Next::Skipped(reason),
			emergency: false,
		}
	}
}

/// Messages one pass will delete, in sequence order.
#[derive(Default)]
struct Chosen {
	sequences: Vec<u64>,
	/// The work allowance ended the search before the limits did.
	more: bool,
	/// Deleting them reaches the low mark, if draining.
	drained: bool,
	/// The new [`Retention::cursor`] and [`Retention::postponed`] once they are
	/// deleted.
	cursor: u64,
	postponed: Option<(u64, u64)>,
}

/// Deletes handled messages again and again, a limited number at a time.
///
/// A worker makes one with [`sharing`](Self::sharing) and starts it with [`spawn`](Self::spawn).
/// A program that wants to control the times itself calls [`pass`](Self::pass) instead.
pub struct Retention {
	root: PathBuf,
	policy: Policy,
	/// Opened by the first pass, so a spool that cannot be opened is retried.
	connections: Connections,
	longest: Duration,
	/// Every older sequence was examined and is held, untracked or gone.
	cursor: u64,
	/// Held and untracked message counts at the last pass. When one falls,
	/// messages behind the cursor may have become deletable.
	kept: (u64, u64),
	/// The first message behind the cursor that was stamped in the future, and
	/// the earliest such stamp. The search returns to that message once that
	/// stamp is old enough, and then finds every other one again.
	postponed: Option<(u64, u64)>,
	draining: bool,
	/// The capture quota in effect, as last logged.
	quota: Option<u64>,
	warned: Option<Instant>,
	warned_capture: Option<Instant>,
	max_pending_frames: u32,
	pass_time: Duration,
}

impl std::fmt::Debug for Retention {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Retention")
			.field("root", &self.root)
			.field("cursor", &self.cursor)
			.field("kept", &self.kept)
			.finish_non_exhaustive()
	}
}

impl Retention {
	/// Prepares the retention for a spool, with connections of its own.
	///
	/// Nothing is opened or deleted yet.
	#[must_use]
	pub fn new(root: &Path, policy: Policy) -> Self {
		Self::sharing(&Connections::new(root), policy)
	}

	/// Like [`new`](Self::new), for a process that also uses the queue in other ways.
	///
	/// Its connections then close together with the others of the process.
	#[must_use]
	pub fn sharing(connections: &Connections, policy: Policy) -> Self {
		Self {
			root: connections.root().to_owned(),
			policy,
			connections: connections.clone(),
			longest: Duration::ZERO,
			cursor: 0,
			kept: (0, 0),
			postponed: None,
			draining: false,
			quota: None,
			warned: None,
			warned_capture: None,
			max_pending_frames: MAX_PENDING_FRAMES,
			pass_time: PASS_TIME,
		}
	}

	/// The longest this connection has held the spool's write lock.
	#[must_use]
	pub fn longest_hold(&self) -> Duration {
		self.longest
	}

	/// Deletes a limited number of handled messages.
	///
	/// It checks `stop` between its steps and ends early when that returns `true`. [`Pass::next`]
	/// says whether there is more to do.
	///
	/// # Errors
	/// Returns an error if the spool or ledger cannot be read or written.
	pub fn pass(&mut self, stop: &dyn Fn() -> bool) -> Result<Pass> {
		let connections = self.connections.clone();
		let pass = self.locked_pass(&|| stop() || connections.closing());
		if let Err(error) = &pass {
			// The next pass reopens its connections.
			connections.release()?;
			connections.end_if_refused_for_good(error);
		}
		let stuck = connections
			.retention()
			.as_ref()
			.is_some_and(|(_, deleter)| deleter.writer.stuck());
		if stuck {
			connections.release()?;
		}
		pass
	}

	fn locked_pass(&mut self, stop: &dyn Fn() -> bool) -> Result<Pass> {
		let _exclusive = match storage::lock(&self.root, LOCK) {
			Ok(file) => file,
			Err(error) if storage::contended(&error) => {
				return Ok(Pass::skipped("a cleanup is running"));
			}
			Err(error) => return Err(error),
		};
		let connections = self.connections.clone();
		let mut open = connections.retention();
		let (mut ledger, mut deleter) = if let Some(open) = open.take() {
			open
		} else {
			let Some(ledger) = Ledger::open_existing(&self.root)? else {
				return Ok(Pass::skipped("no outcome is recorded yet"));
			};
			ensure!(
				storage::is_file(&self.root.join("queue.sqlite"))?,
				"automatic retention requires a SQLite queue"
			);
			(ledger, Deleter::open(&self.root)?)
		};
		let pass = self.run(&mut ledger, &mut deleter, stop);
		self.longest = self.longest.max(deleter.longest);
		let pass = pass?;
		*open = Some((ledger, deleter));
		Ok(pass)
	}

	fn run(
		&mut self,
		ledger: &mut Ledger,
		batches: &mut Deleter,
		stop: &dyn Fn() -> bool,
	) -> Result<Pass> {
		let started = Instant::now();
		let deadline = started + self.pass_time;
		let ack = storage::ack(&self.root)?;
		ledger.check(&batches.writer.db, ack)?;
		let pressure = self.measure(ledger, batches, ack)?;
		let emergency = pressure.emergency();
		let stopped = if emergency {
			CAPTURE_GAVE_UP
		} else {
			CAPTURE_STOPPED
		};
		match Capture::read(&self.root) {
			Capture::Updated(age) if (CAPTURE_STALLED..stopped).contains(&age) => {
				return Ok(Pass::skipped("capture may be waiting for storage"));
			}
			Capture::Unknown if !emergency => {
				return Ok(Pass::skipped("listener.json cannot be examined"));
			}
			_ => {}
		}
		batches
			.writer
			.restart_after(emergency.then_some(RESTART_PATIENCE));
		if !emergency && batches.writer.pending_frames()? > self.max_pending_frames {
			batches.writer.checkpoint()?;
			if batches.writer.pending_frames()? > self.max_pending_frames {
				return Ok(Pass::skipped(
					"a long read keeps the queue's WAL from shrinking",
				));
			}
		}
		let through = match reservation::kept_from(&self.root)? {
			Some(kept) if !emergency => ack.min(kept.saturating_sub(1)),
			_ => ack,
		};
		let Chosen {
			sequences,
			more,
			drained,
			cursor,
			postponed,
		} = self.select(&pressure, ledger, batches, through, &|| {
			stop() || Instant::now() >= started + self.pass_time / 2
		})?;
		let mut left = sequences.as_slice();
		let mut next = if more { Next::More } else { Next::Idle };
		let mut waiting = Instant::now();
		let mut attempted = false;
		while !left.is_empty() && !stop() {
			if attempted && Instant::now() >= deadline {
				next = Next::More;
				break;
			}
			attempted = true;
			match batches.delete(left)? {
				Attempt::Done(done, hold) => {
					left = &left[done..];
					if hold >= SLOW_HOLD {
						next = Next::Slow;
						break;
					}
					if !left.is_empty() {
						std::thread::sleep(BATCH_PAUSE.max(hold * 4));
					}
					waiting = Instant::now();
				}
				Attempt::NotNow if waiting.elapsed() < PASS_PATIENCE => {
					std::thread::sleep(Duration::from_millis(20));
				}
				Attempt::NotNow => {
					next = Next::More;
					break;
				}
			}
		}
		// Only now: after an error above, the next pass searches the same
		// messages again. Those already deleted are simply gone.
		self.cursor = left.first().map_or(cursor, |first| first - 1);
		self.postponed = postponed;
		if left.is_empty() && drained {
			// The low mark was reached as measured at the start. Waiting for a
			// later measurement would see new captures and never stop draining.
			self.draining = false;
		}
		let deleted = (sequences.len() - left.len()) as u64;
		if deleted > 0 {
			batches.writer.checkpoint()?;
		}
		Ok(Pass {
			deleted,
			next,
			emergency,
		})
	}

	/// Read usage from counters and indexes only, and update the drain state.
	fn measure(&mut self, ledger: &Ledger, batches: &Deleter, ack: u64) -> Result<Pressure> {
		let db = &batches.writer.db;
		let (messages, bytes) = spool::counters(db)?;
		let oldest = spool::edge(db, "ASC")?.map_or(0, |edge| edge.sequence);
		let newest = spool::edge(db, "DESC")?.map_or(0, |edge| edge.sequence);
		let totals = ledger.totals()?;
		// Sequences are assigned without holes and these are never deleted, so
		// their number is exact. Their size is the average message's.
		let untracked = if oldest == 0 {
			0
		} else {
			ledger.unrecorded(oldest..=ack)?
		};
		let average = bytes / messages.max(1);
		let pressure = Pressure {
			bytes,
			quota: self.quota(),
			held: totals.held_bytes,
			untracked: untracked.saturating_mul(average),
			unacknowledged: newest.saturating_sub(ack).saturating_mul(average),
		};
		let kept = (totals.held, untracked);
		if kept.0 < self.kept.0 || kept.1 < self.kept.1 {
			self.cursor = 0;
			self.postponed = None;
		}
		self.kept = kept;
		let (low, high) = pressure.marks();
		self.draining = bytes > high || (self.draining && bytes > low);
		self.warn_if_capture_stopped(bytes, high, pressure.quota);
		if pressure.stuck() && self.warned.is_none_or(|at| at.elapsed() >= WARN_INTERVAL) {
			self.warned = Some(Instant::now());
			eprintln!(
				"warning: the EDDN spool uses {bytes} of {} bytes, and capture stops when it is full. \
				These messages cannot be deleted automatically: {} held ones with {} bytes, {untracked} \
				without a recorded outcome with about {} bytes, and those that are not merged yet with \
				about {} bytes. {}{}",
				pressure.quota,
				totals.held,
				pressure.held,
				pressure.untracked,
				pressure.unacknowledged,
				if untracked > 0 {
					"Run `eddington galaxy replay --include-projected --apply` for those without a recorded outcome. "
				} else {
					""
				},
				if totals.held > 0 {
					"Replay the held ones, or give them up with `eddington galaxy cleanup --discard-held --apply`"
				} else {
					""
				}
			);
		}
		Ok(pressure)
	}

	/// The smaller of the configured quota and the one capture reports, if it
	/// reports one. Logged at the start and whenever it changes.
	fn quota(&mut self) -> u64 {
		let configured = self.policy.quota_bytes;
		let (quota, reported) = effective_quota(&self.root, configured);
		if self.quota != Some(quota) {
			self.quota = Some(quota);
			eprintln!(
				"Spool retention: handled messages are deleted after {} seconds, or earlier when the \
				spool has more than {} bytes, until it is down to {} bytes. Its quota is {quota} bytes",
				self.policy.age_seconds,
				quota / 100 * HIGH,
				quota / 100 * LOW
			);
			if let Some(reported) = reported.filter(|&bytes| bytes != configured) {
				eprintln!(
					"warning: the quota of the spool is {configured} bytes here and {reported} bytes for capture; the smaller one applies. `worker --queue-bytes` and `listen --queue-bytes` should be the same"
				);
			}
		}
		quota
	}

	/// Capture stops at its own quota. If that is smaller than the one
	/// configured here, usage never reaches the mark that would free space.
	fn warn_if_capture_stopped(&mut self, bytes: u64, high: u64, quota: u64) {
		let Capture::Updated(age) = Capture::read(&self.root) else {
			return;
		};
		if age >= CAPTURE_GAVE_UP
			&& bytes <= high
			&& self
				.warned_capture
				.is_none_or(|at| at.elapsed() >= WARN_INTERVAL)
		{
			self.warned_capture = Some(Instant::now());
			eprintln!(
				"warning: capture has not updated listener.json for {} seconds, and the spool uses {bytes} \
				of {quota} bytes. Check that capture runs. If it stopped because the spool was full, \
				`worker --queue-bytes` is larger than `listen --queue-bytes`; give both the same value",
				age.as_secs()
			);
		}
	}

	/// Find deletable messages within the pass's work allowance.
	fn select(
		&self,
		pressure: &Pressure,
		ledger: &mut Ledger,
		batches: &Deleter,
		through: u64,
		stop: &dyn Fn() -> bool,
	) -> Result<Chosen> {
		let db = &batches.writer.db;
		let now = unix_now()?;
		let aged = now.saturating_sub(self.policy.age_seconds.max(MIN_AGE_SECONDS));
		let recent = if pressure.emergency() {
			now
		} else {
			now - MIN_AGE_SECONDS.min(now)
		};
		// Bytes to free among messages younger than the age limit.
		let mut excess = if self.draining {
			pressure.bytes.saturating_sub(pressure.marks().0)
		} else {
			0
		};
		let mut chosen = Chosen {
			cursor: self.cursor,
			postponed: self.postponed,
			..Chosen::default()
		};
		if let Some((sequence, at)) = chosen.postponed
			&& (pressure.emergency() || at <= aged)
		{
			chosen.cursor = chosen.cursor.min(sequence - 1);
			chosen.postponed = None;
		}
		let mut examined = 0;
		while examined == 0 || (examined < PASS_EXAMINES && !stop()) {
			let rows = rows(db, chosen.cursor, through, WINDOW)?;
			let Some(last) = rows.last() else {
				chosen.drained = excess == 0;
				return Ok(chosen);
			};
			examined += rows.len();
			let window = ledger.window(rows[0].sequence..=last.sequence)?;
			for row in rows {
				// A stamp from the future is a past clock error: such a message
				// counts as just captured and must not end the search.
				let future = u64::try_from(row.captured_at).is_ok_and(|at| at > now);
				let at = u64::try_from(row.captured_at).unwrap_or(0).min(now);
				let wanted = at <= aged || (excess > 0 && at <= recent);
				if !wanted && !future {
					chosen.drained = excess == 0;
					return Ok(chosen);
				}
				chosen.cursor = row.sequence;
				if window.standing(row.sequence) != Standing::Disposable {
					continue;
				}
				if wanted {
					excess = excess.saturating_sub(row.bytes);
					chosen.sequences.push(row.sequence);
					if chosen.sequences.len() == PASS_DELETES {
						chosen.more = true;
						return Ok(chosen);
					}
				} else {
					let at = row.captured_at.unsigned_abs();
					let first = chosen.postponed.get_or_insert((row.sequence, at));
					first.1 = first.1.min(at);
				}
			}
		}
		chosen.more = true;
		Ok(chosen)
	}

	/// Run passes on a background thread until the handle is dropped. Failures
	/// are logged and retried; they never reach the caller.
	///
	/// # Errors
	/// Returns an error if the thread cannot be started.
	pub fn spawn(mut self) -> Result<Running> {
		let (connections, policy) = (self.connections.clone(), self.policy);
		let signal = Arc::new((Mutex::new(false), Condvar::new()));
		let shared = Arc::clone(&signal);
		let thread = std::thread::Builder::new()
			.name("eddn-retention".into())
			.spawn(move || {
				let (stopped, wake) = &*shared;
				let stop = || *stopped.lock().unwrap_or_else(PoisonError::into_inner);
				let mut schedule = Schedule::default();
				loop {
					let pass = self.pass(&stop);
					if let Some(line) = schedule.report(&pass, Instant::now()) {
						eprintln!("{line}");
					}
					let delay = schedule.next(&pass, self.longest_hold());
					let guard = stopped.lock().unwrap_or_else(PoisonError::into_inner);
					let (guard, _) = wake
						.wait_timeout_while(guard, delay, |stopped| !*stopped)
						.unwrap_or_else(PoisonError::into_inner);
					if *guard {
						return;
					}
				}
			})
			.context("start retention thread")?;
		Ok(Running {
			connections,
			policy,
			started: Instant::now(),
			signal,
			thread: Some(thread),
		})
	}
}

/// Spacing between passes and what they log.
#[derive(Default)]
struct Schedule {
	backoff: Option<Duration>,
	/// When passes stopped deleting, and when that was last logged.
	trouble: Option<(Instant, Option<Instant>)>,
	deleted: u64,
	logged: Option<Instant>,
}

impl Schedule {
	/// What to log about passes that did not run: an error at once, a reason
	/// for skipping once it has lasted, and either again while it continues.
	fn report(&mut self, pass: &Result<Pass>, now: Instant) -> Option<String> {
		let reason = match pass {
			Err(error) => format!("{error:#}"),
			Ok(Pass {
				next: Next::Skipped(reason),
				..
			}) => (*reason).to_owned(),
			// A long search over kept messages is normal, a lasting one is not.
			Ok(Pass {
				deleted: 0,
				next: Next::More,
				..
			}) => "every attempt ended before it deleted a message".to_owned(),
			Ok(_) => {
				let (_, logged) = self.trouble.take()?;
				return logged.map(|_| "Spool retention works again".into());
			}
		};
		let (since, logged) = self.trouble.get_or_insert((now, None));
		let due = match logged {
			Some(at) => now.duration_since(*at) >= LOG_INTERVAL,
			None => pass.is_err() || now.duration_since(*since) >= LOG_INTERVAL,
		};
		due.then(|| {
			*logged = Some(now);
			format!(
				"warning: spool retention has deleted nothing for {} seconds and will try again: {reason}",
				now.duration_since(*since).as_secs()
			)
		})
	}

	fn next(&mut self, pass: &Result<Pass>, longest: Duration) -> Duration {
		self.deleted += pass.as_ref().map_or(0, |pass| pass.deleted);
		if self.deleted > 0 && self.logged.is_none_or(|at| at.elapsed() >= LOG_INTERVAL) {
			eprintln!(
				"Spool retention: deleted {} handled messages; it blocked the queue for at most {} ms at a time",
				self.deleted,
				longest.as_millis()
			);
			self.deleted = 0;
			self.logged = Some(Instant::now());
		}
		let delay = match pass.as_ref().map(|pass| pass.next) {
			Ok(Next::Idle | Next::Skipped(_)) => IDLE_INTERVAL,
			Ok(Next::More) => BUSY_INTERVAL,
			Ok(Next::Slow) | Err(_) => {
				// Near the quota, waiting longer would stop capture instead.
				let limit = if pass.as_ref().is_ok_and(|pass| pass.emergency) {
					EMERGENCY_BACKOFF
				} else {
					MAX_BACKOFF
				};
				let delay = self
					.backoff
					.map_or(FIRST_BACKOFF, |previous| previous * 2)
					.min(limit);
				self.backoff = Some(delay);
				return delay;
			}
		};
		self.backoff = None;
		delay
	}
}

/// A running retention thread. Dropping it stops the thread after its current
/// transaction or checkpoint.
pub struct Running {
	connections: Connections,
	policy: Policy,
	started: Instant,
	signal: Arc<(Mutex<bool>, Condvar)>,
	thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Running {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Running")
			.field("started", &self.started)
			.finish_non_exhaustive()
	}
}

impl Running {
	/// Replace the thread if it died.
	///
	/// # Errors
	/// Returns an error if a new thread cannot be started.
	pub fn revive(&mut self) -> Result<()> {
		let dead = self
			.thread
			.as_ref()
			.is_none_or(std::thread::JoinHandle::is_finished);
		if dead && self.started.elapsed() >= REVIVE_INTERVAL {
			eprintln!(
				"warning: the thread that deletes handled messages from the spool ended unexpectedly; starting another"
			);
			*self = Retention::sharing(&self.connections, self.policy).spawn()?;
		}
		Ok(())
	}
}

impl Drop for Running {
	fn drop(&mut self) {
		*self.signal.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
		self.signal.1.notify_all();
		if self.connections.has_failed() {
			// The thread may be stuck, and only the exit of this process lets
			// capture write again.
			return;
		}
		if let Some(thread) = self.thread.take()
			&& thread.join().is_err()
		{
			eprintln!(
				"warning: the thread that deletes handled messages from the spool failed with an internal error"
			);
		}
	}
}

#[cfg(test)]
mod tests;
