use super::*;
use crate::{
	outcomes::{Classification, Entry, tests::entry},
	reservation::Reservation,
	spool::{Queue, QueueSummary, Record, initialize},
};
use serde_json::json;

const HOUR: u64 = 3_600;
const DAY: u64 = 86_400;

fn ago(seconds: u64) -> SystemTime {
	SystemTime::now() - Duration::from_secs(seconds)
}

/// One message of exactly `bytes` payload bytes.
fn record(bytes: usize, at: SystemTime) -> Record {
	let empty = Record::encode(&json!({"p":""}), at).unwrap().payload_len();
	Record::encode(&json!({"p":"x".repeat(bytes - empty)}), at).unwrap()
}

fn ack(root: &Path, sequence: u64) {
	storage::atomic(&root.join("ack.json"), &sequence).unwrap();
}

struct Spool {
	dir: tempfile::TempDir,
	queue: Queue,
	ledger: Ledger,
}

impl Spool {
	fn new(quota: u64) -> Self {
		let dir = tempfile::tempdir().unwrap();
		initialize(dir.path()).unwrap();
		Self {
			queue: Queue::open(dir.path(), quota, 0).unwrap(),
			ledger: Ledger::open(dir.path()).unwrap(),
			dir,
		}
	}
	fn root(&self) -> &Path {
		self.dir.path()
	}
	/// Capture one message and, like a worker, record its outcome and ACK it.
	/// `None` leaves it untracked, as an older worker would.
	fn add(&mut self, bytes: usize, age: u64, outcome: Option<Classification>) -> u64 {
		let sequence = self.queue.push_batch(&[record(bytes, ago(age))]).unwrap();
		if let Some(outcome) = outcome {
			let mut entry = entry(sequence, outcome);
			entry.bytes = bytes as u64;
			entry.checksum = self.checksum(sequence);
			self.ledger.commit(&[entry]).unwrap();
		}
		ack(self.root(), sequence);
		sequence
	}
	/// [`Self::add`] for several applied messages with one sync of each file.
	fn add_batch(&mut self, count: usize, bytes: usize, age: u64) {
		let records: Vec<_> = (0..count).map(|_| record(bytes, ago(age))).collect();
		let first = self.queue.push_batch(&records).unwrap();
		let entries: Vec<_> = (first..)
			.zip(&records)
			.map(|(sequence, record)| {
				let mut entry = entry(sequence, Classification::Applied);
				entry.bytes = bytes as u64;
				entry.checksum = *record.checksum();
				entry
			})
			.collect();
		self.ledger.commit(&entries).unwrap();
		ack(self.root(), first + count as u64 - 1);
	}
	fn checksum(&self, sequence: u64) -> [u8; 32] {
		let message = Reader::open(self.root()).unwrap().message(sequence);
		message.unwrap().unwrap().checksum
	}
	fn left(&self) -> Vec<u64> {
		let reader = Reader::open(self.root()).unwrap();
		let messages = reader.page(1, u64::from(u32::MAX), 100_000, usize::MAX);
		messages.unwrap().iter().map(|m| m.sequence).collect()
	}
	fn usage(&self) -> u64 {
		let Reader::Sqlite(db) = Reader::open(self.root()).unwrap() else {
			unreachable!()
		};
		spool::counters(&db).unwrap().1
	}
	fn retention(&self, quota_bytes: u64) -> Retention {
		Retention::new(
			self.root(),
			Policy {
				age_seconds: DAY,
				quota_bytes,
			},
		)
	}
	fn cleanup(&self, limit: usize, discard_held: bool) -> CleanupReport {
		let options = Cleanup {
			older_than_seconds: HOUR,
			limit,
			apply: true,
			discard_held,
		};
		cleanup(self.root(), &options).unwrap()
	}
}

fn settle(retention: &mut Retention) -> u64 {
	let mut deleted = 0;
	loop {
		let pass = retention.pass(&|| false).unwrap();
		deleted += pass.deleted;
		if pass.next == Next::Idle {
			return deleted;
		}
		assert_ne!(
			std::mem::discriminant(&pass.next),
			std::mem::discriminant(&Next::Skipped(""))
		);
	}
}

