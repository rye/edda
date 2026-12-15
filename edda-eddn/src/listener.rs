use crate::{
	Config, decompress,
	events::{EventLog, Rejected},
	executable,
	retry::{self, ExecutableGone, Gate, Outage, Step},
	spool::{CaptureLock, Queue, Record, Usage},
	storage::atomic,
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
	path::{Path, PathBuf},
	pin::Pin,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::Relaxed},
		mpsc::{self, RecvTimeoutError},
	},
	time::{Duration, Instant, SystemTime},
};
use tokio::sync::oneshot;
use zeromq::{Socket, SocketRecv, ZmqMessage};

const BATCH_RECORDS: usize = 128;
const BATCH_BYTES: usize = 16 * 1024 * 1024;
const BATCH_WAIT: Duration = Duration::from_millis(25);
const DRAIN_LIMIT: Duration = Duration::from_secs(30);
/// The part of [`DRAIN_LIMIT`] left for an attempt that is already running and
/// for the final event records. SQLite itself repeats a refused read lock for up
/// to ten seconds, and nothing can interrupt it.
const DRAIN_RESERVE: Duration = Duration::from_secs(12);
/// How long the final event records are retried.
const FINAL_EVENTS: Duration = Duration::from_secs(1);
/// Percentage of the receive buffer at which an outage ends capture.
const FULL_PERCENT: usize = 75;
/// How often a pause looks for shutdown and a full buffer.
const PAUSE_SLICE: Duration = Duration::from_millis(20);
/// How long an unreadable status file may delay the start.
const STATUS_PATIENCE: Duration = Duration::from_secs(5);
type Timestamp = chrono::DateTime<chrono::Utc>;
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
const STATUS_LOG_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Stats {
	retry: Mutex<RetryStatus>,
	running: AtomicBool,
	connected: AtomicBool,
	last_frame_ms: AtomicI64,
	loss_events: AtomicUsize,
	queued_bytes: AtomicUsize,
	high_water_bytes: AtomicUsize,
	total_dropped_messages: AtomicUsize,
	dropped_messages: AtomicUsize,
	closed_input_drops: AtomicUsize,
	processor_drops: AtomicUsize,
	cancelled: AtomicBool,
}

impl Stats {
	fn begin_attempt(&self) {
		self.cancelled.store(false, Relaxed);
		self.queued_bytes.store(0, Relaxed);
		self.high_water_bytes.store(0, Relaxed);
		self.dropped_messages.store(0, Relaxed);
		self.closed_input_drops.store(0, Relaxed);
		self.processor_drops.store(0, Relaxed);
	}

	fn record_drop(&self, attempt_counter: &AtomicUsize) {
		attempt_counter.fetch_add(1, Relaxed);
		self.total_dropped_messages.fetch_add(1, Relaxed);
	}
}

/// Read capture telemetry without accessing the spool or blocking on its writer.
#[derive(Clone, Default)]
pub struct CaptureStatus(Arc<Stats>);

#[derive(Clone, Default)]
struct RetryStatus {
	failed: bool,
	last_error: Option<String>,
	restarts: usize,
	next_retry_at: Option<Timestamp>,
	storage_retrying_since: Option<Timestamp>,
}

#[derive(Debug, serde::Serialize)]
pub struct Snapshot {
	pub running: bool,
	pub connected: bool,
	pub last_frame_at: Option<Timestamp>,
	pub channel_depth_bytes: usize,
	pub dropped_messages: usize,
	pub loss_events: usize,
	pub failed: bool,
	pub last_error: Option<String>,
	pub restarts: usize,
	pub next_retry_at: Option<Timestamp>,
	/// Start of the storage failure that running capture is waiting out.
	pub storage_retrying_since: Option<Timestamp>,
}

impl CaptureStatus {
	/// # Panics
	/// Panics if the capture status lock is poisoned.
	#[must_use]
	pub fn snapshot(&self) -> Snapshot {
		let stats = &self.0;
		let last_frame_ms = stats.last_frame_ms.load(Relaxed);
		let retry = stats.retry.lock().unwrap().clone();
		Snapshot {
			running: stats.running.load(Relaxed),
			connected: stats.connected.load(Relaxed),
			last_frame_at: (last_frame_ms != 0)
				.then(|| Timestamp::from_timestamp_millis(last_frame_ms))
				.flatten(),
			channel_depth_bytes: stats.queued_bytes.load(Relaxed),
			dropped_messages: stats.total_dropped_messages.load(Relaxed),
			loss_events: stats.loss_events.load(Relaxed),
			failed: retry.failed,
			last_error: retry.last_error,
			restarts: retry.restarts,
			next_retry_at: retry.next_retry_at,
			storage_retrying_since: retry.storage_retrying_since,
		}
	}
	/// Publish failure information for a host that supervises capture.
	///
	/// # Panics
	/// Panics if the capture status lock is poisoned.
	pub fn retry_scheduled(&self, error: String, next_retry_at: Timestamp) {
		let mut status = self.0.retry.lock().unwrap();
		status.failed = true;
		status.last_error = Some(error);
		status.next_retry_at = Some(next_retry_at);
	}

	/// # Panics
	/// Panics if the capture status lock is poisoned.
	pub fn retry_started(&self) {
		let mut status = self.0.retry.lock().unwrap();
		status.failed = false;
		status.restarts += 1;
		status.next_retry_at = None;
	}

	/// # Panics
	/// Panics if the capture status lock is poisoned.
	pub fn retry_cancelled(&self) {
		self.0.retry.lock().unwrap().next_retry_at = None;
	}
}

/// A sink commits ordered, validated records on the processing thread.
pub trait Sink: Send + 'static {
	/// Commit the batch to the sink. After an error that may pass, capture
	/// hands over the same batch again; a sink must not store it twice if the
	/// failed call did commit it.
	///
	/// # Errors
	/// Returns an error if the batch cannot be committed.
	fn write_batch(&mut self, records: &[Record]) -> Result<()>;

	/// Stored bytes and their limit, as of the last write attempt.
	fn usage(&self) -> Option<Usage> {
		None
	}

	/// Return the last retained receipt before capture started, if available.
	///
	/// # Errors
	/// Returns an error if the retained receipts cannot be read.
	fn last_capture_before(&self, _at: Timestamp) -> Result<Option<Timestamp>> {
		Ok(None)
	}
}

impl Sink for Queue {
	fn write_batch(&mut self, records: &[Record]) -> Result<()> {
		self.push_batch(records).map(|_| ())
	}

	fn usage(&self) -> Option<Usage> {
		Some(Queue::usage(self))
	}

	fn last_capture_before(&self, at: Timestamp) -> Result<Option<Timestamp>> {
		Queue::last_capture_before(self, at)
	}
}

