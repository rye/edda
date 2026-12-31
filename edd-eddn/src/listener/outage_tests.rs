//! Capture while storage refuses operations, with injected failures.
use super::{
	processor::{DRAIN_LIMIT, FULL_PERCENT},
	tests::wire,
	*,
};
use crate::{
	retry::{Gate, Step},
	spool::{self, Limits, Queue, Reader, Record, Usage},
};
use serde_json::{Value, json};
use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{Arc, Mutex, atomic::AtomicUsize},
	time::{Instant, SystemTime},
};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_hours(1);
const LOCK_WAIT: Duration = Duration::from_millis(30);

/// Steps that fail, and how often each has failed.
#[derive(Clone, Default)]
struct Faults(Arc<Mutex<HashMap<Step, (usize, usize)>>>);

impl Faults {
	fn refuse(&self, step: Step, times: usize) {
		self.0.lock().unwrap().entry(step).or_default().0 = times;
	}
	fn allow(&self, step: Step) {
		self.refuse(step, 0);
	}
	fn failures(&self, step: Step) -> usize {
		self.0.lock().unwrap().get(&step).map_or(0, |entry| entry.1)
	}
	fn gate(&self) -> Gate {
		let faults = self.clone();
		Gate::new(move |step| {
			let mut steps = faults.0.lock().unwrap();
			let Some((left, failures)) = steps.get_mut(&step) else {
				return Ok(());
			};
			if *left == 0 {
				return Ok(());
			}
			*left -= 1;
			*failures += 1;
			Err(refusal())
		})
	}
	async fn wait(&self, step: Step, failures: usize) -> Result<()> {
		until(|| Ok(self.failures(step) >= failures)).await
	}
}

fn refusal() -> std::io::Error {
	#[cfg(unix)]
	return std::io::Error::from_raw_os_error(libc::EPERM);
	#[cfg(not(unix))]
	std::io::ErrorKind::PermissionDenied.into()
}

async fn until(mut done: impl FnMut() -> Result<bool>) -> Result<()> {
	tokio::time::timeout(TIMEOUT, async {
		while !done()? {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		Ok(())
	})
	.await
	.context("condition did not occur")?
}

struct Fixture {
	dir: TempDir,
	faults: Faults,
	byte_limit: usize,
	patience: Duration,
	quota: u64,
	drain_limit: Duration,
}

impl Fixture {
	fn new() -> Result<Self> {
		let dir = tempfile::tempdir()?;
		spool::initialize(dir.path())?;
		Ok(Self {
			dir,
			faults: Faults::default(),
			byte_limit: 1024 * 1024,
			patience: HOUR,
			quota: 1_000_000,
			drain_limit: TIMEOUT,
		})
	}

	fn root(&self) -> &Path {
		self.dir.path()
	}

	async fn run<R: Future<Output = Result<()>> + Send + 'static>(
		&self,
		receive: impl FnOnce(Inbox) -> R,
		shutdown: impl AsyncFnMut() -> std::io::Result<()>,
	) -> Result<()> {
		let (gate, quota) = (self.faults.gate(), self.quota);
		self.run_with(
			move |lock| {
				Queue::open_locked(lock, Limits::quota(quota))?.with_faults(gate.clone(), LOCK_WAIT)
			},
			receive,
			shutdown,
		)
		.await
	}

	async fn run_with<S: Sink, R: Future<Output = Result<()>> + Send + 'static>(
		&self,
		open: impl FnMut(&CaptureLock) -> Result<S> + Send + 'static,
		receive: impl FnOnce(Inbox) -> R,
		shutdown: impl AsyncFnMut() -> std::io::Result<()>,
	) -> Result<()> {
		let mut processor = Processor::new(self.root(), "synthetic", 0, 1024, self.byte_limit)
			.with_patience(self.patience)
			.with_faults(self.faults.gate());
		processor.drain_limit = self.drain_limit;
		tokio::time::timeout(
			TIMEOUT,
			capture(
				processor,
				open,
				receive,
				shutdown,
				|admit| async {
					admit.grant().await?;
					std::future::pending().await
				},
				CaptureStatus::default(),
			),
		)
		.await
		.context("capture did not end")?
	}

	fn latest(&self) -> Result<u64> {
		Reader::open(self.root())?.latest()
	}

	/// Every message from 1 to `count` is stored once and in order.
	fn assert_complete(&self, count: u64) -> Result<()> {
		let reader = Reader::open(self.root())?;
		assert_eq!(reader.latest()?, count);
		for n in 1..=count {
			assert_eq!(reader.raw(n)?, format!("{{\"n\":{n}}}\n").into_bytes());
		}
		Ok(())
	}

	fn events(&self) -> Result<Vec<Value>> {
		std::fs::read_to_string(self.root().join("capture-events.jsonl"))?
			.lines()
			.map(|line| Ok(serde_json::from_str(line)?))
			.collect()
	}

	fn kinds(&self) -> Result<Vec<String>> {
		Ok(self
			.events()?
			.iter()
			.map(|event| event["kind"].as_str().unwrap().to_owned())
			.collect())
	}

	/// Queued and pending messages reported as abandoned.
	fn abandoned(&self) -> Result<u64> {
		let events = self.events()?;
		let detail = events
			.iter()
			.filter_map(|event| event["detail"].as_str())
			.find_map(|detail| detail.strip_prefix("abandoned at shutdown: "))
			.context("no abandoned messages reported")?;
		let numbers = detail
			.split(|c: char| !c.is_ascii_digit())
			.filter(|number| !number.is_empty())
			.map(str::parse)
			.collect::<Result<Vec<u64>, _>>()?;
		let [queued, _bytes, pending] = numbers[..] else {
			anyhow::bail!("expected three counts in {detail:?}");
		};
		Ok(queued + pending)
	}

	fn status(&self) -> Result<Value> {
		crate::storage::load(&self.root().join("listener.json"))
	}
}