#[test]
fn only_handled_messages_are_deleted_at_every_pressure() {
	// Percent of the quota in use before retention, and what goes besides the
	// handled messages older than a day: 1 and 2.
	for (usage, gone) in [
		(20, vec![1, 2]),
		(60, vec![1, 2, 10]),
		(90, vec![1, 2, 10, 11]),
		(400, vec![1, 2, 10, 11]),
	] {
		let mut spool = Spool::new(u64::MAX);
		spool.add(1_000, 2 * DAY, Some(Classification::Applied));
		spool.add(1_000, 2 * DAY, Some(Classification::TestMessage));
		for kept in [
			Some(Classification::UnsupportedSchema),
			Some(Classification::UnsupportedEvent),
			Some(Classification::Deferred),
			Some(Classification::Rejected),
			None,
		] {
			spool.add(100, 2 * DAY, kept);
		}
		// Unacknowledged messages are not deletable either, however old; the ACK
		// below excludes 12.
		spool.add(100, 2 * DAY, None);
		spool.add(100, 2 * DAY, None);
		spool.add(2_000, 2 * HOUR, Some(Classification::Duplicate));
		spool.add(6_000, 60, Some(Classification::Ignored));
		spool.add(100, 3 * DAY, Some(Classification::Applied));
		ack(spool.root(), 11);
		let quota = spool.usage() * 100 / usage;
		settle(&mut spool.retention(quota));
		let expected: Vec<_> = (1..=12).filter(|n| !gone.contains(n)).collect();
		assert_eq!(spool.left(), expected, "{usage}%");
		// Explicit cleanup keeps the same messages.
		let report = spool.cleanup(100, false);
		assert_eq!((report.held, report.untracked), (4, 3));
		let left = spool.left();
		assert!((3..=9).all(|n| left.contains(&n)) && left.contains(&12));
	}
}

#[test]
fn the_byte_target_alone_bounds_usage_through_several_quotas() {
	const QUOTA: u64 = 200_000;
	for (age, ceiling) in [(2 * HOUR, 55), (0, 90)] {
		let mut spool = Spool::new(QUOTA);
		let mut retention = spool.retention(QUOTA);
		let mut captured = 0;
		let mut peak = 0;
		while captured < 4 * QUOTA {
			// The queue stays open: it must see bytes freed by others.
			spool.add_batch(10, 1_000, age);
			captured += 10_000;
			settle(&mut retention);
			peak = peak.max(spool.usage());
		}
		assert!(peak <= QUOTA / 100 * ceiling, "{age}: {peak}");
		assert!(peak >= QUOTA / 100 * 40, "{age}: {peak}");
	}
}

#[test]
fn a_capture_stopped_at_its_quota_gets_space_again() -> Result<()> {
	let mut spool = Spool::new(10_000);
	for _ in 0..10 {
		spool.add(1_000, 60, Some(Classification::Applied));
	}
	let next = [record(1_000, ago(0))];
	assert!(spool.queue.push_batch(&next).is_err());
	// Capture keeps retrying and reporting, but commits nothing that would
	// restart the checkpointed WAL.
	let mut retention = spool.retention(10_000);
	crate::writer::Writer::open(spool.root())?.checkpoint()?;
	fs::write(spool.root().join("listener.json"), b"{}")?;
	assert_eq!(settle(&mut retention), 6);
	assert_eq!(spool.queue.push_batch(&next)?, 11);
	Ok(())
}

#[test]
fn draining_runs_from_the_high_to_the_low_mark_oldest_first() {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..50 {
		spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
	}
	let mut retention = spool.retention(100_000);
	assert_eq!(settle(&mut retention), 0);
	spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
	assert_eq!(settle(&mut retention), 11);
	assert_eq!(spool.left(), (12..=51).collect::<Vec<_>>());
	// Between the marks nothing more goes, however the usage grows.
	for _ in 0..10 {
		spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
		assert_eq!(settle(&mut retention), 0);
	}
	spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
	assert_eq!(settle(&mut retention), 11);
}

