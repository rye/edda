//! Opt-in, bounded, serial client-side audio. Tests use fake jobs; never real audio.
#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::{Result, bail};
#[cfg(any(test, target_os = "macos"))]
use edd_announcements::BodyMessage;
#[cfg(any(test, target_os = "macos"))]
use edd_announcements::Continuation;
#[cfg(any(test, target_os = "macos"))]
use serde::{Deserialize, Serialize};
#[cfg(all(unix, any(test, target_os = "macos")))]
use std::fs::File;
use std::{
	collections::{BTreeSet, VecDeque},
	path::PathBuf,
	sync::{Arc, Condvar, Mutex},
};
#[cfg(any(test, target_os = "macos"))]
use std::{
	fs::{self, OpenOptions},
	io::Write,
	time::{Duration, Instant},
};

const MAX_PENDING: usize = 64;
#[cfg(any(test, target_os = "macos"))]
const MAX_LEDGER: usize = 4096;
#[cfg(any(test, target_os = "macos"))]
const AUDIO_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(any(test, target_os = "macos"))]
const NOT_SPOKEN: &str =
	"warning: macOS could not speak an announcement. The next one is tried as usual";

#[derive(Clone, Debug)]
pub(crate) struct Utterance {
	#[cfg(any(test, target_os = "macos"))]
	pub id: String,
	#[cfg(any(test, target_os = "macos"))]
	pub text: String,
	#[cfg(any(test, target_os = "macos"))]
	pub observed_at_unix: u64,
	/// Derived suggestions must remain in the latest eligible-key snapshot.
	pub eligibility_key: Option<String>,
	#[cfg(any(test, target_os = "macos"))]
	pub body: Option<BodyMessage>,
	pub priority: bool,
}

impl From<edd_announcements::Utterance> for Utterance {
	fn from(item: edd_announcements::Utterance) -> Self {
		Self {
			#[cfg(any(test, target_os = "macos"))]
			id: item.id,
			#[cfg(any(test, target_os = "macos"))]
			text: item.text,
			#[cfg(any(test, target_os = "macos"))]
			observed_at_unix: item.observed_at_unix,
			eligibility_key: item.eligibility_key,
			#[cfg(any(test, target_os = "macos"))]
			body: item.body,
			priority: item.priority,
		}
	}
}

#[cfg(any(test, target_os = "macos"))]
#[derive(Default, Serialize, Deserialize)]
struct Ledger {
	attempted: VecDeque<String>,
}

#[derive(Default)]
struct Pending {
	queue: VecDeque<Utterance>,
	eligible: BTreeSet<String>,
	scoring_eligible: BTreeSet<String>,
	stopped: bool,
	continuation_epoch: u64,
}

impl Pending {
	fn enqueue(&mut self, item: Utterance) {
		let alert = item.priority || item.eligibility_key.is_some();
		if self.queue.len() >= MAX_PENDING {
			if let Some(index) = self
				.queue
				.iter()
				.position(|item| !item.priority && item.eligibility_key.is_none())
			{
				self.queue.remove(index);
			} else if alert {
				self.queue.pop_front();
			} else {
				return;
			}
		}
		if alert {
			let index = self
				.queue
				.iter()
				.position(|item| !item.priority && item.eligibility_key.is_none())
				.unwrap_or(self.queue.len());
			self.queue.insert(index, item);
		} else {
			self.queue.push_back(item);
		}
	}
}

#[derive(Default)]
struct Shared {
	pending: Mutex<Pending>,
	changed: Condvar,
}

pub(crate) struct Audio {
	shared: Arc<Shared>,
	thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(any(test, target_os = "macos"))]
trait Job: Send {
	fn finished(&mut self) -> Result<bool>;
	fn cancel(&mut self);
}

#[cfg(any(test, target_os = "macos"))]
trait Sink: Send + 'static {
	fn start(&mut self, text: &str) -> Result<Box<dyn Job>>;
}

