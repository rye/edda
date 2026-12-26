//! Capture in its own process, against everything else that writes to a spool.
use crate::scope::Scope;
use anyhow::{Context, Result, ensure};
use edd_eddn::{
	outcomes::{Classification, Entry, Ledger},
	retention::{Cleanup, Next, Policy, Retention, cleanup},
	spool::{self, Limits, Queue, QueueSummary, Reader, Record},
	storage,
};
use serde_json::{Value, json};
use std::{
	path::Path,
	process::{Child, Command, Stdio},
	sync::atomic::{AtomicBool, AtomicU64, Ordering},
	time::{Duration, Instant, SystemTime},
};

const ROOT: &str = "EDDINGTON_TEST_CAPTURE_ROOT";
const SECONDS: &str = "EDDINGTON_TEST_CAPTURE_SECONDS";
const PAUSE_MS: &str = "EDDINGTON_TEST_CAPTURE_PAUSE_MS";

fn records(count: u64, from: u64, age: Duration) -> Result<Vec<Record>> {
	let padding = "x".repeat(1_800);
	(from..from + count)
		.map(|n| {
			Record::encode(
				&json!({
					"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
					"header":{"gameversion":"4.0"},
					"message":{"event":"FSDJump","StarSystem":"Fixture","SystemAddress":n,"StarPos":[0,0,0],"padding":padding},
				}),
				SystemTime::now() - age,
			)
		})
		.collect()
}

/// The capture process: the listener's own queue type and settings, inserting
/// until its time is up. It stops at the first failed insert, like capture.
#[test]
#[ignore = "helper process started by the concurrency tests"]
fn capture_process() -> Result<()> {
	let Ok(root) = std::env::var(ROOT) else {
		return Ok(());
	};
	let root = Path::new(&root);
	let number = |name| -> Result<u64> { Ok(std::env::var(name)?.parse()?) };
	let seconds = Duration::from_secs(number(SECONDS)?);
	let pause = Duration::from_millis(number(PAUSE_MS)?);
	let mut queue = Queue::open(root, Limits::quota(64 * 1024 * 1024 * 1024))?;
	let started = Instant::now();
	let mut published = None::<Instant>;
	let (mut messages, mut longest) = (0, Duration::ZERO);
	while started.elapsed() < seconds {
		let batch = records(3, messages + 1, Duration::from_hours(2))?;
		let insert = Instant::now();
		queue.push_batch(&batch)?;
		longest = longest.max(insert.elapsed());
		messages += 3;
		if published.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
			storage::atomic(&root.join("listener.json"), &json!({"fixture":true}))?;
			published = Some(Instant::now());
		}
		std::thread::sleep(pause);
	}
	storage::atomic(
		&root.join("capture-result.json"),
		&json!({"messages":messages,"longest_insert_ms":u64::try_from(longest.as_millis())?}),
	)
}

struct Capture(Child);

impl Capture {
	fn start(root: &Path, seconds: u64, pause_ms: u64) -> Result<Self> {
		Ok(Self(
			Command::new(std::env::current_exe()?)
				.args(["--exact", "spool_tests::capture_process", "--ignored"])
				.env(ROOT, root)
				.env(SECONDS, seconds.to_string())
				.env(PAUSE_MS, pause_ms.to_string())
				.stdout(Stdio::null())
				.spawn()?,
		))
	}
	fn finish(mut self, root: &Path) -> Result<Value> {
		ensure!(self.0.wait()?.success(), "capture failed an insert");
		storage::load(&root.join("capture-result.json"))
	}
}

impl Drop for Capture {
	fn drop(&mut self) {
		// Only after a failed test; a finished child has already been waited for.
		let _ = self.0.kill();
		let _ = self.0.wait();
	}
}

fn handled(sequence: u64, classification: Classification, checksum: [u8; 32]) -> Entry {
	Entry {
		sequence,
		schema: Some("journal/1".into()),
		event: None,
		classification,
		reason: None,
		bytes: 2_000,
		captured_at: 0,
		checksum,
	}
}