#[test]
fn undeletable_messages_raise_the_marks_instead_of_emptying_the_history() {
	let pressure = |bytes, held, untracked, unacknowledged| Pressure {
		bytes,
		quota: 100_000,
		held,
		untracked,
		unacknowledged,
	};
	assert_eq!(pressure(0, 0, 0, 0).marks(), (40_000, 50_000));
	assert_eq!(pressure(0, 20_000, 5_000, 5_000).marks(), (40_000, 50_000));
	assert_eq!(pressure(0, 30_000, 20_000, 0).marks(), (60_000, 70_000));
	assert_eq!(pressure(0, 95_000, 0, 0).marks(), (75_000, 85_000));
	assert!(!pressure(60_000, 40_000, 0, 0).stuck());
	assert!(pressure(60_000, 40_000, 1, 0).stuck());
	assert!(!pressure(85_000, 0, 0, 0).emergency());
	assert!(pressure(85_001, 0, 0, 0).emergency());

	let mut spool = Spool::new(u64::MAX);
	for _ in 0..50 {
		spool.add(1_000, 2 * DAY, Some(Classification::Deferred));
	}
	for _ in 0..25 {
		spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
	}
	let mut retention = spool.retention(100_000);
	assert_eq!(settle(&mut retention), 15);
	assert!(retention.warned.is_some());
	assert_eq!(spool.usage(), 60_000);
}

#[test]
fn messages_released_behind_the_cursor_are_found_again() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	spool.add(100, 2 * DAY, Some(Classification::Deferred));
	spool.add(100, 2 * DAY, None);
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	let mut retention = spool.retention(1_000_000);
	assert_eq!(settle(&mut retention), 1);
	// Replay projects the first; classification settles the second.
	spool.ledger.commit(&[entry(1, Classification::Applied)])?;
	assert_eq!(settle(&mut retention), 1);
	spool
		.ledger
		.commit_missing(&[entry(2, Classification::Applied)], &[])?;
	assert_eq!(settle(&mut retention), 1);
	assert_eq!(spool.left(), [] as [u64; 0]);
	Ok(())
}

#[test]
fn an_ack_advanced_by_an_older_worker_leaves_its_messages_untracked() {
	let mut spool = Spool::new(u64::MAX);
	for outcome in [
		Some(Classification::Applied),
		None,
		None,
		Some(Classification::Applied),
	] {
		spool.add(100, 2 * DAY, outcome);
	}
	// A crash after the ledger commit: 5 is recorded but not acknowledged.
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	ack(spool.root(), 4);
	assert_eq!(settle(&mut spool.retention(1_000)), 2);
	assert_eq!(spool.left(), [2, 3, 5]);
	let report = spool.cleanup(10, true);
	assert_eq!((report.deleted, report.untracked), (0, 2));
	assert_eq!(spool.left(), [2, 3, 5]);
}

#[test]
fn passes_wait_for_a_ledger_a_stalled_capture_and_other_commands() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	let mut retention = spool.retention(1_000_000);
	let skipped = |pass: Pass| matches!(pass.next, Next::Skipped(_)) && pass.deleted == 0;

	let exclusive = storage::lock(spool.root(), LOCK)?;
	assert!(skipped(retention.pass(&|| false)?));
	drop(exclusive);

	let status = spool.root().join("listener.json");
	fs::write(&status, b"{}")?;
	let touched = |age| -> Result<()> {
		let file = fs::File::options().write(true).open(&status)?;
		Ok(file.set_modified(ago(age))?)
	};
	touched(60)?;
	assert!(skipped(retention.pass(&|| false)?));
	touched(700)?;
	assert_eq!(settle(&mut retention), 1);

	let empty = tempfile::tempdir()?;
	initialize(empty.path())?;
	let policy = Policy {
		age_seconds: DAY,
		quota_bytes: 1_000,
	};
	assert!(skipped(
		Retention::new(empty.path(), policy).pass(&|| false)?
	));
	Ok(())
}

#[test]
fn the_wal_stays_bounded_under_continuous_deletes_and_long_reads() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	let wal = spool.root().join("queue.sqlite-wal");
	let mut retention = spool.retention(1_000_000);
	let mut peak = 0;
	for _ in 0..40 {
		spool.add_batch(50, 3_000, 2 * DAY);
		settle(&mut retention);
		peak = peak.max(fs::metadata(&wal)?.len());
	}
	// 2,000 messages passed through; the WAL restarted many times.
	assert!(peak < 5_000_000, "{peak}");

	let Reader::Sqlite(reader) = Reader::open(spool.root())? else {
		unreachable!()
	};
	spool.add_batch(200, 3_000, 2 * DAY);
	reader.execute_batch("BEGIN")?;
	let _: i64 = reader.query_row("SELECT count(*) FROM messages", [], |r| r.get(0))?;
	retention.max_pending_frames = 20;
	spool.add(90_000, 2 * DAY, Some(Classification::Applied));
	assert!(matches!(
		retention.pass(&|| false)?.next,
		Next::Skipped(reason) if reason.contains("long read")
	));
	reader.execute_batch("COMMIT")?;
	assert_eq!(settle(&mut retention), 201);
	Ok(())
}