#[derive(Default)]
struct Lifecycle {
	connected: Option<Timestamp>,
	reconnect: Option<(Timestamp, &'static str)>,
	first_reconnect: Option<(Timestamp, &'static str)>,
	reconnects: usize,
}

struct Handoff {
	sender: Option<mpsc::Sender<Input>>,
	lifecycle: Lifecycle,
	drop_times: Option<(Timestamp, Timestamp)>,
	failure: Option<String>,
	// The processor stores what it has, and then ends capture with an error.
	finishing: bool,
	// The capture task unwound and left the processor as the last lock holder.
	orphaned: bool,
}

struct Shared {
	stats: Arc<Stats>,
	handoff: Mutex<Handoff>,
}

impl Shared {
	fn with_status(status: CaptureStatus) -> (Arc<Self>, mpsc::Receiver<Input>) {
		let (sender, incoming) = mpsc::channel();
		(
			Arc::new(Self {
				stats: status.0,
				handoff: Mutex::new(Handoff {
					sender: Some(sender),
					lifecycle: Lifecycle::default(),
					drop_times: None,
					failure: None,
					finishing: false,
					orphaned: false,
				}),
			}),
			incoming,
		)
	}

	fn close(&self, failure: Option<String>) {
		let mut handoff = self.handoff.lock().unwrap();
		if let Some(failure) = failure {
			handoff.failure.get_or_insert(failure);
			self.stats.cancelled.store(true, Relaxed);
		}
		handoff.sender.take();
	}

	/// Stop receiving without giving up what was received. Returns whether
	/// input was open.
	fn finish(&self) -> bool {
		let mut handoff = self.handoff.lock().unwrap();
		handoff.finishing = true;
		handoff.sender.take().is_some()
	}
}

/// Close capture input if the capture task unwinds. The processor still
/// holds the spool lock, so it drains what it received, records the failure,
/// and exits instead of waiting for input that can no longer arrive.
struct CloseInputOnPanic(Arc<Shared>);

impl Drop for CloseInputOnPanic {
	fn drop(&mut self) {
		if !std::thread::panicking() {
			return;
		}
		let mut handoff = self
			.0
			.handoff
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		handoff
			.failure
			.get_or_insert_with(|| "capture task panicked; possible loss".into());
		handoff.orphaned = true;
		handoff.sender.take();
	}
}

/// Report a stopped capture once its thread finishes, including after a panic.
struct Running(CaptureStatus);

impl Running {
	fn start(status: CaptureStatus) -> Self {
		status.0.running.store(true, Relaxed);
		Self(status)
	}
}

impl Drop for Running {
	fn drop(&mut self) {
		self.0.0.connected.store(false, Relaxed);
		self.0.0.running.store(false, Relaxed);
		if let Ok(mut status) = self.0.0.retry.lock() {
			status.storage_retrying_since = None;
		}
	}
}

/// Whether a message uses one of EDDN's `*/test` schemas. Nothing projects
/// those, so capture discards them instead of spooling them.
fn is_test(envelope: &serde_json::Value) -> bool {
	envelope["$schemaRef"].as_str().is_some_and(|schema| {
		schema
			.trim_end_matches('#')
			.strip_prefix("https://eddn.edcd.io/schemas/")
			.is_some_and(|schema| schema.ends_with("/test"))
	})
}

struct Frame {
	message: ZmqMessage,
	oversized: bool,
	received_at: SystemTime,
	received: Instant,
	charge: usize,
}

enum Input {
	Frame(Frame),
	Lifecycle,
}

struct Inbox {
	shared: Arc<Shared>,
	byte_limit: usize,
	record_bound: usize,
}

impl Inbox {
	fn enqueue(
		&mut self,
		mut message: ZmqMessage,
		received_at: SystemTime,
		received: Instant,
	) -> Result<()> {
		let at = Timestamp::from(received_at);
		self.shared
			.stats
			.last_frame_ms
			.store(at.timestamp_millis(), Relaxed);
		let charge = |message: &ZmqMessage| {
			message.iter().fold(size_of::<Input>(), |bytes, part| {
				bytes
					.saturating_add(part.len())
					.saturating_add(size_of_val(part))
			})
		};
		let mut bytes = charge(&message);
		let oversized = bytes > self.byte_limit;
		if oversized {
			// Copy only the diagnostic prefix, so a Bytes slice cannot pin
			// the oversized transport allocation in the application queue.
			let prefix = message.get(0).map_or_else(Vec::new, |part| {
				part[..part.len().min(self.record_bound)].to_vec()
			});
			message = prefix.into();
			bytes = charge(&message);
		}
		let mut handoff = self.shared.handoff.lock().unwrap();
		let stats = &self.shared.stats;
		if handoff.sender.is_none() {
			stats.record_drop(&stats.closed_input_drops);
			if handoff.finishing {
				return Ok(());
			}
			anyhow::bail!("capture input closed");
		}
		let depth = stats.queued_bytes.load(Relaxed);
		if bytes > self.byte_limit - depth {
			handoff.drop_times.get_or_insert((at, at)).1 = at;
			stats.record_drop(&stats.dropped_messages);
			return Ok(());
		}
		let previous = stats.queued_bytes.fetch_add(bytes, Relaxed);
		stats.high_water_bytes.fetch_max(previous + bytes, Relaxed);
		if handoff
			.sender
			.as_ref()
			.unwrap()
			.send(Input::Frame(Frame {
				message,
				oversized,
				received_at,
				received,
				charge: bytes,
			}))
			.is_err()
		{
			stats.queued_bytes.fetch_sub(bytes, Relaxed);
			stats.record_drop(&stats.processor_drops);
			anyhow::bail!("capture processor exited");
		}
		Ok(())
	}

	fn transition(&self, at: Timestamp, reason: Option<&'static str>) -> Result<()> {
		let mut handoff = self.shared.handoff.lock().unwrap();
		let new_marker =
			handoff.lifecycle.connected.is_none() && handoff.lifecycle.reconnect.is_none();
		self.shared.stats.connected.store(reason.is_none(), Relaxed);
		if let Some(reason) = reason {
			self.shared.stats.loss_events.fetch_add(1, Relaxed);
			handoff
				.lifecycle
				.first_reconnect
				.get_or_insert((at, reason));
			handoff.lifecycle.reconnect = Some((at, reason));
			handoff.lifecycle.reconnects += 1;
		} else {
			handoff.lifecycle.connected = Some(at);
		}
		// Coalesce transitions during a stall behind a single channel marker.
		if new_marker && let Some(send) = &handoff.sender {
			send.send(Input::Lifecycle)
				.ok()
				.context("capture processor exited")?;
		}
		Ok(())
	}
}

async fn receive_one(socket: &mut zeromq::SubSocket, inbox: &mut Inbox) -> Result<bool> {
	// FairQueue can have multiple ready messages without yielding to Tokio.
	tokio::task::yield_now().await;
	let Ok(message) = socket.recv().await else {
		return Ok(false);
	};
	inbox.enqueue(message, SystemTime::now(), Instant::now())?;
	Ok(true)
}

async fn receive(endpoint: &str, inbox: &mut Inbox) -> Result<()> {
	let mut delay = 1;
	loop {
		let mut socket = zeromq::SubSocket::new();
		let setup = tokio::time::timeout(Duration::from_secs(30), async {
			socket.connect(endpoint).await?;
			socket.subscribe("").await
		})
		.await;
		let reason = if matches!(setup, Ok(Ok(()))) {
			inbox.transition(chrono::Utc::now(), None)?;
			while let Ok(result) =
				tokio::time::timeout(Duration::from_secs(120), receive_one(&mut socket, inbox))
					.await
			{
				if !result? {
					break;
				}
				delay = 1;
			}
			"receive error or 120s silence; possible loss"
		} else {
			"connection failed; possible loss"
		};
		let at = chrono::Utc::now();
		drop(socket);
		inbox.transition(at, Some(reason))?;
		tokio::time::sleep(Duration::from_secs(delay)).await;
		delay = (delay * 2).min(60);
	}
}

type Monitor = Pin<Box<dyn Future<Output = Result<()>>>>;
type Admission = Box<dyn FnOnce(oneshot::Sender<()>) -> Monitor + Send>;

pub struct Listener {
	config: Config,
	status: CaptureStatus,
	admission: Admission,
}

impl Listener {
	/// # Errors
	/// Returns an error if the spool root or record bound is invalid.
	pub fn new(config: Config) -> Result<Self> {
		ensure!(
			!config.spool_root.as_os_str().is_empty(),
			"EDDN spool_root is required"
		);
		ensure!(
			(1..=256 * 1024 * 1024).contains(&config.max_record_bytes),
			"invalid record bound"
		);
		ensure!(
			config.storage_retry_seconds <= retry::MAX_PATIENCE_SECONDS,
			"invalid storage retry limit"
		);
		Ok(Self {
			config,
			status: CaptureStatus::default(),
			admission: Box::new(|admit| {
				Box::pin(async {
					let _ = admit.send(());
					std::future::pending().await
				})
			}),
		})
	}

	#[must_use]
	pub fn status(&self) -> CaptureStatus {
		self.status.clone()
	}

	/// Keep a host's status handle across consecutive capture runs.
	#[must_use]
	pub fn with_status(mut self, status: CaptureStatus) -> Self {
		self.status = status;
		self
	}

	/// Set a host-owned admission check and ongoing budget monitor. The monitor
	/// sends admission once and stays active until capture stops or is refused.
	#[must_use]
	pub fn with_admission<F: Future<Output = Result<()>> + 'static>(
		mut self,
		admission: impl FnOnce(oneshot::Sender<()>) -> F + Send + 'static,
	) -> Self {
		self.admission = Box::new(|admit| Box::pin(admission(admit)));
		self
	}

	/// Drive capture until shutdown or failure. The sink is opened on the
	/// processing thread before the socket connects, again if storage refuses
	/// at first. A second shutdown notification during drain abandons the
	/// remaining backlog.
	///
	/// # Errors
	/// Returns an error if capture fails, including an unsuccessful shutdown drain.
	pub async fn run<S: Sink>(
		self,
		open_sink: impl FnMut(&CaptureLock) -> Result<S> + Send + 'static,
		mut shutdown: impl AsyncFnMut() -> std::io::Result<()> + Send + 'static,
	) -> Result<()> {
		let (done, finished) = oneshot::channel();
		// Dropping the host future also requests shutdown on the worker thread.
		let (_cancel, mut cancelled) = oneshot::channel::<()>();
		std::thread::Builder::new()
			.name("eddn-receiver".into())
			.spawn(move || {
				let config = self.config;
				let status = self.status;
				let bound = config.max_record_bytes;
				// Declared before the runtime so it is dropped after the
				// runtime waits for the processor, even while unwinding.
				let running = Running::start(status.clone());
				let result = tokio::runtime::Builder::new_current_thread()
					.enable_all()
					.build()
					.map_err(anyhow::Error::from)
					.and_then(|runtime| {
						runtime.block_on(capture(
							Processor::new(
								&config.spool_root,
								&config.endpoint,
								config.reserve_bytes,
								bound,
								(64 * 1024 * 1024).max(bound + 1024),
							)
							.with_patience(config.storage_patience()),
							open_sink,
							{
								let endpoint = config.endpoint;
								move |mut inbox| async move { receive(&endpoint, &mut inbox).await }
							},
							async || {
								tokio::select! {
									biased;
									result = shutdown() => result,
									_ = &mut cancelled, if !cancelled.is_terminated() => Ok(()),
								}
							},
							self.admission,
							status,
						))
					});
				drop(running);
				let _ = done.send(result);
			})
			.context("start EDDN receiver thread")?;
		finished
			.await
			.context("EDDN receiver thread exited unexpectedly")?
	}
}

async fn capture<R, S, B>(
	mut processor: Processor,
	open_sink: impl FnMut(&CaptureLock) -> Result<S> + Send + 'static,
	receive: impl FnOnce(Inbox) -> R,
	mut shutdown: impl AsyncFnMut() -> std::io::Result<()>,
	budget: impl FnOnce(oneshot::Sender<()>) -> B,
	status: CaptureStatus,
) -> Result<()>
where
	R: Future<Output = Result<()>> + Send + 'static,
	S: Sink,
	B: Future<Output = Result<()>>,
{
	// Hold ownership through final event publication, including after the
	// processor drops the sink. Refused contenders never publish events.
	let Some(capture_lock) = processor.acquire(&mut shutdown).await? else {
		return Ok(());
	};
	let events = processor.events.clone();
	let writer_lock = capture_lock.clone();
	status.0.begin_attempt();
	let byte_limit = processor.byte_limit;
	let record_bound = processor.bound;
	let drain_limit = processor.drain_limit;
	let (shared, incoming) = Shared::with_status(status);
	let _close_input = CloseInputOnPanic(shared.clone());
	let (admit, admitted) = oneshot::channel();
	let (ready, started) = oneshot::channel();
	let mut budget = std::pin::pin!(budget(admit));
	let mut admitted = std::pin::pin!(admitted);
	tokio::select! {
		biased;
		result = &mut budget => {
			if let Err(error) = &result {
				events.record("capture_failed", &format!("{error:#}"));
				events.finish(FINAL_EVENTS);
			}
			return result;
		}
		result = &mut admitted => result.context("capture admission ended")?,
		result = shutdown() => return Ok(result?),
	}

	let worker_shared = shared.clone();
	let mut worker = tokio::task::spawn_blocking(move || {
		let Some(queue) = processor.start(&writer_lock, open_sink, &worker_shared)? else {
			return Ok(());
		};
		let _ = ready.send(());
		processor.run(queue, incoming, &worker_shared)
	});

	let mut receiver = tokio::task::JoinSet::new();
	let outcome = async {
		let read = async {
			started.await.context("capture processor failed to start")?;
			receiver.spawn(receive(Inbox {
				shared: shared.clone(),
				byte_limit,
				record_bound,
			}));
			receiver
				.join_next()
				.await
				.context("missing receive task")?
				.context("capture receive task failed")?
		};
		let stopped = tokio::select! {
			biased;
			result = &mut worker => return result?,
			result = &mut budget => result.and_then(|()| Err(anyhow::anyhow!("capture budget monitor exited"))),
			result = read => result,
			result = shutdown() => result.map_err(Into::into),
		};
		shared.stats.connected.store(false, Relaxed);
		let failure = stopped.as_ref().err().filter(|error| {
			// What was received can still be stored.
			error.downcast_ref::<ExecutableGone>().is_none()
		});
		shared.close(failure.map(|error| format!("{error:#}")));
		receiver.shutdown().await;
		if let Err(error) = stopped {
			worker.await??;
			return Err(error);
		}

		let forced: Result<()> = tokio::select! {
			biased;
			result = &mut worker => return result?,
			result = &mut budget => result.and_then(|()| Err(anyhow::anyhow!("capture budget monitor exited"))),
			result = shutdown() => {
				result.map_err(anyhow::Error::from).and_then(|()| Err(anyhow::anyhow!("second operator interrupt")))
			}
			() = tokio::time::sleep(drain_limit) => Err(anyhow::anyhow!("capture drain deadline exceeded")),
		};
		if let Err(error) = forced {
			shared.close(Some(format!("{error:#}")));
			eprintln!("EDDN capture drain cancelled: {error:#}");
			worker.await??;
			return Err(error);
		}
		worker.await?
	}.await;
	shared.close(None);
	receiver.shutdown().await;
	report_receive_losses(&events, &shared.stats);
	match &outcome {
		Ok(()) => events.record("capture_stop", "operator interrupt"),
		Err(error) => events.record("capture_failed", &format!("{error:#}")),
	}
	events.finish(FINAL_EVENTS);
	drop(capture_lock);
	outcome
}

fn report_receive_losses(events: &EventLog, stats: &Stats) {
	for (reason, drops) in [
		("received after input closed", &stats.closed_input_drops),
		("capture processor exited", &stats.processor_drops),
	] {
		let dropped = drops.load(Relaxed);
		if dropped > 0 {
			stats.loss_events.fetch_add(1, Relaxed);
			events.record(
				"capture_loss",
				&format!("{reason}: dropped_messages={dropped}"),
			);
		}
	}
}

/// Received messages that will not be stored.
#[derive(Default)]
struct Abandoned {
	queued: usize,
	bytes: usize,
	oldest: Option<Timestamp>,
}

impl Abandoned {
	fn add(&mut self, charge: usize, received_at: SystemTime) {
		self.queued += 1;
		self.bytes += charge;
		self.received(received_at.into());
	}
	fn received(&mut self, at: Timestamp) {
		self.oldest = Some(self.oldest.map_or(at, |oldest| oldest.min(at)));
	}
}

struct Processor {
	root: PathBuf,
	endpoint: String,
	reserve: u64,
	bound: usize,
	byte_limit: usize,
	started_at: Option<chrono::DateTime<chrono::Utc>>,
	recovery_after: Option<Timestamp>,
	last_durable_at: Option<Timestamp>,
	reported_drops: usize,
	last_batch_size: usize,
	max_batch_size: usize,
	max_durable_ms: u128,
	events: Arc<EventLog>,
	gate: Gate,
	outage: Outage,
	usage: Option<Usage>,
	/// Input is flowing, so a closed channel means drain rather than stop.
	capturing: bool,
	report_at: Instant,
	status_failure: Option<Instant>,
	last_rejected: i64,
	drain_limit: Duration,
}

impl Processor {
	fn new(root: &Path, endpoint: &str, reserve: u64, bound: usize, byte_limit: usize) -> Self {
		Self {
			root: root.to_owned(),
			endpoint: endpoint.to_owned(),
			reserve,
			bound,
			byte_limit,
			started_at: None,
			recovery_after: None,
			last_durable_at: None,
			reported_drops: 0,
			last_batch_size: 0,
			max_batch_size: 0,
			max_durable_ms: 0,
			events: Arc::new(EventLog::new(root, Gate::default())),
			gate: Gate::default(),
			outage: Outage::new(
				"EDDN capture",
				Duration::from_secs(retry::DEFAULT_PATIENCE_SECONDS),
			),
			usage: None,
			capturing: false,
			report_at: Instant::now() + STATUS_INTERVAL,
			status_failure: None,
			last_rejected: 0,
			drain_limit: DRAIN_LIMIT.saturating_sub(DRAIN_RESERVE),
		}
	}

