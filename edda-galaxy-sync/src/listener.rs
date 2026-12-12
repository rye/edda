use crate::{
	budgeted_capture, event, parser, retain_rejected, spool,
	storage::{Queue, atomic},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
	path::Path,
	sync::{
		Arc,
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
const STATUS_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Stats {
	queued_bytes: AtomicUsize,
	high_water_bytes: AtomicUsize,
	dropped_messages: AtomicUsize,
	cancelled: AtomicBool,
}

struct Frame {
	message: ZmqMessage,
	received_at: SystemTime,
	received: Instant,
	charge: usize,
}

enum Input {
	Frame(Frame),
	Connected,
	Reconnect(&'static str, oneshot::Sender<()>),
}

struct Inbox {
	send: mpsc::Sender<Input>,
	stats: Arc<Stats>,
	byte_limit: usize,
}

impl Inbox {
	fn enqueue(
		&mut self,
		message: ZmqMessage,
		received_at: SystemTime,
		received: Instant,
	) -> Result<()> {
		// Charge multipart payloads and framing, including empty frames.
		let charge = message.iter().fold(size_of::<Input>(), |bytes, part| {
			bytes
				.saturating_add(part.len())
				.saturating_add(size_of_val(part))
		});
		// Only this producer can add bytes. The processor may free space
		// concurrently, so a successful check also covers the reservation.
		let depth = self.stats.queued_bytes.load(Relaxed);
		if charge > self.byte_limit - depth {
			self.stats.dropped_messages.fetch_add(1, Relaxed);
			return Ok(());
		}
		let previous = self.stats.queued_bytes.fetch_add(charge, Relaxed);
		self.stats
			.high_water_bytes
			.fetch_max(previous + charge, Relaxed);
		if self
			.send
			.send(Input::Frame(Frame {
				message,
				received_at,
				received,
				charge,
			}))
			.is_err()
		{
			self.stats.queued_bytes.fetch_sub(charge, Relaxed);
			anyhow::bail!("capture processor exited");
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
			inbox
				.send
				.send(Input::Connected)
				.ok()
				.context("capture processor exited")?;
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
		drop(socket);
		// Keep lifecycle messages bounded even if the processor stalls across reconnects.
		let (done, persisted) = oneshot::channel();
		inbox
			.send
			.send(Input::Reconnect(reason, done))
			.ok()
			.context("capture processor exited")?;
		persisted.await.context("capture processor exited")?;
		tokio::time::sleep(Duration::from_secs(delay)).await;
		delay = (delay * 2).min(60);
	}
}

pub async fn listen(
	root: &Path,
	endpoint: &str,
	max: u64,
	reserve: u64,
	bound: usize,
	budget_url: Option<&Option<String>>,
) -> Result<()> {
	ensure!(
		(1..=256 * 1024 * 1024).contains(&bound),
		"invalid record bound"
	);
	// Leave room for at least one maximum-size single-frame record and its metadata.
	let byte_limit = (64 * 1024 * 1024).max(bound + 1024);
	let stats = Arc::new(Stats::default());
	let (send, incoming) = mpsc::channel();
	let mut inbox = Inbox {
		send,
		stats: stats.clone(),
		byte_limit,
	};
	let root_owned = root.to_owned();
	let endpoint_owned = endpoint.to_owned();
	let worker_stats = stats.clone();
	let (ready, started) = oneshot::channel();
	let (admit, admitted) = oneshot::channel();
	let processor_endpoint = endpoint_owned.clone();
	let mut worker = tokio::task::spawn_blocking(move || {
		if admitted.blocking_recv().is_err() {
			return Ok(());
		}
		let queue = Queue::open(&root_owned, max, reserve)?;
		event(
			&root_owned,
			"capture_start",
			"possible gap since prior capture; reconciliation required",
		)?;
		let _ = ready.send(());
		Processor::new(&root_owned, &processor_endpoint, reserve, bound, byte_limit).run(
			queue,
			incoming,
			&worker_stats,
		)
	});
	// Keep the worker alive until the controller knows whether to drain or
	// abandon the backlog. Only the receiver can enqueue data.
	let controller_send = inbox.send.clone();
	let mut receiver = tokio::task::JoinSet::new();
	let reader = {
		let receiver = &mut receiver;
		async move {
			admit.send(()).ok().context("capture processor exited")?;
			started.await.context("capture processor failed to start")?;
			receiver.spawn(async move {
				tokio::select! {
					result = receive(&endpoint_owned, &mut inbox) => result,
					result = tokio::signal::ctrl_c() => Ok(result?),
				}
			});
			receiver
				.join_next()
				.await
				.context("missing receive task")??
		}
	};
	let admission = async {
		match budget_url {
			Some(url) => budgeted_capture(root, url, Duration::from_secs(30), reader).await,
			None => reader.await,
		}
	};
	let received = tokio::select! {
		result = admission => result,
		result = &mut worker => {
			return result?;
		},
	};
	if received.is_err() {
		stats.cancelled.store(true, Relaxed);
	}
	receiver.shutdown().await;
	drop(controller_send);
	worker.await??;
	received
}

struct Processor<'a> {
	root: &'a Path,
	endpoint: &'a str,
	reserve: u64,
	bound: usize,
	byte_limit: usize,
	started_at: Option<chrono::DateTime<chrono::Utc>>,
	reported_drops: usize,
	last_batch_size: usize,
	max_batch_size: usize,
	max_durable_ms: u128,
}

impl<'a> Processor<'a> {
	fn new(
		root: &'a Path,
		endpoint: &'a str,
		reserve: u64,
		bound: usize,
		byte_limit: usize,
	) -> Self {
		Self {
			root,
			endpoint,
			reserve,
			bound,
			byte_limit,
			started_at: None,
			reported_drops: 0,
			last_batch_size: 0,
			max_batch_size: 0,
			max_durable_ms: 0,
		}
	}

	fn report(&mut self, stats: &Stats) -> Result<()> {
		let total = stats.dropped_messages.load(Relaxed);
		if total > self.reported_drops {
			event(
				self.root,
				"capture_loss",
				&format!(
					"receive buffer overflow: dropped_messages={} total_dropped_messages={total}",
					total - self.reported_drops,
				),
			)?;
			self.reported_drops = total;
		}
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
				"channel_dropped_messages": total,
				"last_batch_records": self.last_batch_size,
				"max_batch_records": self.max_batch_size,
				"max_receive_to_durable_ms": self.max_durable_ms,
			}),
		)
	}

	fn decode(&self, frame: Frame) -> Result<Option<spool::Record>> {
		let first = frame.message.get(0);
		if frame.message.len() != 1 || first.is_none_or(|part| part.len() > self.bound) {
			if let Some(part) = first {
				retain_rejected(
					self.root,
					&part[..part.len().min(self.bound)],
					"multipart/oversized: diagnostic first frame prefix only; incomplete",
					self.reserve,
				)?;
			}
			event(
				self.root,
				"rejected",
				"multipart/oversized compressed record; record lost",
			)?;
			return Ok(None);
		}
		let part = first.unwrap();
		match parser::decompress(part, self.bound) {
			Ok(value) => Ok(Some(spool::Record::encode(&value, frame.received_at)?)),
			Err(error) => {
				retain_rejected(self.root, part, &format!("{error:#}"), self.reserve)?;
				Ok(None)
			}
		}
	}

	fn run(
		mut self,
		mut queue: Queue,
		incoming: mpsc::Receiver<Input>,
		stats: &Stats,
	) -> Result<()> {
		let result = self.process(&mut queue, incoming, stats);
		let report = self.report(stats);
		if let Err(error) = result {
			event(self.root, "capture_failed", &format!("{error:#}"))?;
			return Err(error);
		}
		report?;
		if !stats.cancelled.load(Relaxed) {
			event(self.root, "capture_stop", "operator interrupt")?;
		}
		Ok(())
	}

	fn process(
		&mut self,
		queue: &mut Queue,
		incoming: mpsc::Receiver<Input>,
		stats: &Stats,
	) -> Result<()> {
		let mut batch = Vec::with_capacity(BATCH_RECORDS);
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
				queue.push_batch(&batch).with_context(|| {
					format!(
						"batch of {} records did not commit; possible loss",
						batch.len()
					)
				})?;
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
				return result;
			}
			if now >= report_at {
				self.report(stats)?;
				report_at = Instant::now() + STATUS_INTERVAL;
			}
			let deadline = report_at.min(flush_at.unwrap_or(report_at));
			match incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
				Ok(Input::Frame(frame)) => {
					stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
					if stats.cancelled.load(Relaxed) {
						return Ok(());
					}
					let received = frame.received;
					let processing_started = Instant::now();
					match self.decode(frame) {
						Ok(Some(record)) => {
							oldest.get_or_insert(received);
							flush_at.get_or_insert(processing_started + BATCH_WAIT);
							bytes += record.payload_len();
							batch.push(record);
						}
						Ok(None) => {}
						Err(error) => finished = Some(Err(error)),
					}
				}
				Ok(Input::Connected) => {
					self.started_at = Some(chrono::Utc::now());
					self.report(stats)?;
				}
				Ok(Input::Reconnect(reason, done)) => {
					event(self.root, "reconnect", reason)?;
					let _ = done.send(());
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
		tokio::time::timeout(Duration::from_secs(30), async {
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

	#[tokio::test]
	async fn pub_burst_is_durable_and_ordered() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let (mut pub_socket, mut sub_socket) = connected_pair().await?;
		let (send, incoming) = mpsc::channel();
		let stats = Arc::new(Stats::default());
		let mut inbox = Inbox {
			send,
			stats: stats.clone(),
			byte_limit: 8 * 1024 * 1024,
		};
		inbox.send.send(Input::Connected).unwrap();
		let path = root.to_owned();
		let worker = tokio::task::spawn_blocking(move || {
			let queue = Queue::open(&path, 1_000_000, 0)?;
			Processor::new(&path, "loopback", 0, 1024, 8 * 1024 * 1024).run(queue, incoming, &stats)
		});
		burst(&mut pub_socket, &mut sub_socket, &mut inbox, 1, 10_000).await?;
		drop(inbox);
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
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		spool::initialize(root)?;
		let (mut pub_socket, mut sub_socket) = connected_pair().await?;
		let queue = Queue::open(root, 1_000_000, 0)?;
		queue.set_busy_handler(|attempt| {
			BUSY.store(true, Relaxed);
			std::thread::sleep(Duration::from_millis(1));
			attempt < 5000
		})?;
		let spool::Reader::Sqlite(mut reader_db) = spool::Reader::open(root)? else {
			unreachable!();
		};
		let lock = reader_db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
		let (send, incoming) = mpsc::channel();
		let stats = Arc::new(Stats::default());
		let byte_limit = 1024;
		let mut inbox = Inbox {
			send,
			stats: stats.clone(),
			byte_limit,
		};
		inbox.send.send(Input::Connected).unwrap();
		let before = SystemTime::now()
			.duration_since(SystemTime::UNIX_EPOCH)?
			.as_secs();
		burst(&mut pub_socket, &mut sub_socket, &mut inbox, 1, 1).await?;
		let after = SystemTime::now()
			.duration_since(SystemTime::UNIX_EPOCH)?
			.as_secs();
		let path = root.to_owned();
		let worker_stats = stats.clone();
		let worker = tokio::task::spawn_blocking(move || {
			Processor::new(&path, "loopback", 0, 1024, byte_limit).run(
				queue,
				incoming,
				&worker_stats,
			)
		});
		tokio::time::timeout(Duration::from_secs(4), async {
			while !BUSY.load(Relaxed) {
				tokio::time::sleep(Duration::from_millis(1)).await;
			}
		})
		.await?;
		tokio::time::timeout(
			Duration::from_secs(4),
			burst(&mut pub_socket, &mut sub_socket, &mut inbox, 2, 100),
		)
		.await??;
		let losses = stats.dropped_messages.load(Relaxed);
		assert!(losses > 0 && losses < 100);
		assert!(stats.high_water_bytes.load(Relaxed) <= byte_limit);
		assert_eq!(
			lock.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, u64>(0))?,
			0
		);
		// Delay commit until the wall-clock receive timestamp is distinguishable.
		tokio::time::sleep(Duration::from_secs(1)).await;
		lock.rollback()?;
		drop(inbox);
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
		assert!((before..=after).contains(&captured_at));
		let status: serde_json::Value = crate::storage::load(&root.join("listener.json"))?;
		assert_eq!(status["channel_dropped_messages"], losses);
		assert_eq!(status["channel_depth_bytes"], 0);
		assert!(status["max_receive_to_durable_ms"].as_u64().unwrap() >= 1000);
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