async fn never() -> std::io::Result<()> {
	std::future::pending().await
}

fn enqueue(inbox: &mut Inbox, numbers: std::ops::RangeInclusive<usize>) -> Result<()> {
	for n in numbers {
		inbox.enqueue(wire(n)?.into(), SystemTime::now(), Instant::now())?;
	}
	Ok(())
}

#[tokio::test]
async fn a_refused_volume_delays_messages_without_losing_or_repeating_them() -> Result<()> {
	for step in [Step::FreeSpace, Step::Begin, Step::Commit, Step::Committed] {
		let fixture = Fixture::new()?;
		let faults = fixture.faults.clone();
		faults.refuse(step, usize::MAX);
		if step == Step::Committed {
			// The commit took effect, so only one attempt can report this. The
			// replacement connection is refused as well for a while.
			faults.refuse(step, 1);
			faults.refuse(Step::Reopen, usize::MAX);
		}
		let refused = if step == Step::Committed {
			Step::Reopen
		} else {
			step
		};
		let root = fixture.root().to_owned();
		fixture
			.run(
				move |mut inbox| async move {
					let counters = Arc::clone(&inbox.shared.stats);
					inbox.transition(chrono::Utc::now(), None)?;
					enqueue(&mut inbox, 1..=20)?;
					faults.wait(refused, 2).await?;
					let before = counters.queued_bytes.load(Relaxed);
					// Reception goes on while the same batch is retried.
					enqueue(&mut inbox, 21..=300)?;
					assert!(counters.queued_bytes.load(Relaxed) > before);
					let failures = faults.failures(refused);
					faults.wait(refused, failures + 2).await?;
					let status: Value = crate::storage::load(&root.join("listener.json"))?;
					assert!(status["storage_retrying_since"].is_string(), "{status}");
					assert!(status["last_durable_at"].is_null(), "{status}");
					faults.allow(refused);
					until(|| Ok(Reader::open(&root)?.latest()? == 300)).await
				},
				never,
			)
			.await?;
		fixture.assert_complete(300)?;
		assert_eq!(
			fixture.kinds()?,
			["capture_start", "capture_receipt", "capture_stop"]
		);
		let status = fixture.status()?;
		assert!(status["storage_retries"].as_u64().unwrap() >= 4, "{status}");
		assert!(status["storage_retrying_since"].is_null(), "{status}");
		assert!(status["last_storage_error_at"].is_string(), "{status}");
		let error = status["last_storage_error"].as_str().unwrap();
		assert!(error.starts_with("committing to the spool: "), "{error}");
		assert!(!error.contains('/'), "{error}");
		assert_eq!(status["channel_dropped_messages"], 0);
		assert_eq!(status["queue_bytes"], 1_000_000);
		assert!(status["spool_bytes"].as_u64().unwrap() > 0, "{status}");
	}
	Ok(())
}