#[cfg(target_os = "macos")]
struct MacSpeech {
	words_per_minute: u32,
}
#[cfg(target_os = "macos")]
impl Sink for MacSpeech {
	fn start(&mut self, text: &str) -> Result<Box<dyn Job>> {
		let text: String = text.chars().filter(|c| !c.is_control()).take(400).collect();
		let child = std::process::Command::new("/usr/bin/say")
			.arg("-r")
			.arg(self.words_per_minute.to_string())
			.arg(text)
			.stdin(std::process::Stdio::null())
			.stdout(std::process::Stdio::null())
			.stderr(std::process::Stdio::null())
			.spawn()
			.context("start macOS speech")?;
		Ok(Box::new(MacJob(Some(child))))
	}
}
#[cfg(target_os = "macos")]
struct MacJob(Option<std::process::Child>);
#[cfg(target_os = "macos")]
impl Job for MacJob {
	fn finished(&mut self) -> Result<bool> {
		let Some(child) = self.0.as_mut() else {
			return Ok(true);
		};
		let Some(status) = child.try_wait()? else {
			return Ok(false);
		};
		self.0.take();
		if !status.success() {
			bail!("macOS speech failed");
		}
		Ok(true)
	}
	fn cancel(&mut self) {
		if let Some(mut child) = self.0.take() {
			let _ = child.kill();
			let _ = child.wait();
		}
	}
}
#[cfg(target_os = "macos")]
impl Drop for MacJob {
	fn drop(&mut self) {
		self.cancel();
	}
}

#[cfg(any(test, target_os = "macos"))]
fn eligible(item: &Utterance, state: &Pending) -> bool {
	!state.stopped
		&& item
			.eligibility_key
			.as_ref()
			.is_none_or(|key| state.eligible.contains(key) || state.scoring_eligible.contains(key))
}

#[cfg(any(test, target_os = "macos"))]
fn drive(job: &mut dyn Job, shared: &Shared, item: &Utterance, timeout: Duration) -> Result<bool> {
	let started = Instant::now();
	loop {
		let allowed = shared
			.pending
			.lock()
			.is_ok_and(|state| eligible(item, &state));
		if !allowed || started.elapsed() >= timeout {
			job.cancel();
			return Ok(false);
		}
		match job.finished() {
			Ok(true) => return Ok(true),
			Ok(false) => std::thread::sleep(Duration::from_millis(50)),
			Err(error) => {
				job.cancel();
				return Err(error);
			}
		}
	}
}

#[cfg(any(test, target_os = "macos"))]
fn persist(path: &std::path::Path, ledger: &Ledger) -> Result<()> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent)?;
	}
	let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
	let mut file = OpenOptions::new()
		.create_new(true)
		.write(true)
		.open(&temporary)?;
	serde_json::to_writer(&mut file, ledger)?;
	file.flush()?;
	file.sync_all()?;
	drop(file);
	fs::rename(&temporary, path)?;
	#[cfg(unix)]
	if let Some(parent) = path.parent() {
		File::open(parent)?.sync_all()?;
	}
	Ok(())
}

#[cfg(any(test, target_os = "macos"))]
impl Ledger {
	fn load(path: &std::path::Path) -> Result<Self> {
		if !path.exists() {
			return Ok(Self::default());
		}
		if fs::metadata(path)?.len() > 1024 * 1024 {
			bail!("the file audio-ledger.json in the state directory is too large");
		}
		let mut ledger: Self = serde_json::from_slice(&fs::read(path)?)?;
		ledger.trim();
		Ok(ledger)
	}

	fn trim(&mut self) {
		while self.attempted.len() > MAX_LEDGER {
			self.attempted.pop_front();
		}
	}
}

impl Audio {
	pub(crate) fn mac(
		ledger_path: PathBuf,
		max_age: u64,
		min_seconds: u64,
		words_per_minute: u32,
	) -> Result<Self> {
		#[cfg(target_os = "macos")]
		{
			Self::start(
				ledger_path,
				max_age,
				min_seconds,
				Box::new(MacSpeech { words_per_minute }),
			)
		}
		#[cfg(not(target_os = "macos"))]
		{
			let _ = (ledger_path, max_age, min_seconds, words_per_minute);
			bail!("--speak works on macOS only");
		}
	}