fn prefill(root: &Path, messages: u64) -> Result<()> {
	spool::initialize(root)?;
	storage::atomic(&root.join("scope.json"), &Scope::ALL)?;
	let mut queue = Queue::open(root, Limits::quota(u64::MAX))?;
	for from in (1..=messages).step_by(1_000) {
		let count = 1_000.min(messages + 1 - from);
		queue.push_batch(&records(count, from, Duration::from_hours(48))?)?;
	}
	storage::atomic(&root.join("ack.json"), &messages)
}

fn queued(root: &Path) -> Result<(u64, u64)> {
	match Reader::open(root)?.summary(0)? {
		QueueSummary::Sqlite {
			queue_records,
			queue_bytes,
			..
		} => Ok((u64::try_from(queue_records)?, u64::try_from(queue_bytes)?)),
		QueueSummary::Legacy { .. } => unreachable!(),
	}
}

/// Record outcomes and advance the ACK as a worker does, holding every tenth
/// message and quarantining every fiftieth.
fn project(root: &Path, done: &AtomicBool) -> Result<()> {
	let queue = Reader::open(root)?;
	let mut ledger = Ledger::open(root)?;
	let mut quarantine = edd_eddn::Quarantine::new(root);
	let mut ack = storage::ack(root)?;
	while !done.load(Ordering::Relaxed) {
		let through = queue.latest()?.max(ack);
		let mut entries = Vec::new();
		for sequence in ack + 1..=through {
			let message = queue.message(sequence)?.context("captured message")?;
			let outcome = if sequence % 50 == 0 {
				quarantine.store(sequence, &message.payload, &json!({"error":"fixture"}))?;
				Classification::Rejected
			} else if sequence % 10 == 0 {
				Classification::Deferred
			} else {
				Classification::Applied
			};
			entries.push(handled(sequence, outcome, message.checksum));
		}
		ledger.commit(&entries)?;
		storage::atomic(&root.join("ack.json"), &through)?;
		ack = through;
		std::thread::sleep(Duration::from_millis(20));
	}
	Ok(())
}