#[tokio::test]
async fn every_commit_of_unknown_result_is_settled_once() -> Result<()> {
	let fixture = Fixture::new()?;
	let faults = fixture.faults.clone();
	let root = fixture.root().to_owned();
	fixture
		.run(
			move |mut inbox| async move {
				for round in 0..6 {
					faults.refuse(Step::Committed, 1);
					let first = round * 10 + 1;
					enqueue(&mut inbox, first..=first + 9)?;
					let last = first as u64 + 9;
					until(|| Ok(Reader::open(&root)?.latest()? == last)).await?;
				}
				Ok(())
			},
			never,
		)
		.await?;
	assert!(fixture.faults.failures(Step::Committed) >= 5);
	fixture.assert_complete(60)
}

#[tokio::test]
async fn another_writer_holding_the_lock_past_the_wait_does_not_stop_capture() -> Result<()> {
	let fixture = Fixture::new()?;
	let root = fixture.root().to_owned();
	fixture
		.run(
			move |mut inbox| async move {
				inbox.transition(chrono::Utc::now(), None)?;
				let Reader::Sqlite(db) = Reader::open(&root)? else {
					unreachable!()
				};
				db.execute_batch("BEGIN IMMEDIATE")?;
				enqueue(&mut inbox, 1..=200)?;
				until(|| {
					let status = crate::storage::load::<Value>(&root.join("listener.json"));
					Ok(status.is_ok_and(|status| status["storage_retries"].as_u64() >= Some(2)))
				})
				.await?;
				db.execute_batch("ROLLBACK")?;
				drop(db);
				until(|| Ok(Reader::open(&root)?.latest()? == 200)).await
			},
			never,
		)
		.await?;
	fixture.assert_complete(200)?;
	let status = fixture.status()?;
	assert!(status["storage_retries"].as_u64().unwrap() >= 2, "{status}");
	let error = status["last_storage_error"].as_str().unwrap();
	assert!(
		error.contains("locked") || error.contains("busy"),
		"{error}"
	);
	Ok(())
}

#[tokio::test]
async fn capture_gives_up_at_the_deadline_and_counts_what_it_abandons() -> Result<()> {
	let mut fixture = Fixture::new()?;
	fixture.patience = Duration::from_millis(400);
	let faults = fixture.faults.clone();
	let root = fixture.root().to_owned();
	let started = Instant::now();
	let error = fixture
		.run(
			move |mut inbox| async move {
				enqueue(&mut inbox, 1..=10)?;
				until(|| Ok(Reader::open(&root)?.latest()? == 10)).await?;
				faults.refuse(Step::Commit, usize::MAX);
				enqueue(&mut inbox, 11..=300)?;
				std::future::pending().await
			},
			never,
		)
		.await
		.unwrap_err();
	assert!(started.elapsed() >= fixture.patience);
	assert!(retry::is_transient(&error), "{error:#}");
	let text = format!("{error:#}");
	assert!(text.contains("kept failing for"), "{text}");
	assert!(text.contains(&refusal().to_string()), "{text}");
	fixture.assert_complete(10)?;
	assert_eq!(fixture.abandoned()?, 290);
	let kinds = fixture.kinds()?;
	assert_eq!(kinds.last().unwrap(), "capture_failed", "{kinds:?}");
	Ok(())
}

