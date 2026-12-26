//! Captures EDDN messages into a sink until it is told to stop.
use crate::{
	Config,
	events::EventLog,
	retry::{self, ExecutableGone},
	spool::CaptureLock,
};
use anyhow::{Context, Result, ensure};
use handoff::{CloseInputOnPanic, Shared};
use processor::Processor;
use receiver::{Inbox, receive};
use status::{Running, Stats};
use std::{
	pin::Pin,
	sync::{Arc, atomic::Ordering::Relaxed},
	time::Duration,
};
use tokio::sync::oneshot;

mod handoff;
#[cfg(test)]
mod outage_tests;
mod processor;
mod receiver;
mod sink;
mod status;
#[cfg(test)]
mod tests;

pub use sink::Sink;
pub use status::{CaptureStatus, Snapshot};

type Timestamp = chrono::DateTime<chrono::Utc>;
type Monitor = Pin<Box<dyn Future<Output = Result<()>>>>;
type Admission = Box<dyn FnOnce(oneshot::Sender<()>) -> Monitor + Send>;

/// How long the final event records are retried.
const FINAL_EVENTS: Duration = Duration::from_secs(1);

pub struct Listener {
	config: Config,
	status: CaptureStatus,
	admission: Admission,
}

impl std::fmt::Debug for Listener {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Listener").finish_non_exhaustive()
	}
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
	let events = Arc::clone(&processor.events);
	let writer_lock = capture_lock.clone();
	status.0.begin_attempt();
	let byte_limit = processor.byte_limit;
	let record_bound = processor.bound;
	let drain_limit = processor.drain_limit;
	let (shared, incoming) = Shared::with_status(status);
	let _close_input = CloseInputOnPanic(Arc::clone(&shared));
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

	let worker_shared = Arc::clone(&shared);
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
				shared: Arc::clone(&shared),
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