#[test]
fn capture_never_waits_long_for_retention_the_ledger_or_commands() -> Result<()> {
	const HISTORY: u64 = 4_000;
	let d = tempfile::tempdir()?;
	let root = d.path();
	// These become deletable, one command after another, while everything else runs.
	prefill(root, HISTORY)?;
	let done = AtomicBool::new(false);
	let deleted = AtomicU64::new(0);
	let largest_wal = AtomicU64::new(0);
	let started = Instant::now();
	let (capture, hold) = std::thread::scope(|scope| -> Result<_> {
		let retention = scope.spawn(|| -> Result<Duration> {
			let policy = Policy {
				age_seconds: 86_400,
				quota_bytes: 2_000_000,
			};
			let mut retention = Retention::new(root, policy);
			while !done.load(Ordering::Relaxed) {
				let pass = retention.pass(&|| done.load(Ordering::Relaxed))?;
				deleted.fetch_add(pass.deleted, Ordering::Relaxed);
				// The WAL is missing while no connection to the queue is open,
				// as before the first pass that finds a ledger.
				let wal = match root.join("queue.sqlite-wal").metadata() {
					Ok(metadata) => metadata.len(),
					Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
					Err(error) => return Err(error.into()),
				};
				largest_wal.fetch_max(wal, Ordering::Relaxed);
				let pause = if pass.next == Next::More { 1 } else { 20 };
				std::thread::sleep(Duration::from_millis(pause));
			}
			Ok(retention.longest_hold())
		});
		let projection = scope.spawn(|| project(root, &done));
		let commands = scope.spawn(|| -> Result<()> {
			let options = Cleanup {
				older_than_seconds: 3_600,
				limit: 500,
				apply: true,
				discard_held: false,
			};
			for from in (1..HISTORY).step_by(200).cycle() {
				if done.load(Ordering::Relaxed) {
					break;
				}
				let reader = Reader::open(root)?;
				let entries = (from..from + 200)
					.filter_map(|sequence| reader.message(sequence).transpose())
					.map(|message| {
						let message = message?;
						let checksum = message.checksum;
						Ok(handled(message.sequence, Classification::Applied, checksum))
					})
					.collect::<Result<Vec<_>>>()?;
				Ledger::open(root)?.commit(&entries)?;
				let report = cleanup(root, &options)?;
				deleted.fetch_add(report.deleted, Ordering::Relaxed);
				std::thread::sleep(Duration::from_millis(100));
			}
			Ok(())
		});
		let capture = Capture::start(root, 8, 2)?.finish(root);
		done.store(true, Ordering::Relaxed);
		let hold = retention.join().expect("retention thread");
		projection.join().expect("projection thread")?;
		commands.join().expect("command thread")?;
		Ok((capture?, hold?))
	})?;
	let captured = capture["messages"].as_u64().context("messages")?;
	let longest = capture["longest_insert_ms"].as_u64().context("wait")?;
	let deleted = deleted.into_inner();
	let wal = largest_wal.into_inner();
	let elapsed = started.elapsed();
	println!(
		"captured {captured} and deleted {deleted} messages in {elapsed:?}; longest insert {longest} ms, \
		longest retention write lock {hold:?}, largest WAL {wal} bytes"
	);
	// The listener gives up after 30 seconds.
	assert!(longest < 5_000, "an insert took {longest} ms");
	assert!(hold < Duration::from_secs(5), "{hold:?}");
	assert!(deleted > captured, "{deleted} deleted, {captured} captured");
	assert!((1..64 * 1024 * 1024).contains(&wal), "{wal}");
	// Nothing but handled messages went.
	let (left, _) = queued(root)?;
	assert_eq!(left, HISTORY + captured - deleted);
	let reader = Reader::open(root)?;
	for held in Ledger::open(root)?.held(1..=u64::MAX >> 1, 100_000)? {
		assert!(reader.contains(held.sequence)?, "{held:?}");
	}
	Ok(())
}

/// Prints how fast the background thread clears a backlog with its normal
/// pacing: `cargo test --release -- --ignored --nocapture manual_retention_backlog_rate`.
#[test]
#[ignore = "measurement over a hundred thousand synthetic messages"]
fn manual_retention_backlog_rate() -> Result<()> {
	const BACKLOG: u64 = 100_000;
	let d = tempfile::tempdir()?;
	let root = d.path();
	prefill(root, BACKLOG)?;
	let last = Reader::open(root)?
		.message(BACKLOG)?
		.context("prefilled message")?;
	let entries: Vec<_> = (1..=BACKLOG)
		.map(|sequence| handled(sequence, Classification::Applied, last.checksum))
		.collect();
	Ledger::open(root)?.commit(&entries)?;
	let policy = Policy {
		age_seconds: 86_400,
		quota_bytes: 1_000_000_000,
	};
	let capture = Capture::start(root, 40, 120)?;
	let started = Instant::now();
	let retention = Retention::new(root, policy).spawn()?;
	std::thread::sleep(Duration::from_secs(30));
	drop(retention);
	let elapsed = started.elapsed().as_secs_f64();
	let reader = Reader::open(root)?;
	let deleted = reader
		.next_retained(1..=BACKLOG)?
		.map_or(BACKLOG, |first| first - 1);
	#[expect(clippy::cast_precision_loss, reason = "a printed rate")]
	let rate = deleted as f64 / elapsed;
	let capture = capture.finish(root)?;
	println!("deleted {deleted} in {elapsed:.1} s ({rate:.0}/s); capture {capture}");
	assert!(rate > 100., "{rate}");
	Ok(())
}