#[tokio::test]
async fn capture_gives_up_when_the_buffer_is_nearly_full() -> Result<()> {
	let mut fixture = Fixture::new()?;
	fixture.byte_limit = 64 * 1024;
	let faults = fixture.faults.clone();
	faults.refuse(Step::Begin, usize::MAX);
	let (sent, received) = oneshot::channel();
	let error = fixture
		.run(
			move |mut inbox| async move {
				let stats = Arc::clone(&inbox.shared.stats);
				enqueue(&mut inbox, 1..=1)?;
				faults.wait(Step::Begin, 3).await?;
				let mut count = 1;
				while stats.queued_bytes.load(Relaxed) < inbox.byte_limit * FULL_PERCENT / 100 {
					count += 1;
					enqueue(&mut inbox, count..=count)?;
				}
				let _ = sent.send(count as u64);
				std::future::pending().await
			},
			never,
		)
		.await
		.unwrap_err();
	let text = format!("{error:#}");
	assert!(text.contains("receive buffer reached 75%"), "{text}");
	assert!(text.contains(&refusal().to_string()), "{text}");
	assert_eq!(fixture.latest()?, 0);
	assert_eq!(fixture.abandoned()?, received.await?);
	// Nothing had overflowed yet.
	assert!(!fixture.events()?.iter().any(|event| {
		event["detail"]
			.as_str()
			.unwrap()
			.contains("receive buffer overflow")
	}));
	Ok(())
}

#[tokio::test]
async fn errors_that_do_not_pass_stop_capture_at_once() -> Result<()> {
	struct Broken;
	impl Sink for Broken {
		fn write_batch(&mut self, _: &[Record]) -> Result<()> {
			Err(rusqlite::Error::SqliteFailure(
				rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
				None,
			)
			.into())
		}
	}
	let fixture = Fixture::new()?;
	let error = fixture
		.run_with(
			|_| Ok(Broken),
			|mut inbox| async move {
				enqueue(&mut inbox, 1..=5)?;
				std::future::pending().await
			},
			never,
		)
		.await
		.unwrap_err();
	let text = format!("{error:#}");
	assert!(text.contains("did not commit"), "{text}");
	assert!(!text.contains("kept failing"), "{text}");
	assert_eq!(fixture.abandoned()?, 5);
	Ok(())
}

#[tokio::test]
async fn capture_outlives_unwritable_status_and_event_files() -> Result<()> {
	let fixture = Fixture::new()?;
	let faults = fixture.faults.clone();
	faults.refuse(Step::Status, usize::MAX);
	faults.refuse(Step::Events, usize::MAX);
	let root = fixture.root().to_owned();
	let reconnect = Timestamp::from_timestamp(1_700_000_000, 0).unwrap();
	let (sent, recovered) = oneshot::channel();
	fixture
		.run(
			move |mut inbox| async move {
				inbox.transition(chrono::Utc::now(), None)?;
				enqueue(&mut inbox, 1..=50)?;
				until(|| Ok(Reader::open(&root)?.latest()? == 50)).await?;
				inbox.transition(reconnect, Some("fixture reconnect"))?;
				inbox.transition(chrono::Utc::now(), None)?;
				enqueue(&mut inbox, 51..=100)?;
				until(|| Ok(Reader::open(&root)?.latest()? == 100)).await?;
				faults.wait(Step::Status, 2).await?;
				assert!(!root.join("listener.json").exists());
				assert!(!root.join("capture-events.jsonl").exists());
				let _ = sent.send(chrono::Utc::now());
				faults.allow(Step::Events);
				faults.allow(Step::Status);
				until(|| Ok(root.join("listener.json").exists())).await
			},
			never,
		)
		.await?;
	fixture.assert_complete(100)?;
	assert_eq!(
		fixture.kinds()?,
		[
			"capture_start",
			"capture_receipt",
			"reconnect",
			"capture_receipt",
			"capture_stop"
		]
	);
	let events = fixture.events()?;
	assert_eq!(events[2]["at"], json!(reconnect));
	let recovered = recovered.await?;
	for event in &events[..4] {
		let at: Timestamp = serde_json::from_value(event["at"].clone())?;
		assert!(at < recovered, "{event}");
	}

	// Files that never come back do not matter to capture either.
	let fixture = Fixture::new()?;
	fixture.faults.refuse(Step::Status, usize::MAX);
	fixture.faults.refuse(Step::Events, usize::MAX);
	let root = fixture.root().to_owned();
	fixture
		.run(
			move |mut inbox| async move {
				inbox.transition(chrono::Utc::now(), None)?;
				enqueue(&mut inbox, 1..=50)?;
				until(|| Ok(Reader::open(&root)?.latest()? == 50)).await
			},
			never,
		)
		.await?;
	fixture.assert_complete(50)
}