#[test]
fn batches_shrink_when_the_lock_is_held_too_long_and_passes_back_off() -> Result<()> {
	let spool = Spool::new(1_000);
	let mut batches = Deleter::open(spool.root())?;
	for _ in 0..5 {
		batches.resize(batches.batch, Duration::from_millis(1));
	}
	assert_eq!(batches.batch, MAX_BATCH);
	batches.resize(batches.batch, TARGET_HOLD * 2);
	assert_eq!(batches.batch, MAX_BATCH / 2);
	batches.resize(batches.batch, SLOW_HOLD);
	assert_eq!((batches.batch, batches.longest), (1, SLOW_HOLD));

	let pass = |next, emergency| {
		Ok(Pass {
			deleted: 0,
			next,
			emergency,
		})
	};
	let mut schedule = Schedule::default();
	let mut next = |pass: &Result<Pass>| schedule.next(pass, Duration::ZERO).as_secs();
	let slow = pass(Next::Slow, false);
	let delays: Vec<_> = (0..7).map(|_| next(&slow)).collect();
	assert_eq!(delays, [2, 4, 8, 16, 32, 60, 60]);
	assert_eq!(next(&pass(Next::Slow, true)), 5);
	assert_eq!(next(&pass(Next::More, false)), 1);
	assert_eq!(next(&Err(anyhow::anyhow!("fixture"))), 2);
	assert_eq!(next(&pass(Next::Idle, false)), 10);
	Ok(())
}

#[test]
fn messages_survive_a_failed_pass_and_go_in_the_next() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..40 {
		spool.add(100, 2 * DAY, Some(Classification::Applied));
	}
	let execute = |file: &str, sql: &str| -> Result<()> {
		Ok(rusqlite::Connection::open(spool.root().join(file))?.execute_batch(sql)?)
	};
	let mut retention = spool.retention(1_000_000);
	// The second batch fails: the first 32 messages are already gone.
	execute(
		"queue.sqlite",
		"CREATE TRIGGER fixture BEFORE DELETE ON messages WHEN OLD.sequence > 35
		BEGIN SELECT RAISE(ABORT, 'fixture'); END",
	)?;
	assert!(retention.pass(&|| false).is_err());
	assert_eq!(spool.left(), (33..=40).collect::<Vec<_>>());
	assert!(retention.connections.retention().is_none());
	execute("queue.sqlite", "DROP TRIGGER fixture")?;
	// So does reading the ledger halfway through the search.
	execute("outcomes.sqlite", "ALTER TABLE held RENAME TO away")?;
	assert!(retention.pass(&|| false).is_err());
	execute("outcomes.sqlite", "ALTER TABLE away RENAME TO held")?;
	assert_eq!(settle(&mut retention), 8);
	assert_eq!(spool.left(), [] as [u64; 0]);
	Ok(())
}

#[test]
fn trouble_is_repeated_and_ends_only_with_a_real_pass() {
	let start = Instant::now();
	let at = |minutes: u64| start + Duration::from_secs(60 * minutes);
	let failed = || Err(anyhow::anyhow!("fixture"));
	let ran = |next| {
		Ok(Pass {
			deleted: u64::from(next == Next::Slow),
			next,
			emergency: false,
		})
	};
	let mut schedule = Schedule::default();
	let mut report = |pass: Result<Pass>, minutes| schedule.report(&pass, at(minutes));
	assert_eq!(report(ran(Next::Idle), 0), None);
	assert!(report(failed(), 0).unwrap().contains("fixture"));
	assert_eq!(report(failed(), 9), None);
	assert!(report(failed(), 10).unwrap().contains("600 seconds"));
	// A skipped pass is not a recovery.
	assert_eq!(report(ran(Next::Skipped("reason")), 11), None);
	let repeated = report(ran(Next::Skipped("reason")), 20).unwrap();
	assert!(repeated.contains("reason") && repeated.contains("1200 seconds"));
	assert_eq!(report(ran(Next::More), 21), None);
	assert!(report(ran(Next::More), 30).unwrap().contains("every pass"));
	assert!(report(ran(Next::Slow), 31).unwrap().contains("resumed"));
	assert_eq!(report(ran(Next::Idle), 32), None);
	// A short skip or search is normal; a long one is not.
	for next in [Next::Skipped("reason"), Next::More] {
		assert_eq!(report(ran(next), 33), None);
		assert_eq!(report(ran(next), 42), None);
		assert!(report(ran(next), 43).is_some());
		assert!(report(ran(Next::Idle), 44).is_some());
	}
}