	fn with_patience(mut self, patience: Duration) -> Self {
		self.outage = Outage::new("EDDN capture", patience);
		self
	}

	#[cfg(test)]
	fn with_faults(mut self, gate: Gate) -> Self {
		self.events = Arc::new(EventLog::new(&self.root, gate.clone()));
		self.gate = gate;
		self
	}

	/// Take the capture lock, or `None` if shutdown comes first. Another owner
	/// refuses at once; only a failure to look is retried.
	async fn acquire(
		&mut self,
		shutdown: &mut impl AsyncFnMut() -> std::io::Result<()>,
	) -> Result<Option<CaptureLock>> {
		const WHAT: &str = "taking the capture lock";
		loop {
			let attempt = self
				.gate
				.pass(Step::Lock)
				.map_err(Into::into)
				.and_then(|()| CaptureLock::acquire(&self.root));
			let error = match attempt {
				Ok(lock) => {
					self.outage.recovered();
					return Ok(Some(lock));
				}
				Err(error) => error,
			};
			let Some(delay) = self.outage.failed(WHAT, &error) else {
				return Err(self.outage.explain(WHAT, error));
			};
			tokio::select! {
				biased;
				result = shutdown() => {
					result?;
					return Ok(None);
				}
				() = tokio::time::sleep(delay) => {}
			}
		}
	}