#[tokio::test]
async fn a_rejected_payload_is_retained_once() -> Result<()> {
	let fixture = Fixture::new()?;
	let faults = fixture.faults.clone();
	faults.refuse(Step::Rejected, 2);
	faults.refuse(Step::RejectedWritten, 2);
	let root = fixture.root().to_owned();
	fixture
		.run(
			move |mut inbox| async move {
				enqueue(&mut inbox, 1..=1)?;
				inbox.enqueue(
					b"not zlib".to_vec().into(),
					SystemTime::now(),
					Instant::now(),
				)?;
				enqueue(&mut inbox, 2..=3)?;
				until(|| Ok(Reader::open(&root)?.latest()? == 3)).await
			},
			never,
		)
		.await?;
	assert_eq!(fixture.faults.failures(Step::RejectedWritten), 2);
	fixture.assert_complete(3)?;
	let mut files: Vec<_> = std::fs::read_dir(fixture.root().join("rejected"))?
		.map(|entry| Ok(entry?.path()))
		.collect::<Result<_>>()?;
	files.sort();
	assert_eq!(files.len(), 2, "{files:?}");
	assert_eq!(std::fs::read(&files[1])?, b"not zlib");
	let kinds = fixture.kinds()?;
	assert_eq!(kinds.iter().filter(|kind| *kind == "rejected").count(), 1);
	Ok(())
}

#[tokio::test]
async fn capture_waits_at_its_quota_until_space_is_freed() -> Result<()> {
	let mut fixture = Fixture::new()?;
	fixture.quota = 400;
	let root = fixture.root().to_owned();
	let (sent, freed) = oneshot::channel();
	fixture
		.run(
			move |mut inbox| async move {
				inbox.transition(chrono::Utc::now(), None)?;
				let mut last = 0;
				for n in 1..=100 {
					enqueue(&mut inbox, n..=n)?;
					last = n as u64;
					let mut waiting = false;
					until(|| {
						let status = crate::storage::load::<Value>(&root.join("listener.json"));
						waiting = status.is_ok_and(|status| {
							status["last_storage_error"]
								.as_str()
								.is_some_and(|text| text.contains("LOSS RISK: queue quota reached"))
						});
						Ok(waiting || Reader::open(&root)?.latest()? == last)
					})
					.await?;
					if waiting {
						break;
					}
				}
				// Retention deletes handled messages from another process.
				let Reader::Sqlite(db) = Reader::open(&root)? else {
					unreachable!()
				};
				let deleted = db.execute("DELETE FROM messages WHERE sequence <= 5", [])?;
				assert_eq!(deleted, 5);
				until(|| Ok(Reader::open(&root)?.latest()? == last)).await?;
				let _ = sent.send(last);
				Ok(())
			},
			never,
		)
		.await?;
	let last = freed.await?;
	assert!(last > 5);
	let reader = Reader::open(fixture.root())?;
	assert_eq!(
		reader.raw(last)?,
		format!("{{\"n\":{last}}}\n").into_bytes()
	);
	assert_eq!(
		fixture.kinds()?,
		["capture_start", "capture_receipt", "capture_stop"]
	);
	Ok(())
}