#[test]
fn a_dead_thread_is_replaced() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	let mut running = spool.retention(1_000_000).spawn()?;
	*running.signal.0.lock().unwrap() = true;
	running.signal.1.notify_all();
	let deadline = Instant::now() + Duration::from_secs(20);
	while !running.thread.as_ref().unwrap().is_finished() {
		assert!(Instant::now() < deadline);
		std::thread::sleep(Duration::from_millis(10));
	}
	running.revive()?;
	assert!(running.thread.as_ref().unwrap().is_finished());
	running.started = running.started.checked_sub(REVIVE_INTERVAL).unwrap();
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	running.revive()?;
	while !spool.left().is_empty() {
		assert!(Instant::now() < deadline);
		std::thread::sleep(Duration::from_millis(10));
	}
	Ok(())
}

#[test]
fn another_queue_beside_the_ack_or_ledger_is_refused() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..5 {
		spool.add(100, 2 * DAY, Some(Classification::Applied));
	}
	let options = Cleanup {
		older_than_seconds: 0,
		limit: 10,
		apply: true,
		discard_held: false,
	};
	// A restored queue ends before the ACK.
	ack(spool.root(), 6);
	assert!(spool.retention(1_000_000).pass(&|| false).is_err());
	assert!(cleanup(spool.root(), &options).is_err());
	assert_eq!(spool.left().len(), 5);
	// Later its new messages reach the ACK, but the recorded one differs.
	ack(spool.root(), 5);
	let mut last = entry(5, Classification::Applied);
	last.checksum = [1; 32];
	spool.ledger.commit(&[last])?;
	let error = spool.retention(1_000_000).pass(&|| false).unwrap_err();
	assert!(format!("{error:#}").contains("another queue"), "{error:#}");
	assert!(cleanup(spool.root(), &options).is_err());
	assert_eq!(spool.left().len(), 5);
	Ok(())
}

#[test]
fn the_smaller_quota_applies_and_a_stopped_capture_is_reported() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..60 {
		spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
	}
	let status = spool.root().join("listener.json");
	let mut retention = spool.retention(1_000_000);
	// Capture stopped at a quota this worker does not know.
	fs::write(&status, b"{}")?;
	fs::File::options()
		.write(true)
		.open(&status)?
		.set_modified(ago(61))?;
	retention.pass(&|| false)?;
	assert_eq!(retention.quota, Some(1_000_000));
	assert!(retention.warned_capture.is_some());
	// A listener that reports its quota settles the question.
	fs::write(&status, br#"{"queue_bytes":100000}"#)?;
	crate::writer::Writer::open(spool.root())?.checkpoint()?;
	spool.add(1_000, 2 * HOUR, Some(Classification::Applied));
	assert_eq!(settle(&mut retention), 21);
	assert_eq!(retention.quota, Some(100_000));
	fs::write(&status, br#"{"queue_bytes":9000000}"#)?;
	retention.pass(&|| false)?;
	assert_eq!(retention.quota, Some(1_000_000));
	Ok(())
}

#[test]
fn messages_stamped_in_the_future_are_found_again() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	let ahead = [record(100, SystemTime::now() + Duration::from_secs(HOUR))];
	spool.queue.push_batch(&ahead)?;
	spool.ledger.commit(&[entry(1, Classification::Applied)])?;
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	let mut retention = spool.retention(1_000_000);
	assert_eq!(settle(&mut retention), 1);
	assert_eq!(spool.left(), [1]);
	// Time passes: the message is now two days old.
	let Reader::Sqlite(db) = Reader::open(spool.root())? else {
		unreachable!()
	};
	let old = i64::try_from(unix_now()? - 2 * DAY)?;
	db.execute("UPDATE messages SET captured_at = ?1", [old])?;
	retention.postponed = retention.postponed.map(|(n, _)| (n, old.unsigned_abs()));
	assert_eq!(settle(&mut retention), 1);
	Ok(())
}

