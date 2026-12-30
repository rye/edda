use super::{handoff::Input, processor::BATCH_RECORDS, receiver::receive_one, *};
use crate::{
	retry::Gate,
	spool::{self, Limits, Queue, Record},
	storage::atomic,
};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::json;
use std::{
	sync::{Mutex, atomic::AtomicBool, mpsc},
	time::{Instant, SystemTime},
};
use zeromq::{PubSocket, Socket, SocketRecv, SocketSend};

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
	NaturalInterrupt,
	SignalError,
	SignalErrorDuringDrain,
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
			Queue::open_locked(lock, Limits::quota(max))
		},
		move |mut inbox| async move {
			let _ = online.send(Arc::clone(&inbox.shared));
			start_reading.await?;
			let at = chrono::Utc::now();
			inbox.transition(at, None)?;
			for n in 1..=300 {
				inbox.enqueue(wire(n)?.into(), at.into(), Instant::now())?;
			}
			let _ = queued.send(());
			assert!(!matches!(exit, Exit::Panic), "fixture receive panic");
			if matches!(exit, Exit::NaturalInterrupt) {
				return Ok(());
			}
			std::future::pending().await
		},
		async move || interrupted.lock().await.recv().await.unwrap_or(Ok(())),
		move |admit| async move {
			admit.grant().await?;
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
		let signal_error = || Err(std::io::Error::other("fixture signal failure"));
		match exit {
			Exit::Interrupt
			| Exit::SecondInterrupt
			| Exit::SignalErrorDuringDrain
			| Exit::BudgetDuringDrain => interrupt.send(Ok(())).unwrap(),
			Exit::SignalError => interrupt.send(signal_error()).unwrap(),
			Exit::Budget => refuse.lock().unwrap().take().unwrap().send(()).unwrap(),
			Exit::Processor | Exit::Panic | Exit::NaturalInterrupt => {}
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
			Exit::SecondInterrupt | Exit::NaturalInterrupt => interrupt.send(Ok(())).unwrap(),
			Exit::SignalErrorDuringDrain => interrupt.send(signal_error()).unwrap(),
			Exit::BudgetDuringDrain => refuse.lock().unwrap().take().unwrap().send(()).unwrap(),
			_ => {}
		}
		if matches!(
			exit,
			Exit::SecondInterrupt
				| Exit::NaturalInterrupt
				| Exit::SignalErrorDuringDrain
				| Exit::BudgetDuringDrain
		) {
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
	if matches!(exit, Exit::Interrupt) {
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
				Exit::SecondInterrupt | Exit::NaturalInterrupt => "second operator interrupt",
				Exit::SignalError | Exit::SignalErrorDuringDrain => "fixture signal failure",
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
async fn first_interrupt_during_natural_drain_abandons_backlog() -> Result<()> {
	shutdown_fixture(Exit::NaturalInterrupt).await
}

#[tokio::test]
async fn failing_host_signal_fails_capture_and_counts_abandonment() -> Result<()> {
	shutdown_fixture(Exit::SignalError).await
}

#[tokio::test]
async fn failing_host_signal_during_drain_abandons_the_backlog() -> Result<()> {
	shutdown_fixture(Exit::SignalErrorDuringDrain).await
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
	let queue = Queue::open(root, Limits::quota(10_000))?;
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
		shared: Arc::clone(&shared),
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
		shared: Arc::clone(&shared),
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
	let _owner = Queue::open(root, Limits::quota(1_000_000))?;
	EventLog::new(root, Gate::default()).record(CaptureEventKind::CaptureStart, "fixture owner");
	let path = root.join("capture-events.jsonl");
	let before = std::fs::read(&path)?;
	let error = capture(
		Processor::new(root, "synthetic", 0, 1024, 8192),
		|lock| Queue::open_locked(lock, Limits::quota(1_000_000)),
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
async fn closed_control_mailbox_is_not_an_operator_interrupt() -> Result<()> {
	let (controller, mut control) = control::channel();
	let (cancel, mut cancelled) = oneshot::channel();
	drop(controller);

	{
		let mut shutdown = std::pin::pin!(command_shutdown(&mut control, &mut cancelled));
		// Poll without a timer or a receiver task: closure alone must wait.
		std::future::poll_fn(|cx| {
			assert!(shutdown.as_mut().poll(cx).is_pending());
			std::task::Poll::Ready(())
		})
		.await;
		drop(cancel);
		// Host cancellation remains independent of the command mailbox.
		shutdown.await?;
	}
	let mut draining = std::pin::pin!(command_shutdown(&mut control, &mut cancelled));
	std::future::poll_fn(|cx| {
		assert!(draining.as_mut().poll(cx).is_pending());
		std::task::Poll::Ready(())
	})
	.await;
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
	let listener = listener.with_admission(|admit| async move {
		admit.grant().await?;
		tokio::time::sleep(Duration::from_millis(200)).await;
		let monitor = || -> Result<()> { panic!("fixture monitor panic") };
		monitor()
	});
	let run = listener.run(|lock| Queue::open_locked(lock, Limits::quota(1_000_000)));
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
	let admit_capture = |admit: Admission| async {
		admit.grant().await?;
		std::future::pending().await
	};
	let _ = capture(
		Processor::new(root, "synthetic", 0, 1024, 8192),
		|lock| Queue::open_locked(lock, Limits::quota(1_000_000)),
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
		|lock| Queue::open_locked(lock, Limits::quota(1_000_000)),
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
		shared: Arc::clone(&shared),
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
		shared: Arc::clone(&shared),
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
		Schemas(Arc::clone(&stored)),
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
		|lock| Queue::open_locked(lock, Limits::quota(1_000_000)),
		move |mut inbox| async move {
			inbox.transition(connected_at, None)?;
			inbox.enqueue(vec![42u8; 2048].into(), connected_at.into(), Instant::now())?;
			inbox.transition(reconnect_at, Some("fixture reconnect"))?;
			Ok(())
		},
		std::future::pending,
		|admit| async {
			admit.grant().await?;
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
		line.contains("\"kind\":\"reconnect\"") && line.contains(&json!(reconnect_at).to_string())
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
		shared: Arc::clone(&shared),
		byte_limit: 8 * 1024 * 1024,
		record_bound: 1024,
	};
	inbox.transition(chrono::Utc::now(), None)?;
	let worker_shared = Arc::clone(&shared);
	let path = root.to_owned();
	let worker = tokio::task::spawn_blocking(move || {
		let queue = Queue::open(&path, Limits::quota(1_000_000))?;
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
	let queue = Queue::open(root, Limits::quota(1_000_000))?;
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
		shared: Arc::clone(&shared),
		byte_limit,
		record_bound: 512,
	};
	inbox.transition(chrono::Utc::now(), None)?;
	let received_at = SystemTime::UNIX_EPOCH + Duration::from_secs(123);
	inbox.enqueue(wire(1)?.into(), received_at, Instant::now())?;
	let path = root.to_owned();
	let worker_shared = Arc::clone(&shared);
	let worker = tokio::task::spawn_blocking(move || {
		Processor::new(&path, "loopback", 0, 1024, byte_limit).run(queue, incoming, &worker_shared)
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

#[tokio::test]
async fn controller_drains_before_admission_without_opening_sink() -> Result<()> {
	let dir = tempfile::tempdir()?;
	spool::initialize(dir.path())?;
	let listener = Listener::new(Config {
		spool_root: dir.path().into(),
		..Config::default()
	})?
	.with_admission(|admission| async move {
		// Keep the permission while waiting, but never grant it.
		let _admission = admission;
		std::future::pending().await
	});
	let controller = listener.controller();
	let mut state = controller.state();
	let run = listener.run(|_| -> Result<Queue> { unreachable!("capture was never admitted") });
	let controls = async {
		state
			.wait_for(|state| *state == CaptureState::WaitingForAdmission)
			.await?;
		controller.drain().await?;
		Ok::<_, anyhow::Error>(())
	};
	let (result, accepted) =
		tokio::time::timeout(TEST_TIMEOUT, async { tokio::join!(run, controls) }).await?;
	accepted?;
	result?;
	assert_eq!(*state.borrow(), CaptureState::Stopped);
	CaptureLock::acquire(dir.path())?;
	Ok(())
}

#[tokio::test]
async fn a_dropped_admission_capability_cannot_start_capture() -> Result<()> {
	let dir = tempfile::tempdir()?;
	spool::initialize(dir.path())?;
	let listener = Listener::new(Config {
		spool_root: dir.path().into(),
		..Config::default()
	})?
	.with_admission(|admission| async move {
		drop(admission);
		std::future::pending().await
	});
	let controller = listener.controller();
	let error = tokio::time::timeout(
		TEST_TIMEOUT,
		listener.run(|_| -> Result<Queue> { unreachable!("capture was never admitted") }),
	)
	.await?
	.unwrap_err();
	assert!(error.to_string().contains("capture admission ended"));
	assert_eq!(*controller.state().borrow(), CaptureState::Failed);
	CaptureLock::acquire(dir.path())?;
	Ok(())
}

#[tokio::test]
async fn dropping_run_before_admission_ends_attempt_and_releases_lock() -> Result<()> {
	let dir = tempfile::tempdir()?;
	spool::initialize(dir.path())?;
	let listener = Listener::new(Config {
		spool_root: dir.path().into(),
		..Config::default()
	})?
	.with_admission(|admission| async move {
		let _admission = admission;
		std::future::pending().await
	});
	let mut state = listener.controller().state();
	let run = tokio::spawn(
		listener.run(|_| -> Result<Queue> { unreachable!("capture was never admitted") }),
	);
	tokio::time::timeout(
		TEST_TIMEOUT,
		state.wait_for(|state| *state == CaptureState::WaitingForAdmission),
	)
	.await??;
	run.abort();
	assert!(run.await.unwrap_err().is_cancelled());
	tokio::time::timeout(
		TEST_TIMEOUT,
		state.wait_for(|state| *state == CaptureState::Stopped),
	)
	.await??;
	CaptureLock::acquire(dir.path())?;
	Ok(())
}

#[tokio::test]
async fn host_cancellation_during_active_processor_drains_and_releases_lock() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	spool::initialize(root)?;
	let (controller, mut control) = control::channel();
	let (cancel, mut cancelled) = oneshot::channel();
	let (queued, received) = oneshot::channel();
	let attempt = capture_controlled(
		Processor::new(root, "synthetic", 0, 1024, 1024 * 1024),
		|lock| Queue::open_locked(lock, Limits::quota(1_000_000)),
		move |mut inbox| async move {
			let at = chrono::Utc::now();
			inbox.transition(at, None)?;
			inbox.enqueue(wire(1)?.into(), at.into(), Instant::now())?;
			let _ = queued.send(());
			std::future::pending().await
		},
		&mut cancelled,
		&mut control,
		controller.clone(),
		|admit| async {
			admit.grant().await?;
			std::future::pending().await
		},
		CaptureStatus::default(),
	);
	let drop_host = async {
		received.await?;
		assert_eq!(*controller.state().borrow(), CaptureState::Running);
		// Listener::run owns precisely this sender; aborting that future
		// closes it even when a controller clone still exists.
		drop(cancel);
		Ok::<_, anyhow::Error>(())
	};
	let (result, cancelled) =
		tokio::time::timeout(TEST_TIMEOUT, async { tokio::join!(attempt, drop_host) }).await?;
	cancelled?;
	result?;
	assert_eq!(spool::Reader::open(root)?.latest()?, 1);
	CaptureLock::acquire(root)?;
	Ok(())
}

#[tokio::test]
async fn dropping_run_during_active_capture_stops_only_after_the_processor_exits() -> Result<()> {
	/// Keeps the processor from exiting until the test releases it.
	struct Held(mpsc::Receiver<()>);
	impl Drop for Held {
		fn drop(&mut self) {
			let _ = self.0.recv_timeout(TEST_TIMEOUT);
		}
	}
	impl Sink for Held {
		fn write_batch(&mut self, _: &[Record]) -> Result<()> {
			Ok(())
		}
	}
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	spool::initialize(root)?;
	let listener = Listener::new(Config {
		spool_root: root.into(),
		// Nothing answers here: the receiver keeps reconnecting.
		endpoint: "tcp://127.0.0.1:1".into(),
		reserve_bytes: 0,
		..Config::default()
	})?;
	let mut state = listener.controller().state();
	let (release, held) = mpsc::channel();
	let mut sink = Some(Held(held));
	let run = tokio::spawn(listener.run(move |_| sink.take().context("sink opened twice")));
	tokio::time::timeout(
		TEST_TIMEOUT,
		state.wait_for(|state| *state == CaptureState::Running),
	)
	.await??;
	run.abort();
	assert!(run.await.unwrap_err().is_cancelled());
	tokio::time::timeout(
		TEST_TIMEOUT,
		state.wait_for(|state| *state == CaptureState::Draining),
	)
	.await??;
	CaptureLock::acquire(root).unwrap_err();
	assert_eq!(*state.borrow(), CaptureState::Draining);
	release.send(())?;
	let last = *tokio::time::timeout(
		TEST_TIMEOUT,
		state.wait_for(|state| matches!(state, CaptureState::Stopped | CaptureState::Failed)),
	)
	.await??;
	assert_eq!(last, CaptureState::Stopped);
	CaptureLock::acquire(root)?;
	let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
	assert!(events.contains("\"kind\":\"capture_start\""));
	assert!(
		events
			.lines()
			.last()
			.unwrap()
			.contains("\"kind\":\"capture_stop\"")
	);
	Ok(())
}