	/// Open the sink and record the start, or `None` if capture was told to
	/// stop first. Nothing has been received yet, so nothing is abandoned.
	fn start<S: Sink>(
		&mut self,
		lock: &CaptureLock,
		mut open_sink: impl FnMut(&CaptureLock) -> Result<S>,
		shared: &Shared,
	) -> Result<Option<S>> {
		let opened = self.persist(shared, "opening the spool", |this| {
			let queue = open_sink(lock)?;
			this.record_start(&queue)?;
			Ok(queue)
		});
		match opened {
			Ok(queue) => {
				self.usage = queue.usage();
				Ok(Some(queue))
			}
			Err(_) if !shared.stats.cancelled.load(Relaxed) && self.stopping(shared) => Ok(None),
			Err(error) => Err(error),
		}
	}

	fn stopping(&self, shared: &Shared) -> bool {
		shared.stats.cancelled.load(Relaxed)
			|| (!self.capturing && shared.handoff.lock().unwrap().sender.is_none())
	}

	fn buffer_full(&self, shared: &Shared) -> bool {
		shared.stats.queued_bytes.load(Relaxed) >= self.byte_limit / 100 * FULL_PERCENT
	}

	/// Repeat a storage operation while its failures may pass. Reception goes
	/// on meanwhile and fills the receive buffer.
	///
	/// Exiting discards that buffer, and only helps when a new process would
	/// fare better, so it waits for the configured patience. It comes earlier
	/// if the buffer is nearly full: the messages lost by then would soon be
	/// lost to overflow anyway.
	fn persist<T>(
		&mut self,
		shared: &Shared,
		what: &str,
		mut attempt: impl FnMut(&mut Self) -> Result<T>,
	) -> Result<T> {
		loop {
			let error = match attempt(self) {
				Ok(value) => {
					self.outage.recovered();
					return Ok(value);
				}
				Err(error) => error,
			};
			let Some(delay) = self.outage.failed(what, &error) else {
				return Err(self.outage.explain(what, error));
			};
			if self.outage.attempts() == 1 {
				self.report_at = Instant::now();
			}
			let until = Instant::now() + delay;
			loop {
				if self.stopping(shared) {
					return Err(error.context(format!("stopped while {what} was failing")));
				}
				// One quick retry comes first, whatever the buffer holds.
				if self.outage.attempts() > 1 && self.buffer_full(shared) {
					return Err(self.outage.explain(what, error).context(format!(
						"receive buffer reached {FULL_PERCENT}% of its limit during a storage outage"
					)));
				}
				self.report_if_due(shared);
				let left = until.saturating_duration_since(Instant::now());
				if left.is_zero() {
					break;
				}
				std::thread::sleep(left.min(PAUSE_SLICE));
			}
		}
	}

	fn report_losses(&mut self, shared: &Shared) {
		if shared.stats.dropped_messages.load(Relaxed) > self.reported_drops {
			let mut handoff = shared.handoff.lock().unwrap();
			let total = shared.stats.dropped_messages.load(Relaxed);
			let now = chrono::Utc::now();
			let (first, last) = handoff.drop_times.take().unwrap_or((now, now));
			drop(handoff);
			shared.stats.loss_events.fetch_add(1, Relaxed);
			self.events.record_at(
				"capture_loss",
				&format!(
					"receive buffer overflow: dropped_messages={} total_dropped_messages={total}",
					total - self.reported_drops,
				),
				first,
				None,
			);
			self.reported_drops = total;
			self.recovery_after = Some(self.recovery_after.map_or(last, |at| at.max(last)));
		}
	}

	fn report_if_due(&mut self, shared: &Shared) {
		if Instant::now() >= self.report_at {
			self.report(shared);
		}
	}

	/// Publish losses, pending events and the status file. None of them can
	/// stop capture: failures are logged and retried at the next interval.
	fn report(&mut self, shared: &Shared) {
		self.report_at = Instant::now() + STATUS_INTERVAL;
		self.report_losses(shared);
		if let Err(error) = self.events.flush() {
			self.outage.note("writing capture-events.jsonl", &error);
		}
		shared.stats.retry.lock().unwrap().storage_retrying_since = self.outage.since();
		let Some(started_at) = self.started_at else {
			return;
		};
		let written = self
			.gate
			.pass(Step::Status)
			.map_err(Into::into)
			.and_then(|()| {
				atomic(
					&self.root.join("listener.json"),
					&self.status(&shared.stats, started_at),
				)
			});
		match written {
			Ok(()) => {
				if self.status_failure.take().is_some() {
					eprintln!("listener.json is writable again");
				}
			}
			Err(error) => {
				self.outage.note("writing listener.json", &error);
				if self
					.status_failure
					.is_none_or(|at| at.elapsed() >= STATUS_LOG_INTERVAL)
				{
					self.status_failure = Some(Instant::now());
					eprintln!(
						"warning: listener.json cannot be written; capture continues: {error:#}{}",
						if retry::is_refusal(&error) && executable::is_gone() {
							"; the running executable was removed or replaced; restart needed"
						} else {
							""
						}
					);
				}
			}
		}
	}

	fn status(&self, stats: &Stats, started_at: Timestamp) -> serde_json::Value {
		let last = self.outage.last();
		json!({
			"started_at": started_at, "endpoint": self.endpoint,
			"channel_byte_limit": self.byte_limit,
			"channel_depth_bytes": stats.queued_bytes.load(Relaxed),
			"channel_high_water_bytes": stats.high_water_bytes.load(Relaxed),
			"channel_dropped_messages": self.reported_drops,
			"last_batch_records": self.last_batch_size,
			"max_batch_records": self.max_batch_size,
			"max_receive_to_durable_ms": self.max_durable_ms,
			"last_durable_at": self.last_durable_at,
			"queue_bytes": self.usage.map(|usage| usage.quota),
			"spool_bytes": self.usage.map(|usage| usage.bytes),
			"storage_retries": self.outage.retries(),
			"storage_retrying_since": self.outage.since(),
			"last_storage_error": last.map(|(text, _)| text),
			"last_storage_error_at": last.map(|(_, at)| at),
		})
	}

	// Queue cleanup can remove the spool tail before an unclean restart. The
	// status file carries the newest durable receipt time forward instead.
	fn record_start(&mut self, queue: &impl Sink) -> Result<()> {
		let at = chrono::Utc::now();
		let retained = queue.last_capture_before(at)?;
		let reported = match std::fs::read(self.root.join("listener.json")) {
			Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
				.ok()
				.and_then(|status| serde_json::from_value(status["last_durable_at"].clone()).ok())
				.filter(|&time: &Timestamp| time < at),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
			Err(error) => {
				let error = anyhow::Error::from(error).context("read listener.json");
				if retry::is_transient(&error) && self.outage.elapsed() < STATUS_PATIENCE {
					return Err(error);
				}
				eprintln!("warning: the last durable receipt time may be too early: {error:#}");
				None
			}
		};
		self.last_durable_at = retained.max(reported);
		self.events.record_at(
			"capture_start",
			"possible gap since prior capture; reconciliation required",
			at,
			self.last_durable_at,
		);
		self.recovery_after = Some(at);
		Ok(())
	}