#[test]
fn a_far_future_stamp_does_not_hide_a_nearer_one() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	let ahead = |hours| record(100, SystemTime::now() + Duration::from_secs(hours * HOUR));
	spool
		.queue
		.push_batch(&[ahead(100_000), ahead(1), ahead(2)])?;
	let entries = [1, 2, 3].map(|sequence| Entry {
		checksum: spool.checksum(sequence),
		..entry(sequence, Classification::Applied)
	});
	spool.ledger.commit(&entries)?;
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	let mut retention = spool.retention(1_000_000);
	assert_eq!(settle(&mut retention), 1);
	let (first, stamp) = retention.postponed.context("postponed")?;
	assert!(first == 1 && stamp < unix_now()? + 2 * HOUR);
	// Time passes for the two nearer stamps.
	let Reader::Sqlite(db) = Reader::open(spool.root())? else {
		unreachable!()
	};
	let old = i64::try_from(unix_now()? - 2 * DAY)?;
	db.execute(
		"UPDATE messages SET captured_at = ?1 WHERE sequence > 1",
		[old],
	)?;
	retention.postponed = Some((first, old.unsigned_abs()));
	assert_eq!(settle(&mut retention), 2);
	assert_eq!(spool.left(), [1]);
	Ok(())
}

#[test]
fn a_pass_out_of_time_still_deletes_a_batch() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..FIRST_BATCH + 8 {
		spool.add(100, 2 * DAY, Some(Classification::Applied));
	}
	let mut retention = spool.retention(1_000_000);
	retention.pass_time = Duration::ZERO;
	let pass = retention.pass(&|| false)?;
	assert_eq!((pass.deleted, pass.next), (FIRST_BATCH as u64, Next::More));
	assert_eq!(settle(&mut retention), 8);
	Ok(())
}

#[test]
fn a_running_replay_keeps_what_it_has_not_read() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..10 {
		spool.add(1_000, 2 * DAY, Some(Classification::Applied));
	}
	let mut retention = spool.retention(1_000_000);
	let replay = Reservation::acquire(spool.root())?;
	assert!(Reservation::acquire(spool.root()).is_err());
	replay.keep_from(1)?;
	assert_eq!(settle(&mut retention), 0);
	assert_eq!(spool.cleanup(100, false).deleted, 0);
	replay.keep_from(4)?;
	assert_eq!(settle(&mut retention), 3);
	replay.keep_from(6)?;
	assert_eq!(spool.cleanup(100, false).deleted, 2);
	// Near the quota capture matters more.
	let mut full = spool.retention(5_500);
	assert_eq!(settle(&mut full), 5);
	assert_eq!(spool.left(), [] as [u64; 0]);
	// A replay that was killed keeps its file but not its lock.
	for _ in 0..2 {
		spool.add(1_000, 2 * DAY, Some(Classification::Applied));
	}
	drop(replay);
	fs::write(spool.root().join("replay.json"), b"1")?;
	assert_eq!(settle(&mut retention), 2);
	Ok(())
}

#[test]
fn a_failing_background_thread_recovers_and_stops_promptly() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	spool.add(100, 2 * DAY, Some(Classification::Applied));
	let running = spool.retention(1_000_000).spawn()?;
	let deadline = Instant::now() + Duration::from_secs(20);
	while !spool.left().is_empty() {
		assert!(Instant::now() < deadline);
		std::thread::sleep(Duration::from_millis(20));
	}
	let started = Instant::now();
	drop(running);
	assert!(started.elapsed() < Duration::from_secs(5));
	// A legacy queue is an error to log, not a panic.
	let legacy = tempfile::tempdir()?;
	fs::create_dir(legacy.path().join("queue"))?;
	Ledger::open(legacy.path())?;
	let policy = Policy {
		age_seconds: DAY,
		quota_bytes: 1_000,
	};
	let mut retention = Retention::new(legacy.path(), policy);
	assert!(retention.pass(&|| false).is_err());
	assert!(retention.pass(&|| false).is_err());
	Ok(())
}