	#[cfg(any(test, target_os = "macos"))]
	fn start(
		path: PathBuf,
		max_age: u64,
		min_seconds: u64,
		mut sink: Box<dyn Sink>,
	) -> Result<Self> {
		let mut ledger = Ledger::load(&path)?;
		let shared = Arc::new(Shared::default());
		let worker = Arc::clone(&shared);
		let activation = super::now();
		let thread = std::thread::Builder::new()
			.name("edd-events-audio".into())
			.spawn(move || {
				let mut last_attempt: Option<Instant> = None;
				let mut continuation = Continuation::default();
				let mut continuation_epoch = 0;
				loop {
					let Ok(state) = worker.pending.lock() else {
						break;
					};
					let Ok((mut state, _)) = worker.changed.wait_timeout_while(
						state,
						Duration::from_millis(100),
						|state| !state.stopped && state.queue.is_empty(),
					) else {
						break;
					};
					if state.stopped {
						break;
					}
					if state.continuation_epoch != continuation_epoch {
						continuation = Continuation::default();
						continuation_epoch = state.continuation_epoch;
					}
					if last_attempt
						.is_some_and(|last| last.elapsed() < Duration::from_secs(min_seconds))
					{
						drop(state);
						std::thread::sleep(Duration::from_millis(50));
						continue;
					}
					let Some(item) = state.queue.pop_front() else {
						continue;
					};
					let allowed = eligible(&item, &state);
					drop(state);
					let freshness = edd_announcements::Freshness {
						now: super::now(),
						activation,
						max_age,
					};
					if !allowed
						|| !freshness.is_news(item.observed_at_unix)
						|| ledger.attempted.contains(&item.id)
					{
						continue;
					}
					ledger.attempted.push_back(item.id.clone());
					ledger.trim();
					if persist(&path, &ledger).is_err() {
						eprintln!(
							"warning: speech is off from now on, because audio-ledger.json cannot be written in the state directory. Events are still printed"
						);
						break;
					}
					last_attempt = Some(Instant::now());
					if !worker
						.pending
						.lock()
						.is_ok_and(|state| eligible(&item, &state))
					{
						continue;
					}
					// Decide in playback order, after dropped/stale/ineligible items
					// have been skipped. A queued mention has not been heard yet.
					let text = continuation.text(&item.text, item.body.as_ref(), Instant::now());
					if text.is_empty() {
						continue;
					}
					if let Ok(mut job) = sink.start(text) {
						match drive(job.as_mut(), &worker, &item, AUDIO_TIMEOUT) {
							Ok(true) => continuation.record(item.body.as_ref(), Instant::now()),
							Ok(false) => continuation = Continuation::default(),
							Err(_) => {
								continuation = Continuation::default();
								eprintln!("{NOT_SPOKEN}");
							}
						}
					} else {
						continuation = Continuation::default();
						eprintln!("{NOT_SPOKEN}");
					}
				}
				if let Ok(mut state) = worker.pending.lock() {
					state.stopped = true;
				}
			})?;
		Ok(Self {
			shared,
			thread: Some(thread),
		})
	}

	pub(crate) fn offer(&self, item: Utterance) {
		if let Ok(mut state) = self.shared.pending.lock() {
			if state.stopped {
				return;
			}
			state.enqueue(item);
			self.shared.changed.notify_one();
		}
	}

	pub(crate) fn update_eligibility(&self, keys: BTreeSet<String>) {
		if let Ok(mut state) = self.shared.pending.lock() {
			state.eligible = keys;
			self.shared.changed.notify_one();
		}
	}

	pub(crate) fn reset_continuation(&self) {
		if let Ok(mut state) = self.shared.pending.lock() {
			state.continuation_epoch = state.continuation_epoch.wrapping_add(1);
		}
	}

	pub(crate) fn update_scoring_eligibility(&self, keys: BTreeSet<String>) {
		if let Ok(mut state) = self.shared.pending.lock() {
			state.scoring_eligible = keys;
			self.shared.changed.notify_one();
		}
	}
}