#[tokio::test]
async fn a_refused_start_is_retried() -> Result<()> {
	let fixture = Fixture::new()?;
	fixture.faults.refuse(Step::Lock, 2);
	fixture.faults.refuse(Step::Events, 1);
	let mut refusals = 3;
	let root = fixture.root().to_owned();
	fixture
		.run_with(
			move |lock| {
				if refusals > 0 {
					refusals -= 1;
					return Err(refusal().into());
				}
				Queue::open_locked(lock, Limits::quota(1_000_000))
			},
			move |mut inbox| async move {
				inbox.transition(chrono::Utc::now(), None)?;
				enqueue(&mut inbox, 1..=10)?;
				until(|| Ok(Reader::open(&root)?.latest()? == 10)).await
			},
			never,
		)
		.await?;
	assert_eq!(fixture.faults.failures(Step::Lock), 2);
	fixture.assert_complete(10)?;
	assert_eq!(
		fixture.kinds()?,
		["capture_start", "capture_receipt", "capture_stop"]
	);

	// A volume that stays refused ends the start with the original error.
	let mut fixture = Fixture::new()?;
	fixture.patience = Duration::from_millis(200);
	let error = fixture
		.run_with(
			|_| Err::<Queue, _>(refusal().into()),
			|_| async { unreachable!("nothing may connect") },
			never,
		)
		.await
		.unwrap_err();
	assert!(format!("{error:#}").contains("opening the spool kept failing"));
	assert!(retry::is_transient(&error));
	assert_eq!(fixture.kinds()?, ["capture_failed"]);
	fixture.faults.refuse(Step::Lock, usize::MAX);
	let error = fixture
		.run(|_| async { unreachable!("nothing may connect") }, never)
		.await
		.unwrap_err();
	assert!(format!("{error:#}").contains("taking the capture lock kept failing"));
	Ok(())
}

#[tokio::test]
async fn shutdown_ends_a_refused_start() -> Result<()> {
	let fixture = Fixture::new()?;
	fixture.faults.refuse(Step::Lock, usize::MAX);
	let faults = fixture.faults.clone();
	fixture
		.run(
			|_| async { unreachable!("nothing may connect") },
			async || {
				let _ = faults.wait(Step::Lock, 2).await;
				Ok(())
			},
		)
		.await?;
	let fixture = Fixture::new()?;
	let attempts = Arc::new(AtomicUsize::new(0));
	let seen = Arc::clone(&attempts);
	let mut signaled = false;
	fixture
		.run_with(
			move |_| {
				attempts.fetch_add(1, Relaxed);
				Err::<Queue, _>(refusal().into())
			},
			|_| async { unreachable!("nothing may connect") },
			async || {
				if signaled {
					return std::future::pending().await;
				}
				while seen.load(Relaxed) < 2 {
					tokio::time::sleep(Duration::from_millis(5)).await;
				}
				signaled = true;
				Ok(())
			},
		)
		.await?;
	assert_eq!(fixture.kinds()?, ["capture_stop"]);
	Ok(())
}

#[tokio::test]
async fn shutdown_during_an_outage_drains_or_reports_what_it_abandons() -> Result<()> {
	for recovers in [true, false] {
		let mut fixture = Fixture::new()?;
		fixture.drain_limit = Duration::from_millis(if recovers { 10_000 } else { 400 });
		fixture.faults.refuse(Step::Begin, usize::MAX);
		let faults = fixture.faults.clone();
		let (sent, signal) = oneshot::channel();
		let mut signal = Some(signal);
		let release = fixture.faults.clone();
		let started = Instant::now();
		let result = fixture
			.run(
				move |mut inbox| async move {
					inbox.transition(chrono::Utc::now(), None)?;
					enqueue(&mut inbox, 1..=300)?;
					faults.wait(Step::Begin, 2).await?;
					let _ = sent.send(());
					std::future::pending().await
				},
				async || {
					if let Some(sent) = signal.as_mut() {
						let _ = sent.await;
						signal = None;
						return Ok(());
					}
					// Awaited again while the backlog drains.
					if recovers {
						release.allow(Step::Begin);
					}
					std::future::pending().await
				},
			)
			.await;
		if recovers {
			result?;
			fixture.assert_complete(300)?;
			assert_eq!(fixture.kinds()?.last().unwrap(), "capture_stop");
		} else {
			let text = format!("{:#}", result.unwrap_err());
			assert!(text.contains("drain deadline exceeded"), "{text}");
			assert!(text.contains("storage was still failing"), "{text}");
			assert!(started.elapsed() < DRAIN_LIMIT);
			assert_eq!(fixture.latest()?, 0);
			assert_eq!(fixture.abandoned()?, 300);
			assert_eq!(fixture.kinds()?.last().unwrap(), "capture_failed");
		}
	}
	Ok(())
}