#[test]
fn cleanup_reports_kept_messages_and_its_limit_passes_them() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..5 {
		spool.add(100, 2 * DAY, Some(Classification::Deferred));
	}
	for _ in 0..3 {
		spool.add(100, 2 * DAY, Some(Classification::Applied));
	}
	spool.add(100, 0, Some(Classification::Applied));
	let report = spool.cleanup(2, false);
	assert_eq!((report.eligible, report.deleted, report.held), (2, 2, 5));
	assert_eq!(spool.left(), [1, 2, 3, 4, 5, 8, 9]);
	let report = spool.cleanup(4, true);
	assert_eq!((report.held_selected, report.deleted), (4, 4));
	assert_eq!(spool.left(), [5, 8, 9]);
	let report = spool.cleanup(100, true);
	assert_eq!((report.held_selected, report.eligible), (1, 1));
	assert_eq!(spool.left(), [9]);
	assert_eq!(spool.ledger.totals()?.held, 0);

	// Without a readable ledger nothing is eligible, held or not.
	for (contents, state) in [(None, "missing"), (Some("garbage"), "unreadable")] {
		let root = spool.root();
		for suffix in ["", "-wal", "-shm"] {
			let _ = fs::remove_file(root.join(format!("{}{suffix}", crate::outcomes::FILE)));
		}
		if let Some(contents) = contents {
			fs::write(root.join(crate::outcomes::FILE), contents.repeat(100))?;
		}
		let options = Cleanup {
			older_than_seconds: 0,
			limit: 10,
			apply: true,
			discard_held: true,
		};
		let report = cleanup(root, &options)?;
		assert_eq!((report.ledger, report.deleted), (state, 0));
		assert_eq!(report.untracked, 1);
	}
	assert_eq!(spool.left(), [9]);
	Ok(())
}

#[test]
fn legacy_cleanup_removes_only_old_handled_acknowledged_files() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	let queue = root.join("queue");
	fs::create_dir(&queue)?;
	for (sequence, modified) in [
		(1, SystemTime::now()),
		(2, UNIX_EPOCH),
		(3, UNIX_EPOCH),
		(4, UNIX_EPOCH),
		(5, UNIX_EPOCH),
	] {
		let file = fs::File::create(queue.join(format!("{sequence:020}.json")))?;
		file.set_modified(modified)?;
	}
	ack(root, 4);
	let options = |limit, apply| Cleanup {
		older_than_seconds: HOUR,
		limit,
		apply,
		discard_held: false,
	};
	let report = cleanup(root, &options(10, true))?;
	assert_eq!((report.deleted, report.untracked), (0, 4));
	Ledger::open(root)?.commit(&[
		entry(1, Classification::Applied),
		entry(2, Classification::Applied),
		entry(3, Classification::Deferred),
		entry(4, Classification::Applied),
		entry(5, Classification::Applied),
	])?;
	let alias = queue.join("2.json");
	fs::write(&alias, b"{}")?;
	assert!(cleanup(root, &options(1, true)).is_err());
	fs::remove_file(alias)?;
	assert_eq!(cleanup(root, &options(0, true))?.deleted, 0);
	let dry = cleanup(root, &options(1, false))?;
	assert_eq!((dry.eligible, dry.deleted), (1, 0));
	assert_eq!(cleanup(root, &options(10, true))?.deleted, 2);
	let reader = Reader::open(root)?;
	let left: Vec<_> = (1..=5)
		.filter(|&sequence| reader.contains(sequence).unwrap())
		.collect();
	assert_eq!(left, [1, 3, 5]);
	Ok(())
}

#[test]
fn deletion_keeps_quarantine_copies_and_never_reuses_sequences() -> Result<()> {
	let mut spool = Spool::new(u64::MAX);
	for _ in 0..3 {
		spool.add(100, 2 * DAY, Some(Classification::Applied));
	}
	let reader = Reader::open(spool.root())?;
	let copy = reader.raw(1)?;
	assert!(crate::Quarantine::new(spool.root()).store(1, &copy, &json!({"error":"fixture"}))?);
	assert_eq!(spool.cleanup(100, false).deleted, 3);
	assert!(matches!(
		reader.summary(3)?,
		QueueSummary::Sqlite {
			quarantine_records: 1,
			queue_records: 0,
			..
		}
	));
	assert_eq!(spool.add(100, 0, None), 4);
	let Reader::Sqlite(db) = &reader else {
		unreachable!()
	};
	db.execute("UPDATE messages SET payload=X'00' WHERE sequence=4", [])?;
	assert!(reader.raw(4).is_err());
	Ok(())
}