	fn confirm_recovery(&mut self, shared: &Shared, batch: &[Record]) {
		self.report_losses(shared);
		if let Some(after) = self.recovery_after
			&& let Some(record) = batch.iter().find(|record| record.captured_at >= after)
		{
			self.events.record_at(
				"capture_receipt",
				"first durable receipt after interruption",
				record.captured_at,
				None,
			);
			self.recovery_after = None;
		}
	}

	fn retain_rejected(&mut self, shared: &Shared, data: &[u8], error: &str) -> Result<()> {
		let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
		self.last_rejected = now.max(self.last_rejected + 1);
		let rejected = Rejected {
			name: self.last_rejected,
			data,
			error,
		};
		let path = self.persist(shared, "retaining a rejected payload", |this| {
			rejected.retain(&this.root, this.reserve, &this.gate)
		})?;
		self.events
			.record("rejected", &format!("{error}; retained {}", path.display()));
		Ok(())
	}

	fn decode(&mut self, frame: &Frame, shared: &Shared) -> Result<Option<Record>> {
		let first = frame.message.get(0);
		if frame.oversized
			|| frame.message.len() != 1
			|| first.is_none_or(|part| part.len() > self.bound)
		{
			shared.stats.loss_events.fetch_add(1, Relaxed);
			if let Some(part) = first {
				self.retain_rejected(
					shared,
					&part[..part.len().min(self.bound)],
					"multipart/oversized: diagnostic first frame prefix only; incomplete",
				)?;
			}
			self.events.record(
				"rejected",
				"multipart/oversized compressed record; record lost",
			);
			return Ok(None);
		}
		let part = first.unwrap();
		match decompress(part, self.bound) {
			Ok(value) if is_test(&value) => Ok(None),
			Ok(value) => Ok(Some(Record::encode(&value, frame.received_at)?)),
			Err(error) => {
				shared.stats.loss_events.fetch_add(1, Relaxed);
				self.retain_rejected(shared, part, &format!("{error:#}"))?;
				Ok(None)
			}
		}
	}

	fn publish_transitions(&mut self, shared: &Shared) {
		let lifecycle = std::mem::take(&mut shared.handoff.lock().unwrap().lifecycle);
		if let Some((last, reason)) = lifecycle.reconnect {
			let (first, first_reason) = lifecycle.first_reconnect.unwrap_or((last, reason));
			let detail = format!(
				"{reason}, reconnects={}, last_reconnect_at={}, first_reason={first_reason}",
				lifecycle.reconnects,
				last.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
			);
			self.events.record_at("reconnect", &detail, first, None);
			self.recovery_after = Some(self.recovery_after.map_or(last, |at| at.max(last)));
		}
		if let Some(at) = lifecycle.connected {
			self.started_at = Some(at);
			self.report(shared);
		}
	}

	#[expect(
		clippy::needless_pass_by_value,
		reason = "the processor owns and drops its receiver on exit"
	)]
	fn run(
		mut self,
		mut queue: impl Sink,
		incoming: mpsc::Receiver<Input>,
		shared: &Shared,
	) -> Result<()> {
		let mut batch = Vec::with_capacity(BATCH_RECORDS);
		let mut abandoned = Abandoned::default();
		self.capturing = true;
		let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
			self.process(&mut queue, &incoming, shared, &mut batch, &mut abandoned)
		}))
		.unwrap_or_else(|_| Err(anyhow::anyhow!("capture processor panicked; possible loss")));
		// Close admission under the same lock used by senders before taking
		// the final count. No frame can join the backlog after this point.
		shared.close(None);
		while let Ok(input) = incoming.try_recv() {
			if let Input::Frame(frame) = input {
				shared.stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
				abandoned.add(frame.charge, frame.received_at);
			}
		}
		for record in &batch {
			abandoned.received(record.captured_at);
		}
		let pending = batch.len();
		let Abandoned {
			queued,
			bytes,
			oldest,
		} = abandoned;
		if let Some(oldest) = oldest {
			shared.stats.loss_events.fetch_add(1, Relaxed);
			// The loss began when the first of them arrived, which can be long
			// before now. Gap fill starts at this time.
			self.events.record_at(
				"capture_loss",
				&format!(
					"abandoned at shutdown: queued={queued} bytes={bytes} pending_batch={pending}"
				),
				oldest,
				None,
			);
		}
		let (failure, orphaned) = {
			let mut handoff = shared.handoff.lock().unwrap();
			(handoff.failure.take(), handoff.orphaned)
		};
		let result = result.and_then(|()| match (failure, self.outage.unfinished()) {
			(Some(failure), Some(storage)) => Err(anyhow::anyhow!("{failure}; {storage}")),
			(Some(failure), None) => Err(anyhow::anyhow!(failure)),
			(None, _) => Ok(()),
		});
		self.report(shared);
		if orphaned {
			// No capture task remains to record the failure. The sink still
			// holds the spool lock until this function returns.
			if let Err(error) = &result {
				self.events.record("capture_failed", &format!("{error:#}"));
			}
			self.events.finish(FINAL_EVENTS);
		}
		result
	}

	fn process(
		&mut self,
		queue: &mut impl Sink,
		incoming: &mpsc::Receiver<Input>,
		shared: &Shared,
		batch: &mut Vec<Record>,
		abandoned: &mut Abandoned,
	) -> Result<()> {
		let stats = &shared.stats;
		let mut bytes = 0;
		let mut oldest = None::<Instant>;
		let mut flush_at = None::<Instant>;
		self.report_at = Instant::now() + STATUS_INTERVAL;
		let mut finished = None::<Result<()>>;
		let mut leaving = None;
		loop {
			if stats.cancelled.load(Relaxed) {
				return Ok(());
			}
			if leaving.is_none()
				&& let Some(gone) = self.outage.executable_gone()
				&& shared.finish()
			{
				// The operation worked in the end, but later ones may not.
				leaving = Some(gone);
			}
			let now = Instant::now();
			if !batch.is_empty()
				&& (finished.is_some()
					|| batch.len() >= BATCH_RECORDS
					|| bytes >= BATCH_BYTES
					|| flush_at.is_some_and(|deadline| now >= deadline))
			{
				let written = self.persist(shared, "committing to the spool", |this| {
					let written = queue.write_batch(batch);
					this.usage = queue.usage();
					written
				});
				if let Err(error) = written {
					if stats.cancelled.load(Relaxed) {
						return Ok(());
					}
					return Err(error.context(format!(
						"batch of {} records did not commit; possible loss",
						batch.len()
					)));
				}
				self.last_durable_at = self
					.last_durable_at
					.max(batch.iter().map(|record| record.captured_at).max());
				self.confirm_recovery(shared, batch);
				self.last_batch_size = batch.len();
				self.max_batch_size = self.max_batch_size.max(batch.len());
				self.max_durable_ms = self
					.max_durable_ms
					.max(oldest.take().unwrap().elapsed().as_millis());
				batch.clear();
				bytes = 0;
				flush_at = None;
			}
			if let Some(result) = finished {
				return result.and_then(|()| leaving.map_or(Ok(()), |gone| Err(gone.into())));
			}
			self.report_if_due(shared);
			let deadline = self.report_at.min(flush_at.unwrap_or(self.report_at));
			match incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
				Ok(Input::Frame(frame)) => {
					stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
					if stats.cancelled.load(Relaxed) {
						abandoned.add(frame.charge, frame.received_at);
						return Ok(());
					}
					let (charge, received_at) = (frame.charge, frame.received_at);
					let received = frame.received;
					let processing_started = Instant::now();
					let record = self.decode(&frame, shared);
					drop(frame);
					match record {
						Ok(Some(record)) => {
							oldest.get_or_insert(received);
							flush_at.get_or_insert(processing_started + BATCH_WAIT);
							bytes += record.payload_len();
							batch.push(record);
						}
						Ok(None) => {}
						Err(error) => {
							abandoned.add(charge, received_at);
							finished = Some(Err(error));
						}
					}
				}
				Ok(Input::Lifecycle) => self.publish_transitions(shared),
				Err(RecvTimeoutError::Timeout) => {}
				Err(RecvTimeoutError::Disconnected) => finished = Some(Ok(())),
			}
		}
	}
}

#[cfg(test)]
mod outage_tests;
#[cfg(test)]
mod tests {
	use super::*;
	use crate::spool;
	use flate2::{Compression, write::ZlibEncoder};
	use zeromq::{PubSocket, SocketSend};

	const TEST_TIMEOUT: Duration = Duration::from_secs(120);

