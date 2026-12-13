use crate::{
	budgeted_capture, event, event_at, parser, retain_rejected, spool,
	storage::{Queue, atomic},
	write_capture_event,
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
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
type Timestamp = chrono::DateTime<chrono::Utc>;
const STATUS_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Stats {
	queued_bytes: AtomicUsize,
	high_water_bytes: AtomicUsize,
	dropped_messages: AtomicUsize,
	closed_input_drops: AtomicUsize,
	cancelled: AtomicBool,
}

#[derive(Default)]
struct Lifecycle {
	connected: Option<Timestamp>,
	reconnect: Option<(Timestamp, &'static str)>,
	first_reconnect: Option<Timestamp>,
	reconnects: usize,
}

struct Handoff {
	sender: Option<mpsc::Sender<Input>>,
	lifecycle: Lifecycle,
	drop_times: Option<(Timestamp, Timestamp)>,
	failure: Option<String>,
}

struct Shared {
	stats: Stats,
	handoff: Mutex<Handoff>,
}

impl Shared {
	fn new() -> (Arc<Self>, mpsc::Receiver<Input>) {
		let (sender, incoming) = mpsc::channel();
		(
			Arc::new(Self {
				stats: Stats::default(),
				handoff: Mutex::new(Handoff {
					sender: Some(sender),
					lifecycle: Lifecycle::default(),
					drop_times: None,
					failure: None,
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
		if handoff.sender.is_none() {
			self.shared.stats.closed_input_drops.fetch_add(1, Relaxed);
			anyhow::bail!("capture input closed");
		}
		let stats = &self.shared.stats;
		let depth = stats.queued_bytes.load(Relaxed);
		if bytes > self.byte_limit - depth {
			let at = Timestamp::from(received_at);
			handoff.drop_times.get_or_insert((at, at)).1 = at;
			stats.dropped_messages.fetch_add(1, Relaxed);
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
			anyhow::bail!("capture processor exited");
		}
		Ok(())
	}

	fn transition(&self, at: Timestamp, reason: Option<&'static str>) -> Result<()> {
		let mut handoff = self.shared.handoff.lock().unwrap();
		let new_marker =
			handoff.lifecycle.connected.is_none() && handoff.lifecycle.reconnect.is_none();
		if let Some(reason) = reason {
			handoff.lifecycle.first_reconnect.get_or_insert(at);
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

#[expect(
	clippy::option_option,
	reason = "capture can run without budget checks, with a disk-only budget, or with a database budget"
)]
pub async fn listen(
	root: &Path,
	endpoint: &str,
	max: u64,
	reserve: u64,
	bound: usize,
	budget_url: Option<Option<&str>>,
) -> Result<()> {
	ensure!(
		(1..=256 * 1024 * 1024).contains(&bound),
		"invalid record bound"
	);
	let endpoint_owned = endpoint.to_owned();
	capture(
		Processor::new(
			root,
			endpoint,
			reserve,
			bound,
			(64 * 1024 * 1024).max(bound + 1024),
		),
		max,
		move |mut inbox| async move { receive(&endpoint_owned, &mut inbox).await },
		tokio::signal::ctrl_c,
		|admit| async move {
			let reader = async move {
				let _ = admit.send(());
				std::future::pending::<Result<()>>().await
			};
			match budget_url {
				Some(url) => budgeted_capture(root, url, Duration::from_secs(30), reader).await,
				None => reader.await,
			}
		},
	)
	.await
}

async fn capture<R, S, B>(
	mut processor: Processor,
	max: u64,
	receive: impl FnOnce(Inbox) -> R,
	mut shutdown: impl FnMut() -> S,
	budget: impl FnOnce(oneshot::Sender<()>) -> B,
) -> Result<()>
where
	R: Future<Output = Result<()>> + Send + 'static,
	S: Future<Output = std::io::Result<()>>,
	B: Future<Output = Result<()>>,
{
	let byte_limit = processor.byte_limit;
	let record_bound = processor.bound;
	let (shared, incoming) = Shared::new();
	let (admit, admitted) = oneshot::channel();
	let (ready, started) = oneshot::channel();
	let mut budget = std::pin::pin!(budget(admit));
	let mut admitted = std::pin::pin!(admitted);
	tokio::select! {
		biased;
		result = &mut budget => {
			if let Err(error) = &result {
				event(&processor.root, "capture_failed", &format!("{error:#}"))?;
			}
			return result;
		}
		result = &mut admitted => result.context("capture admission ended")?,
		result = shutdown() => return Ok(result?),
	}

	let root = processor.root.clone();
	let worker_shared = shared.clone();
	let mut worker = tokio::task::spawn_blocking(move || {
		let queue = Queue::open(&processor.root, max, processor.reserve)?;
		processor.record_start(&queue)?;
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
		shared.close(stopped.as_ref().err().map(|error| format!("{error:#}")));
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
			() = tokio::time::sleep(DRAIN_LIMIT) => Err(anyhow::anyhow!("capture drain deadline exceeded")),
		};
		if let Err(error) = forced {
			shared.close(Some(format!("{error:#}")));
			worker.await??;
			return Err(error);
		}
		worker.await?
	}.await;
	shared.close(None);
	receiver.shutdown().await;
	let closed_drops = shared.stats.closed_input_drops.load(Relaxed);
	let loss = if closed_drops > 0 {
		event(
			&root,
			"capture_loss",
			&format!("received after input closed: dropped_messages={closed_drops}"),
		)
	} else {
		Ok(())
	};
	let outcome = outcome.and(loss);
	match &outcome {
		Ok(()) => event(&root, "capture_stop", "operator interrupt")?,
		Err(error) => {
			if let Err(log_error) = event(&root, "capture_failed", &format!("{error:#}")) {
				eprintln!("capture_failed: {error:#}, event write failed: {log_error:#}");
			}
		}
	}
	outcome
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
		}
	}

	fn report_losses(&mut self, shared: &Shared) -> Result<()> {
		if shared.stats.dropped_messages.load(Relaxed) > self.reported_drops {
			let mut handoff = shared.handoff.lock().unwrap();
			let total = shared.stats.dropped_messages.load(Relaxed);
			let (first, last) = handoff
				.drop_times
				.take()
				.context("missing capture loss timestamps")?;
			drop(handoff);
			event_at(
				&self.root,
				"capture_loss",
				&format!(
					"receive buffer overflow: dropped_messages={} total_dropped_messages={total}",
					total - self.reported_drops,
				),
				first,
			)?;
			self.reported_drops = total;
			self.recovery_after = Some(self.recovery_after.map_or(last, |at| at.max(last)));
		}
		Ok(())
	}

	fn report(&mut self, shared: &Shared) -> Result<()> {
		self.report_losses(shared)?;
		let stats = &shared.stats;
		let Some(started_at) = self.started_at else {
			return Ok(());
		};
		atomic(
			&self.root.join("listener.json"),
			&json!({
				"started_at": started_at, "endpoint": self.endpoint,
				"channel_byte_limit": self.byte_limit,
				"channel_depth_bytes": stats.queued_bytes.load(Relaxed),
				"channel_high_water_bytes": stats.high_water_bytes.load(Relaxed),
				"channel_dropped_messages": self.reported_drops,
				"last_batch_records": self.last_batch_size,
				"max_batch_records": self.max_batch_size,
				"max_receive_to_durable_ms": self.max_durable_ms,
				"last_durable_at": self.last_durable_at,
			}),
		)
	}

	// Queue cleanup can remove the spool tail before an unclean restart. The
	// status file carries the newest durable receipt time forward instead.
	fn record_start(&mut self, queue: &Queue) -> Result<()> {
		let at = chrono::Utc::now();
		let reported = std::fs::read(self.root.join("listener.json"))
			.ok()
			.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
			.and_then(|status| serde_json::from_value(status["last_durable_at"].clone()).ok())
			.filter(|&time: &Timestamp| time < at);
		self.last_durable_at = queue.last_capture_before(at)?.max(reported);
		write_capture_event(
			&self.root,
			"capture_start",
			"possible gap since prior capture; reconciliation required",
			at,
			self.last_durable_at,
		)?;
		self.recovery_after = Some(at);
		Ok(())
	}

	fn confirm_recovery(&mut self, shared: &Shared, batch: &[spool::Record]) -> Result<()> {
		self.report_losses(shared)?;
		if let Some(after) = self.recovery_after
			&& let Some(record) = batch.iter().find(|record| record.captured_at >= after)
		{
			event_at(
				&self.root,
				"capture_receipt",
				"first durable receipt after interruption",
				record.captured_at,
			)?;
			self.recovery_after = None;
		}
		Ok(())
	}

	fn decode(&self, frame: &Frame) -> Result<Option<spool::Record>> {
		let first = frame.message.get(0);
		if frame.oversized
			|| frame.message.len() != 1
			|| first.is_none_or(|part| part.len() > self.bound)
		{
			if let Some(part) = first {
				retain_rejected(
					&self.root,
					&part[..part.len().min(self.bound)],
					"multipart/oversized: diagnostic first frame prefix only; incomplete",
					self.reserve,
				)?;
			}
			event(
				&self.root,
				"rejected",
				"multipart/oversized compressed record; record lost",
			)?;
			return Ok(None);
		}
		let part = first.unwrap();
		match parser::decompress(part, self.bound) {
			Ok(value) => Ok(Some(spool::Record::encode(&value, frame.received_at)?)),
			Err(error) => {
				retain_rejected(&self.root, part, &format!("{error:#}"), self.reserve)?;
				Ok(None)
			}
		}
	}

	fn publish_transitions(&mut self, shared: &Shared) -> Result<()> {
		let lifecycle = std::mem::take(&mut shared.handoff.lock().unwrap().lifecycle);
		if let Some((last, reason)) = lifecycle.reconnect {
			let detail = format!(
				"{reason}, reconnects={}, last_reconnect_at={}",
				lifecycle.reconnects,
				last.to_rfc3339()
			);
			event_at(
				&self.root,
				"reconnect",
				&detail,
				lifecycle.first_reconnect.unwrap_or(last),
			)?;
			self.recovery_after = Some(self.recovery_after.map_or(last, |at| at.max(last)));
		}
		if let Some(at) = lifecycle.connected {
			self.started_at = Some(at);
			self.report(shared)?;
		}
		Ok(())
	}

	#[expect(
		clippy::needless_pass_by_value,
		reason = "the processor owns and drops its receiver on exit"
	)]
	fn run(
		mut self,
		mut queue: Queue,
		incoming: mpsc::Receiver<Input>,
		shared: &Shared,
	) -> Result<()> {
		let mut batch = Vec::with_capacity(BATCH_RECORDS);
		let mut abandoned = (0, 0);
		let result = self.process(&mut queue, &incoming, shared, &mut batch, &mut abandoned);
		// Close admission under the same lock used by senders before taking
		// the final count. No frame can join the backlog after this point.
		shared.close(None);
		while let Ok(input) = incoming.try_recv() {
			if let Input::Frame(frame) = input {
				shared.stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
				abandoned.0 += 1;
				abandoned.1 += frame.charge;
			}
		}
		let pending = batch.len();
		let (queued, bytes) = abandoned;
		let loss = if queued > 0 || pending > 0 {
			let detail = format!(
				"abandoned at shutdown: queued={queued} bytes={bytes} pending_batch={pending}"
			);
			event(&self.root, "capture_loss", &detail).inspect_err(|error| {
				eprintln!("capture_loss: {detail}, event write failed: {error:#}");
			})
		} else {
			Ok(())
		};
		let failure = shared.handoff.lock().unwrap().failure.take();
		let result = result.and_then(|()| match failure {
			Some(failure) => Err(anyhow::anyhow!(failure)),
			None => Ok(()),
		});
		let report = self.report(shared);
		result.and(loss).and(report)
	}

	fn process(
		&mut self,
		queue: &mut Queue,
		incoming: &mpsc::Receiver<Input>,
		shared: &Shared,
		batch: &mut Vec<spool::Record>,
		abandoned: &mut (usize, usize),
	) -> Result<()> {
		let stats = &shared.stats;
		let mut bytes = 0;
		let mut oldest = None::<Instant>;
		let mut flush_at = None::<Instant>;
		let mut report_at = Instant::now() + STATUS_INTERVAL;
		let mut finished = None;
		loop {
			if stats.cancelled.load(Relaxed) {
				return Ok(());
			}
			let now = Instant::now();
			if !batch.is_empty()
				&& (finished.is_some()
					|| batch.len() >= BATCH_RECORDS
					|| bytes >= BATCH_BYTES
					|| flush_at.is_some_and(|deadline| now >= deadline))
			{
				queue.push_batch(batch).with_context(|| {
					format!(
						"batch of {} records did not commit; possible loss",
						batch.len()
					)
				})?;
				self.last_durable_at = self
					.last_durable_at
					.max(batch.iter().map(|record| record.captured_at).max());
				let recovery = self.confirm_recovery(shared, batch);
				self.last_batch_size = batch.len();
				self.max_batch_size = self.max_batch_size.max(batch.len());
				self.max_durable_ms = self
					.max_durable_ms
					.max(oldest.take().unwrap().elapsed().as_millis());
				batch.clear();
				bytes = 0;
				flush_at = None;
				recovery?;
			}
			if let Some(result) = finished {
				return result;
			}
			if now >= report_at {
				if let Err(error) = self.report(shared) {
					finished = Some(Err(error));
					continue;
				}
				report_at = Instant::now() + STATUS_INTERVAL;
			}
			let deadline = report_at.min(flush_at.unwrap_or(report_at));
			match incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
				Ok(Input::Frame(frame)) => {
					stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
					if stats.cancelled.load(Relaxed) {
						abandoned.0 += 1;
						abandoned.1 += frame.charge;
						return Ok(());
					}
					let charge = frame.charge;
					let received = frame.received;
					let processing_started = Instant::now();
					let record = self.decode(&frame);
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
							abandoned.0 += 1;
							abandoned.1 += charge;
							finished = Some(Err(error));
						}
					}
				}
				Ok(Input::Lifecycle) => {
					if let Err(error) = self.publish_transitions(shared) {
						finished = Some(Err(error));
					}
				}
				Err(RecvTimeoutError::Timeout) => {}
				Err(RecvTimeoutError::Disconnected) => finished = Some(Ok(())),
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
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

	fn wire(n: usize) -> Result<Vec<u8>> {
		let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
		serde_json::to_writer(&mut encoder, &json!({"n": n}))?;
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
			if matches!(exit, Exit::Processor) {
				0
			} else {
				1_000_000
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
			move || {
				let interrupted = interrupted.clone();
				async move {
					interrupted.lock().await.recv().await;
					Ok(())
				}
			},
			move |admit| async move {
				let _ = admit.send(());
				refused.await?;
				anyhow::bail!("fixture budget refusal")
			},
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

	#[tokio::test]
	async fn status_write_failure_flushes_prepared_records() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		std::fs::create_dir(root.join("listener.json"))?;
		let error = capture(
			Processor::new(root, "synthetic", 0, 1024, 8192),
			1_000_000,
			|mut inbox| async move {
				inbox.enqueue(wire(1)?.into(), SystemTime::now(), Instant::now())?;
				inbox.transition(chrono::Utc::now(), None)
			},
			std::future::pending,
			|admit| async {
				let _ = admit.send(());
				std::future::pending().await
			},
		)
		.await;
		assert!(error.is_err());
		assert_eq!(spool::Reader::open(root)?.latest()?, 1);
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert!(events.contains("capture_failed"));
		assert!(!events.contains("abandoned at shutdown"));
		Ok(())
	}

	#[test]
	fn restart_after_queue_cleanup_uses_reported_durable_time() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		crate::init(root)?;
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
		let (shared, _incoming) = Shared::new();
		processor.started_at = Some(chrono::Utc::now());
		processor.report(&shared)?;
		let status: serde_json::Value =
			serde_json::from_slice(&std::fs::read(root.join("listener.json"))?)?;
		assert_eq!(status["last_durable_at"], json!(durable));
		Ok(())
	}

	#[test]
	fn coalesced_reconnects_preserve_gap_start_and_last_attempt() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let (shared, incoming) = Shared::new();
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
		Processor::new(dir.path(), "synthetic", 0, 64, 1024).publish_transitions(&shared)?;
		let event: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
			dir.path().join("capture-events.jsonl"),
		)?)?;
		assert_eq!(event["at"], json!(first));
		assert_eq!(
			event["detail"],
			format!(
				"last reconnect, reconnects=2, last_reconnect_at={}",
				last.to_rfc3339()
			)
		);
		Ok(())
	}

	#[test]
	fn counts_frame_received_after_input_closes() -> Result<()> {
		let (shared, incoming) = Shared::new();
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
	async fn oversized_input_preserves_the_rejected_prefix() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let connected_at = Timestamp::from_timestamp(123, 0).unwrap();
		let reconnect_at = connected_at + chrono::Duration::seconds(5);
		capture(
			Processor::new(root, "synthetic", 0, 64, 1024),
			1_000_000,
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
		let (shared, incoming) = Shared::new();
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
		let (shared, incoming) = Shared::new();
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