#[test]
fn the_status_file_fits_its_reader() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let mut processor = Processor::new(dir.path(), &"e".repeat(255), 0, 64, usize::MAX);
	let now = chrono::Utc::now();
	processor.last_durable_at = Some(now);
	processor.max_durable_ms = u128::from(u64::MAX);
	processor.usage = Some(Usage {
		bytes: u64::MAX,
		quota: u64::MAX,
	});
	processor
		.outage
		.failed(&"long ".repeat(200), &refusal().into());
	let status = processor.status(&Stats::default(), now);
	// The worker reads at most 4 KiB.
	assert!(status.to_string().len() < 2_048, "{status}");
	assert!(status["storage_retrying_since"].is_string());
	Ok(())
}

#[tokio::test]
async fn abandoned_messages_are_dated_by_the_first_of_them() -> Result<()> {
	// Capture gives up minutes later and possibly on another day.
	let at = |text: &str| text.parse::<Timestamp>().unwrap();
	let first = at("2026-10-30T23:56:00.5Z");
	for (step, stored) in [(Step::Commit, 1), (Step::Rejected, 1)] {
		let mut fixture = Fixture::new()?;
		fixture.patience = Duration::from_millis(100);
		let faults = fixture.faults.clone();
		let root = fixture.root().to_owned();
		fixture
			.run(
				move |mut inbox| async move {
					enqueue(&mut inbox, 1..=stored)?;
					until(|| Ok(Reader::open(&root)?.latest()? == stored as u64)).await?;
					faults.refuse(step, usize::MAX);
					let first_lost = match step {
						Step::Rejected => b"invalid".to_vec(),
						_ => wire(2)?,
					};
					let later = at("2026-10-31T00:01:00Z");
					inbox.enqueue(first_lost.into(), first.into(), Instant::now())?;
					inbox.enqueue(wire(3)?.into(), later.into(), Instant::now())?;
					std::future::pending().await
				},
				never,
			)
			.await
			.unwrap_err();
		assert_eq!(fixture.abandoned()?, 2);
		let events = fixture.events()?;
		let loss = events
			.iter()
			.find(|event| event["kind"] == "capture_loss")
			.context("no loss event")?;
		assert_eq!(at(loss["at"].as_str().unwrap()), first, "{step:?}");
	}
	Ok(())
}