impl Drop for Audio {
	fn drop(&mut self) {
		if let Ok(mut state) = self.shared.pending.lock() {
			state.stopped = true;
			self.shared.changed.notify_one();
		}
		if let Some(thread) = self.thread.take() {
			let _ = thread.join();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::atomic::{AtomicBool, Ordering};
	struct FakeJob {
		cancelled: Arc<AtomicBool>,
	}
	impl Job for FakeJob {
		fn finished(&mut self) -> Result<bool> {
			Ok(false)
		}
		fn cancel(&mut self) {
			self.cancelled.store(true, Ordering::SeqCst);
		}
	}
	fn item() -> Utterance {
		Utterance {
			id: "id".into(),
			text: "test".into(),
			observed_at_unix: 100,
			eligibility_key: Some("opportunity:1".into()),
			priority: false,
			body: None,
		}
	}

	#[test]
	fn playback_continues_only_after_a_successfully_spoken_body() {
		struct Finished;
		impl Job for Finished {
			fn finished(&mut self) -> Result<bool> {
				Ok(true)
			}
			fn cancel(&mut self) {}
		}
		struct Capture(std::sync::mpsc::Sender<String>);
		impl Sink for Capture {
			fn start(&mut self, text: &str) -> Result<Box<dyn Job>> {
				self.0.send(text.to_owned()).unwrap();
				if text == "fail" {
					bail!("synthetic failure");
				}
				Ok(Box::new(Finished))
			}
		}
		let path =
			std::env::temp_dir().join(format!("edd-continuation-{}.json", uuid::Uuid::new_v4()));
		let (sender, receiver) = std::sync::mpsc::channel();
		let audio = Audio::start(path.clone(), 120, 0, Box::new(Capture(sender))).unwrap();
		let mut next_id = 0;
		let mut offer = |name: &str, text: &str, followup: &str, stale: bool| {
			next_id += 1;
			audio.offer(Utterance {
				id: format!("test:{next_id}"),
				text: text.into(),
				observed_at_unix: if stale { 0 } else { super::super::now() },
				eligibility_key: None,
				priority: false,
				body: Some(BodyMessage {
					system: "42".into(),
					name: name.into(),
					followup: followup.into(),
				}),
			});
		};
		let receive = || receiver.recv_timeout(Duration::from_secs(2)).unwrap();
		offer("A", "Body A. Rocky.", "Rocky.", false);
		assert_eq!(receive(), "Body A. Rocky.");
		// A stale queued body was never heard and must not replace context.
		offer("B", "Body B. Icy.", "Icy.", true);
		offer(
			"A",
			"Body A. Biological signals: 6.",
			"Biological signals: 6.",
			false,
		);
		assert_eq!(receive(), "Biological signals: 6.");
		// Failed speech clears context, even when its body differs.
		offer("B", "fail", "fail", false);
		assert_eq!(receive(), "fail");
		offer("A", "Body A. Landable.", "Landable.", false);
		assert_eq!(receive(), "Body A. Landable.");
		audio.reset_continuation();
		offer(
			"A",
			"Body A. Geological signals: 3.",
			"Geological signals: 3.",
			false,
		);
		assert_eq!(receive(), "Body A. Geological signals: 3.");
		drop(audio);
		fs::remove_file(path).unwrap();
	}

	#[test]
	fn exploration_alerts_precede_routine_speech_and_survive_overflow() {
		let mut pending = Pending::default();
		let mut routine = item();
		routine.eligibility_key = None;
		for index in 0..MAX_PENDING {
			routine.id = format!("routine:{index}");
			pending.enqueue(routine.clone());
		}
		pending.enqueue(item());
		let mut second = item();
		second.id = "second alert".into();
		pending.enqueue(second);
		pending.enqueue(routine.clone());
		assert_eq!(pending.queue.len(), MAX_PENDING);
		assert_eq!(pending.queue[0].id, "id");
		assert_eq!(pending.queue[1].id, "second alert");
		pending.queue.clear();
		for _ in 0..MAX_PENDING {
			pending.enqueue(item());
		}
		pending.enqueue(routine);
		assert!(
			pending
				.queue
				.iter()
				.all(|item| item.eligibility_key.is_some())
		);
	}

	#[test]
	fn removed_opportunity_and_timeout_kill_owned_audio_job() {
		let shared = Shared::default();
		let cancelled = Arc::new(AtomicBool::new(false));
		let mut job = FakeJob {
			cancelled: Arc::clone(&cancelled),
		};
		drive(&mut job, &shared, &item(), Duration::from_secs(1)).unwrap();
		assert!(cancelled.load(Ordering::SeqCst));
		cancelled.store(false, Ordering::SeqCst);
		shared
			.pending
			.lock()
			.unwrap()
			.eligible
			.insert("opportunity:1".into());
		drive(&mut job, &shared, &item(), Duration::ZERO).unwrap();
		assert!(cancelled.load(Ordering::SeqCst));
	}
}