	async fn connected_pair() -> Result<(PubSocket, zeromq::SubSocket)> {
		let mut publisher = PubSocket::new();
		let address = publisher.bind("tcp://127.0.0.1:0").await?;
		let mut subscriber = zeromq::SubSocket::new();
		subscriber.connect(&address.to_string()).await?;
		subscriber.subscribe("").await?;
		// PUB can accept a send before it has received our subscription. Wait
		// for the latest probe to make the round trip before sending test data.
		for probe in 0..50 {
			let probe = format!("ready-{probe}");
			publisher.send(probe.clone().into()).await?;
			if let Ok(result) = tokio::time::timeout(Duration::from_millis(100), async {
				loop {
					if String::try_from(subscriber.recv().await?).ok().as_ref() == Some(&probe) {
						return Ok::<_, zeromq::ZmqError>(());
					}
				}
			})
			.await
			{
				result?;
				return Ok((publisher, subscriber));
			}
		}
		anyhow::bail!("PUB/SUB subscription did not become ready")
	}

	pub(super) fn wire(n: usize) -> Result<Vec<u8>> {
		compress(&json!({"n": n}))
	}

	fn compress(value: &serde_json::Value) -> Result<Vec<u8>> {
		let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
		serde_json::to_writer(&mut encoder, value)?;
		Ok(encoder.finish()?)
	}

	async fn burst(
		pub_socket: &mut PubSocket,
		sub_socket: &mut zeromq::SubSocket,
		inbox: &mut Inbox,
		start: usize,
		count: usize,
	) -> Result<()> {
		let messages = (start..start + count)
			.map(wire)
			.collect::<Result<Vec<_>>>()?;
		tokio::time::timeout(TEST_TIMEOUT, async {
			tokio::try_join!(
				async {
					for message in messages {
						pub_socket.send(message.into()).await?;
					}
					Ok::<_, anyhow::Error>(())
				},
				async {
					for _ in 0..count {
						ensure!(
							receive_one(sub_socket, inbox).await?,
							"SUB disconnected during burst"
						);
					}
					Ok(())
				}
			)
		})
		.await??;
		Ok(())
	}

	#[derive(Clone, Copy)]
	enum Exit {
		Interrupt,
		SecondInterrupt,
		Budget,
		BudgetDuringDrain,
		Processor,
		Panic,
	}