#[test]
fn a_storage_retry_shows_in_the_status_of_hosted_capture() -> Result<()> {
	let fixture = Fixture::new()?;
	let status = CaptureStatus::default();
	let running = Running::start(status.clone());
	let (shared, _incoming) = Shared::with_status(status.clone());
	let mut processor = Processor::new(fixture.root(), "synthetic", 0, 1024, 1024);
	let mut failures = 0;
	processor.persist(&shared, "committing", |_| {
		// The pause after the first failure publishes it.
		let retrying = status.snapshot().storage_retrying_since.is_some();
		assert_eq!(retrying, failures > 0);
		failures += 1;
		if failures < 3 {
			Err(refusal().into())
		} else {
			Ok(())
		}
	})?;
	processor.report(&shared);
	assert!(status.snapshot().storage_retrying_since.is_none());
	let _ = processor.outage.failed("committing", &refusal().into());
	processor.report(&shared);
	assert!(status.snapshot().storage_retrying_since.is_some());
	drop(running);
	assert!(status.snapshot().storage_retrying_since.is_none());
	Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod executable {
	use super::*;
	use crate::executable::tests::{Copy, ROOT, say, wait};
	use std::{fs, os::unix::fs::symlink};

	/// Store ten messages, and receive ten more when the parent has changed the
	/// executable. Their commit waits for a lock, and then is refused as often
	/// as the parent asks.
	#[tokio::test]
	#[ignore = "runs in a copy of the test binary"]
	async fn copy_captures() -> Result<()> {
		let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
			return Ok(());
		};
		let given = |name| fs::read_to_string(root.join(name));
		let refusals = given("refusals")?.parse()?;
		let mut fixture = Fixture::new()?;
		fixture.patience = Duration::from_secs(given("patience")?.parse()?);
		let faults = fixture.faults.clone();
		let spool = fixture.root().to_owned();
		let started = Arc::new(Mutex::new(None));
		let start = Arc::clone(&started);
		let error = fixture
			.run(
				move |mut inbox| async move {
					enqueue(&mut inbox, 1..=10)?;
					until(|| Ok(Reader::open(&spool)?.latest()? == 10)).await?;
					say("ready");
					wait()?;
					let Reader::Sqlite(other) = Reader::open(&spool)? else {
						unreachable!()
					};
					other.execute_batch("BEGIN IMMEDIATE")?;
					enqueue(&mut inbox, 11..=20)?;
					let status = CaptureStatus(Arc::clone(&inbox.shared.stats));
					until(|| Ok(status.snapshot().storage_retrying_since.is_some())).await?;
					faults.refuse(Step::Commit, refusals);
					*start.lock().unwrap() = Some(Instant::now());
					drop(other);
					std::future::pending().await
				},
				never,
			)
			.await
			.unwrap_err();
		let took = started.lock().unwrap().unwrap().elapsed();
		eprintln!("Error: {error:#}");
		let stored = fixture.latest()?;
		fixture.assert_complete(stored)?;
		say(json!({
			"error": format!("{error:#}"), "took_ms": u64::try_from(took.as_millis())?,
			"refused": fixture.faults.failures(Step::Commit), "stored": stored,
			"abandoned": fixture.abandoned().unwrap_or(0), "events": fixture.kinds()?,
		}));
		Ok(())
	}

	#[test]
	fn a_refusal_without_an_executable_ends_capture_soon() -> Result<()> {
		type Change = fn(&Path) -> std::io::Result<()>;
		let remove: Change = |d| fs::remove_dir_all(d.join("old"));
		let repoint: Change = |d| {
			fs::remove_file(d.join("current"))?;
			symlink(d.join("new"), d.join("current"))
		};
		for (change, refusals, patience, refused, stored) in [
			// The last attempt succeeds.
			(remove, 3, 60, 3, 20),
			(remove, usize::MAX, 60, 4, 10),
			// The old build is still there, so capture waits as configured.
			(repoint, usize::MAX, 3, 0, 10),
		] {
			let dir = tempfile::tempdir()?;
			let d = dir.path();
			for build in ["old", "new"] {
				fs::create_dir(d.join(build))?;
				fs::copy(std::env::current_exe()?, d.join(build).join("app"))?;
			}
			symlink(d.join("old"), d.join("current"))?;
			fs::write(d.join("refusals"), refusals.to_string())?;
			fs::write(d.join("patience"), patience.to_string())?;
			let test = "listener::outage_tests::executable::copy_captures";
			let mut copy = Copy::run(&d.join("current/app"), test, d)?;
			assert_eq!(copy.said()?, "ready");
			change(d)?;
			copy.go_on()?;
			let end: Value = serde_json::from_str(&copy.said()?)?;
			assert_eq!(end["stored"], stored, "{end}");
			assert_eq!(end["abandoned"], 20 - stored, "{end}");
			let events = end["events"].as_array().unwrap();
			assert_eq!(events.last().unwrap(), "capture_failed", "{end}");
			let error = end["error"].as_str().unwrap();
			let took = Duration::from_millis(end["took_ms"].as_u64().unwrap());
			if refused == 0 {
				assert!(error.contains("kept failing"), "{end}");
				continue;
			}
			assert_eq!(end["refused"], refused, "{end}");
			assert!(error.contains("running executable was removed"), "{end}");
			assert!(!error.contains('/'), "{end}");
			assert!(took < Duration::from_secs(15), "{end}");
			// Supervisors take these words for a lock of another process.
			let log = fs::read_to_string(d.join("stderr"))?;
			let lines: Vec<_> = log.lines().take_while(|line| !line.is_empty()).collect();
			for line in &lines[lines.len() - 5..] {
				for lock in [
					"database is locked",
					"SQLITE_BUSY",
					"database table is locked",
				] {
					assert!(!line.contains(lock), "{log}");
				}
			}
		}
		Ok(())
	}
}