	#[expect(
		clippy::too_many_lines,
		reason = "one capture fixture owns the sender, SQLite lock, interrupts, and shutdown assertions"
	)]
	async fn shutdown_fixture(exit: Exit) -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let (interrupt, interrupted) = tokio::sync::mpsc::unbounded_channel();
		let interrupted = Arc::new(tokio::sync::Mutex::new(interrupted));
		let (refuse, refused) = oneshot::channel();
		let refuse = Mutex::new(Some(refuse));
		let (start, start_reading) = oneshot::channel();
		let (online, online_rx) = oneshot::channel();
		let (queued, queued_rx) = oneshot::channel();
		let worker = capture(
			Processor::new(root, "synthetic", 0, 1024, 1024 * 1024),
			move |lock| {
				let max = if matches!(exit, Exit::Processor) {
					0
				} else {
					1_000_000
				};
				Queue::open_locked(lock, max, 0)
			},
			move |mut inbox| async move {
				let _ = online.send(inbox.shared.clone());
				start_reading.await?;
				let at = chrono::Utc::now();
				inbox.transition(at, None)?;
				for n in 1..=300 {
					inbox.enqueue(wire(n)?.into(), at.into(), Instant::now())?;
				}
				let _ = queued.send(());
				assert!(!matches!(exit, Exit::Panic), "fixture receive panic");
				std::future::pending().await
			},
			async move || {
				interrupted.lock().await.recv().await;
				Ok(())
			},
			move |admit| async move {
				let _ = admit.send(());
				refused.await?;
				anyhow::bail!("fixture budget refusal")
			},
			CaptureStatus::default(),
		);
		let fixture = async {
			let shared = online_rx.await?;
			let spool::Reader::Sqlite(db) = spool::Reader::open(root)? else {
				unreachable!();
			};
			db.execute_batch("BEGIN IMMEDIATE")?;
			start.send(()).unwrap();
			queued_rx.await?;
			assert!(shared.stats.queued_bytes.load(Relaxed) > 0);
			match exit {
				Exit::Interrupt | Exit::SecondInterrupt | Exit::BudgetDuringDrain => {
					interrupt.send(()).unwrap();
				}
				Exit::Budget => refuse.lock().unwrap().take().unwrap().send(()).unwrap(),
				Exit::Processor | Exit::Panic => {}
			}
			if !matches!(exit, Exit::Processor) {
				tokio::time::timeout(TEST_TIMEOUT, async {
					while shared.handoff.lock().unwrap().sender.is_some() {
						tokio::task::yield_now().await;
					}
				})
				.await?;
			}
			match exit {
				Exit::SecondInterrupt => interrupt.send(()).unwrap(),
				Exit::BudgetDuringDrain => refuse.lock().unwrap().take().unwrap().send(()).unwrap(),
				_ => {}
			}
			if matches!(exit, Exit::SecondInterrupt | Exit::BudgetDuringDrain) {
				tokio::time::timeout(TEST_TIMEOUT, async {
					while !shared.stats.cancelled.load(Relaxed) {
						tokio::task::yield_now().await;
					}
				})
				.await?;
			}
			db.execute_batch("ROLLBACK")?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, fixture_result) =
			tokio::time::timeout(TEST_TIMEOUT, async { tokio::join!(worker, fixture) }).await?;
		fixture_result?;
		let latest = spool::Reader::open(root)?.latest()?;
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		if let Exit::Interrupt = exit {
			result?;
			assert_eq!(latest, 300);
			assert!(events.contains("capture_stop"));
			assert_eq!(events.matches("\"kind\":\"capture_receipt\"").count(), 1);
			assert!(!events.contains("abandoned at shutdown"));
		} else {
			let error = format!("{:#}", result.unwrap_err());
			assert!(
				error.contains(match exit {
					Exit::Budget | Exit::BudgetDuringDrain => "fixture budget refusal",
					Exit::SecondInterrupt => "second operator interrupt",
					Exit::Panic => "fixture receive panic",
					_ => "queue quota reached",
				}),
				"{error}"
			);
			assert!(
				events
					.lines()
					.last()
					.unwrap()
					.contains("\"kind\":\"capture_failed\"")
			);
			assert!(!events.contains("\"kind\":\"capture_stop\""));
			let loss = events.find("abandoned at shutdown: queued=").unwrap();
			assert!(loss < events.find("capture_failed").unwrap());
			let counts: Vec<u64> = events[loss..]
				.split('"')
				.next()
				.unwrap()
				.split_whitespace()
				.skip(3)
				.take(3)
				.map(|field| {
					field
						.trim_end_matches('"')
						.split_once('=')
						.unwrap()
						.1
						.parse()
				})
				.collect::<std::result::Result<_, _>>()?;
			assert_eq!(latest + counts[0] + counts[2], 300);
			assert!(counts[1] > 0);
		}
		Ok(())
	}

	#[tokio::test]
	async fn interrupt_drains_backlog() -> Result<()> {
		shutdown_fixture(Exit::Interrupt).await
	}

	#[tokio::test]
	async fn budget_refusal_counts_abandonment() -> Result<()> {
		shutdown_fixture(Exit::Budget).await
	}

	#[tokio::test]
	async fn processor_error_counts_abandonment_and_fails_capture() -> Result<()> {
		shutdown_fixture(Exit::Processor).await
	}

	#[tokio::test]
	async fn a_second_interrupt_abandons_the_backlog() -> Result<()> {
		shutdown_fixture(Exit::SecondInterrupt).await
	}

	#[tokio::test]
	async fn budget_refusal_still_applies_during_drain() -> Result<()> {
		shutdown_fixture(Exit::BudgetDuringDrain).await
	}

	#[tokio::test]
	async fn receive_task_panic_is_logged() -> Result<()> {
		shutdown_fixture(Exit::Panic).await
	}

	#[test]
	fn restart_after_queue_cleanup_uses_reported_durable_time() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let durable = Timestamp::from_timestamp(1_700_000_000, 0).unwrap();
		atomic(
			&root.join("listener.json"),
			&json!({"last_durable_at": durable}),
		)?;
		let queue = Queue::open(root, 10_000, 0)?;
		let mut processor = Processor::new(root, "synthetic", 0, 64, 1024);
		processor.record_start(&queue)?;
		let event: serde_json::Value = serde_json::from_str(
			std::fs::read_to_string(root.join("capture-events.jsonl"))?
				.lines()
				.next()
				.unwrap(),
		)?;
		assert_eq!(event["kind"], "capture_start");
		assert_eq!(event["last_durable_at"], json!(durable));

		// A restart that commits nothing carries the earlier evidence forward.
		let (shared, _incoming) = Shared::with_status(CaptureStatus::default());
		processor.started_at = Some(chrono::Utc::now());
		processor.report(&shared);
		let status: serde_json::Value =
			serde_json::from_slice(&std::fs::read(root.join("listener.json"))?)?;
		assert_eq!(status["last_durable_at"], json!(durable));
		Ok(())
	}

	#[test]
	fn coalesced_reconnects_preserve_gap_start_and_last_attempt() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let (shared, incoming) = Shared::with_status(CaptureStatus::default());
		let inbox = Inbox {
			shared: shared.clone(),
			byte_limit: 1024,
			record_bound: 64,
		};
		let first = Timestamp::from_timestamp(123, 0).unwrap();
		let last = first + chrono::Duration::seconds(5);
		inbox.transition(first, Some("first reconnect"))?;
		inbox.transition(last, Some("last reconnect"))?;
		assert!(matches!(incoming.try_recv()?, Input::Lifecycle));
		assert!(matches!(
			incoming.try_recv(),
			Err(mpsc::TryRecvError::Empty)
		));
		Processor::new(dir.path(), "synthetic", 0, 64, 1024).publish_transitions(&shared);
		let event: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
			dir.path().join("capture-events.jsonl"),
		)?)?;
		assert_eq!(event["at"], json!(first));
		assert_eq!(
			event["detail"],
			format!(
				"last reconnect, reconnects=2, last_reconnect_at={}, first_reason=first reconnect",
				last.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
			)
		);
		Ok(())
	}

	#[test]
	fn counts_frame_received_after_input_closes() -> Result<()> {
		let (shared, incoming) = Shared::with_status(CaptureStatus::default());
		let mut inbox = Inbox {
			shared: shared.clone(),
			byte_limit: 1024,
			record_bound: 64,
		};
		shared.close(None);
		assert!(
			inbox
				.enqueue(wire(1)?.into(), SystemTime::now(), Instant::now())
				.is_err()
		);
		assert_eq!(shared.stats.closed_input_drops.load(Relaxed), 1);
		assert!(matches!(
			incoming.try_recv(),
			Err(mpsc::TryRecvError::Disconnected)
		));
		Ok(())
	}

	#[tokio::test]
	async fn lock_contender_leaves_owner_events_unchanged() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let _owner = Queue::open(root, 1_000_000, 0)?;
		EventLog::new(root, Gate::default()).record("capture_start", "fixture owner");
		let path = root.join("capture-events.jsonl");
		let before = std::fs::read(&path)?;
		let error = capture(
			Processor::new(root, "synthetic", 0, 1024, 8192),
			|lock| Queue::open_locked(lock, 1_000_000, 0),
			|_| async { unreachable!("a contender must not connect") },
			std::future::pending,
			|_| async { unreachable!("a contender must not reach admission") },
			CaptureStatus::default(),
		)
		.await
		.unwrap_err();
		assert!(
			error
				.to_string()
				.contains("capture lock is held by another process")
		);
		assert_eq!(std::fs::read(path)?, before);
		Ok(())
	}

	#[tokio::test]
	async fn host_monitor_panic_stops_the_processor_and_releases_the_spool() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path().to_owned();
		spool::initialize(&root)?;
		let mut publisher = PubSocket::new();
		let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
		let listener = Listener::new(Config {
			spool_root: root.clone(),
			endpoint: endpoint.to_string(),
			queue_bytes: 1_000_000,
			reserve_bytes: 0,
			max_record_bytes: 1024,
			..Config::default()
		})?;
		let status = listener.status();
		let run = listener
			.with_admission(|admit| async move {
				let _ = admit.send(());
				tokio::time::sleep(Duration::from_millis(200)).await;
				let monitor = || -> Result<()> { panic!("fixture monitor panic") };
				monitor()
			})
			.run(
				|lock| Queue::open_locked(lock, 1_000_000, 0),
				async || std::future::pending().await,
			);
		let error = tokio::time::timeout(Duration::from_secs(15), run)
			.await
			.context("a panicking host monitor must not leave the processor running")?
			.unwrap_err();
		assert!(
			error.to_string().contains("receiver thread exited"),
			"{error:#}"
		);
		let snapshot = status.snapshot();
		assert!(!snapshot.running);
		assert!(!snapshot.connected);
		CaptureLock::acquire(&root)?;
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert!(events.contains("\"kind\":\"capture_start\""));
		assert!(!events.contains("\"kind\":\"capture_stop\""));
		let last = events.lines().last().unwrap();
		assert!(last.contains("\"kind\":\"capture_failed\""), "{events}");
		assert!(last.contains("capture task panicked"), "{events}");
		Ok(())
	}

	#[tokio::test]
	async fn capture_records_frame_arriving_after_input_closes() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let status = CaptureStatus::default();
		let admit_capture = |admit: oneshot::Sender<()>| async {
			let _ = admit.send(());
			std::future::pending().await
		};
		let _ = capture(
			Processor::new(root, "synthetic", 0, 1024, 8192),
			|lock| Queue::open_locked(lock, 1_000_000, 0),
			|mut inbox| async move {
				inbox.shared.close(None);
				inbox.enqueue(wire(1)?.into(), SystemTime::now(), Instant::now())
			},
			std::future::pending,
			admit_capture,
			status.clone(),
		)
		.await;
		capture(
			Processor::new(root, "synthetic", 0, 1024, 8192),
			|lock| Queue::open_locked(lock, 1_000_000, 0),
			|_| async { Ok(()) },
			std::future::pending,
			admit_capture,
			status.clone(),
		)
		.await?;
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert_eq!(
			events
				.matches("received after input closed: dropped_messages=1")
				.count(),
			1
		);
		assert_eq!(status.snapshot().dropped_messages, 1);
		Ok(())
	}

	#[test]
	fn sink_panic_accounts_for_pending_and_queued_frames() -> Result<()> {
		struct PanickingSink;
		impl Sink for PanickingSink {
			fn write_batch(&mut self, _: &[Record]) -> Result<()> {
				panic!("fixture sink panic");
			}
		}
		let dir = tempfile::tempdir()?;
		let status = CaptureStatus::default();
		let (shared, incoming) = Shared::with_status(status.clone());
		let mut inbox = Inbox {
			shared: shared.clone(),
			byte_limit: 1024 * 1024,
			record_bound: 1024,
		};
		for n in 0..=BATCH_RECORDS {
			inbox.enqueue(wire(n)?.into(), SystemTime::now(), Instant::now())?;
		}
		let result = Processor::new(dir.path(), "synthetic", 0, 1024, 1024 * 1024).run(
			PanickingSink,
			incoming,
			&shared,
		);
		assert!(
			result
				.unwrap_err()
				.to_string()
				.contains("processor panicked")
		);
		assert_eq!(status.snapshot().channel_depth_bytes, 0);
		let events = std::fs::read_to_string(dir.path().join("capture-events.jsonl"))?;
		let loss: serde_json::Value = serde_json::from_str(events.lines().next().unwrap())?;
		let detail = loss["detail"].as_str().unwrap();
		let mut fields = detail
			.split_whitespace()
			.filter_map(|field| field.split_once('='));
		let queued: usize = fields.next().unwrap().1.parse()?;
		let pending: usize = fields.nth(1).unwrap().1.parse()?;
		assert!(queued > 0 && pending > 0);
		assert_eq!(queued + pending, BATCH_RECORDS + 1);
		Ok(())
	}

	#[test]
	fn test_schemas_are_discarded_without_a_loss() -> Result<()> {
		struct Schemas(Arc<Mutex<Vec<String>>>);
		impl Sink for Schemas {
			fn write_batch(&mut self, records: &[Record]) -> Result<()> {
				for record in records {
					let value: serde_json::Value = serde_json::from_slice(record.payload())?;
					let schema = value["$schemaRef"].as_str().context("schema")?;
					self.0.lock().unwrap().push(schema.to_owned());
				}
				Ok(())
			}
		}
		let dir = tempfile::tempdir()?;
		let status = CaptureStatus::default();
		let (shared, incoming) = Shared::with_status(status.clone());
		let mut inbox = Inbox {
			shared: shared.clone(),
			byte_limit: 1024 * 1024,
			record_bound: 1024,
		};
		let kept = [
			"https://eddn.edcd.io/schemas/journal/1",
			"https://eddn.edcd.io/schemas/testing/1",
			"https://example.invalid/schemas/journal/1/test",
		];
		for schema in [
			"https://eddn.edcd.io/schemas/journal/1/test",
			kept[0],
			"https://eddn.edcd.io/schemas/commodity/3/test#",
			kept[1],
			kept[2],
		] {
			let message = compress(&json!({"$schemaRef": schema}))?;
			inbox.enqueue(message.into(), SystemTime::now(), Instant::now())?;
		}
		drop(inbox);
		shared.close(None);
		let stored = Arc::new(Mutex::new(Vec::new()));
		Processor::new(dir.path(), "synthetic", 0, 1024, 1024 * 1024).run(
			Schemas(stored.clone()),
			incoming,
			&shared,
		)?;
		assert_eq!(*stored.lock().unwrap(), kept);
		let status = status.snapshot();
		assert_eq!((status.loss_events, status.dropped_messages), (0, 0));
		assert!(!dir.path().join("rejected").exists());
		Ok(())
	}

	#[test]
	fn counts_send_failure_after_processor_disconnects() -> Result<()> {
		let status = CaptureStatus::default();
		let (shared, incoming) = Shared::with_status(status.clone());
		drop(incoming);
		let mut inbox = Inbox {
			shared,
			byte_limit: 8192,
			record_bound: 1024,
		};
		let result = inbox.enqueue(wire(1)?.into(), SystemTime::now(), Instant::now());
		assert_eq!(result.unwrap_err().to_string(), "capture processor exited");
		assert_eq!(status.snapshot().dropped_messages, 1);
		assert_eq!(status.snapshot().channel_depth_bytes, 0);
		Ok(())
	}

	#[tokio::test]
	async fn oversized_input_preserves_the_rejected_prefix() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let connected_at = Timestamp::from_timestamp(123, 0).unwrap();
		let reconnect_at = connected_at + chrono::Duration::seconds(5);
		capture(
			Processor::new(root, "synthetic", 0, 64, 1024),
			|lock| Queue::open_locked(lock, 1_000_000, 0),
			move |mut inbox| async move {
				inbox.transition(connected_at, None)?;
				inbox.enqueue(vec![42u8; 2048].into(), connected_at.into(), Instant::now())?;
				inbox.transition(reconnect_at, Some("fixture reconnect"))?;
				Ok(())
			},
			std::future::pending,
			|admit| async {
				let _ = admit.send(());
				std::future::pending().await
			},
			CaptureStatus::default(),
		)
		.await?;
		let status: serde_json::Value = crate::storage::load(&root.join("listener.json"))?;
		assert_eq!(status["started_at"], json!(connected_at));
		assert_eq!(status["channel_dropped_messages"], 0);
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert!(events.contains("multipart/oversized compressed record"));
		assert!(!events.contains("capture_receipt"));
		assert!(events.lines().any(|line| {
			line.contains("\"kind\":\"reconnect\"")
				&& line.contains(&json!(reconnect_at).to_string())
		}));
		let prefix = std::fs::read_dir(root.join("rejected"))?
			.filter_map(|entry| entry.ok().map(|entry| entry.path()))
			.find(|path| path.extension().is_some_and(|ext| ext == "zlib"))
			.context("missing retained prefix")?;
		assert_eq!(std::fs::read(prefix)?, vec![42; 64]);
		Ok(())
	}

	#[tokio::test]
	async fn pub_burst_is_durable_and_ordered() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let (mut pub_socket, mut sub_socket) = connected_pair().await?;
		let (shared, incoming) = Shared::with_status(CaptureStatus::default());
		let mut inbox = Inbox {
			shared: shared.clone(),
			byte_limit: 8 * 1024 * 1024,
			record_bound: 1024,
		};
		inbox.transition(chrono::Utc::now(), None)?;
		let worker_shared = shared.clone();
		let path = root.to_owned();
		let worker = tokio::task::spawn_blocking(move || {
			let queue = Queue::open(&path, 1_000_000, 0)?;
			Processor::new(&path, "loopback", 0, 1024, 8 * 1024 * 1024).run(
				queue,
				incoming,
				&worker_shared,
			)
		});
		burst(&mut pub_socket, &mut sub_socket, &mut inbox, 1, 10_000).await?;
		shared.close(None);
		worker.await??;
		let reader = spool::Reader::open(root)?;
		assert_eq!(reader.latest()?, 10_000);
		for n in 1..=10_000 {
			assert_eq!(reader.raw(n)?, format!("{{\"n\":{n}}}\n").into_bytes());
		}
		let status: serde_json::Value = crate::storage::load(&root.join("listener.json"))?;
		assert_eq!(status["channel_dropped_messages"], 0);
		assert_eq!(status["channel_depth_bytes"], 0);
		assert!(status["max_batch_records"].as_u64().unwrap() > 1);
		Ok(())
	}

	#[tokio::test]
	async fn blocked_sqlite_sink_reports_receive_overflow() -> Result<()> {
		static BUSY: AtomicBool = AtomicBool::new(false);
		static RELEASE: AtomicBool = AtomicBool::new(false);
		struct Release;
		impl Drop for Release {
			fn drop(&mut self) {
				RELEASE.store(true, Relaxed);
			}
		}
		let _release = Release;
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let (mut pub_socket, mut sub_socket) = connected_pair().await?;
		let queue = Queue::open(root, 1_000_000, 0)?;
		queue.set_busy_handler(|_| {
			BUSY.store(true, Relaxed);
			while !RELEASE.load(Relaxed) {
				std::thread::sleep(Duration::from_millis(1));
			}
			true
		})?;
		let spool::Reader::Sqlite(mut reader_db) = spool::Reader::open(root)? else {
			unreachable!();
		};
		let lock = reader_db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
		let (shared, incoming) = Shared::with_status(CaptureStatus::default());
		let byte_limit = 1024;
		let mut inbox = Inbox {
			shared: shared.clone(),
			byte_limit,
			record_bound: 512,
		};
		inbox.transition(chrono::Utc::now(), None)?;
		let received_at = SystemTime::UNIX_EPOCH + Duration::from_secs(123);
		inbox.enqueue(wire(1)?.into(), received_at, Instant::now())?;
		let path = root.to_owned();
		let worker_shared = shared.clone();
		let worker = tokio::task::spawn_blocking(move || {
			Processor::new(&path, "loopback", 0, 1024, byte_limit).run(
				queue,
				incoming,
				&worker_shared,
			)
		});
		tokio::time::timeout(TEST_TIMEOUT, async {
			while !BUSY.load(Relaxed) {
				tokio::time::sleep(Duration::from_millis(1)).await;
			}
		})
		.await?;
		tokio::time::timeout(
			TEST_TIMEOUT,
			burst(&mut pub_socket, &mut sub_socket, &mut inbox, 2, 100),
		)
		.await??;
		let stats = &shared.stats;
		let losses = stats.dropped_messages.load(Relaxed);
		assert!(losses > 0 && losses < 100);
		assert!(stats.high_water_bytes.load(Relaxed) <= byte_limit);
		assert_eq!(
			lock.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, u64>(0))?,
			0
		);
		lock.rollback()?;
		RELEASE.store(true, Relaxed);
		shared.close(None);
		worker.await??;
		let reader = spool::Reader::open(root)?;
		assert_eq!(reader.latest()?, (101 - losses) as u64);
		for n in 1..=reader.latest()? {
			assert_eq!(reader.raw(n)?, format!("{{\"n\":{n}}}\n").into_bytes());
		}
		let captured_at: u64 = reader_db.query_row(
			"SELECT captured_at FROM messages WHERE sequence=1",
			[],
			|row| row.get(0),
		)?;
		assert_eq!(captured_at, 123);
		let snapshot: serde_json::Value = crate::storage::load(&root.join("listener.json"))?;
		assert_eq!(snapshot["channel_dropped_messages"], losses);
		assert_eq!(snapshot["channel_depth_bytes"], 0);
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert!(
			events
				.lines()
				.any(|line| line.contains("\"kind\":\"capture_loss\"")
					&& line.contains(&format!("total_dropped_messages={losses}\"")))
		);
		Ok(())
	}
}
