//! Captures EDDN messages into a sink until it is told to stop.
use crate::{
	Config,
	events::{CaptureEventKind, EventLog},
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

mod control;
mod handoff;
#[cfg(test)]
mod outage_tests;
mod processor;
mod receiver;
mod sink;
mod status;
#[cfg(test)]
mod tests;

pub use control::{Admission, CaptureController, CaptureState, ControlError};
use control::{Control, Transition};
pub use sink::Sink;
pub use status::{CaptureStatus, Snapshot};

type Timestamp = chrono::DateTime<chrono::Utc>;
type Monitor = Pin<Box<dyn Future<Output = Result<()>>>>;
type Budget = Box<dyn FnOnce(Admission) -> Monitor + Send>;

/// How long the final event records are retried.
const FINAL_EVENTS: Duration = Duration::from_secs(1);

pub struct Listener {
	config: Config,
	status: CaptureStatus,
	admission: Budget,
	controller: CaptureController,
	control: Control,
}

impl std::fmt::Debug for Listener {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Listener").finish_non_exhaustive()
	}
}

impl Listener {
	/// Creates a listener for one attempt to capture, without connecting yet.
	///
	/// # Errors
	/// Returns an error if the spool root, the record bound or the storage retry limit is
	/// invalid.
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
		let (controller, control) = control::channel();
		Ok(Self {
			controller,
			control,
			config,
			status: CaptureStatus::default(),
			admission: Box::new(|admit| {
				Box::pin(async {
					admit.grant().await?;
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
		admission: impl FnOnce(Admission) -> F + Send + 'static,
	) -> Self {
		self.admission = Box::new(|admit| Box::pin(admission(admit)));
		self
	}

	/// Access the controller for this attempt before starting it.
	#[must_use]
	pub fn controller(&self) -> CaptureController {
		self.controller.clone()
	}

	/// Drive capture until shutdown or failure. The sink is opened on the
	/// processing thread before the socket connects, again if storage refuses
	/// at first.
	///
	/// Use the [`controller`](Self::controller) to stop capture:
	/// [`drain`](CaptureController::drain) stores what was received,
	/// [`force`](CaptureController::force) then abandons the remaining backlog,
	/// and [`until_shutdown`](CaptureController::until_shutdown) maps host
	/// shutdown notifications to both. Dropping the returned future after it was
	/// first polled also starts a graceful drain, which finishes on the worker
	/// thread.
	///
	/// # Errors
	/// Returns an error if capture fails, including an unsuccessful shutdown drain.
	pub async fn run<S: Sink>(
		self,
		open_sink: impl FnMut(&CaptureLock) -> Result<S> + Send + 'static,
	) -> Result<()> {
		let (done, finished) = oneshot::channel();
		// Dropping the host future also requests shutdown on the worker thread.
		let (_cancel, mut cancelled) = oneshot::channel::<()>();
		std::thread::Builder::new()
			.name("eddn-receiver".into())
			.spawn(move || {
				let config = self.config;
				let mut control = self.control;
				let controller = self.controller;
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
						runtime.block_on(capture_controlled(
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
							&mut cancelled,
							&mut control,
							controller,
							self.admission,
							status,
						))
					});
				drop(running);
				control.state(if result.is_ok() {
					CaptureState::Stopped
				} else {
					CaptureState::Failed
				});
				let _ = done.send(result);
			})
			.context("start EDDN receiver thread")?;
		finished
			.await
			.context("EDDN receiver thread exited unexpectedly")?
	}
}

#[expect(
	clippy::too_many_arguments,
	reason = "capture attempt owns the independent control, host budget and data paths"
)]
async fn capture_controlled<R, S, B>(
	mut processor: Processor,
	open_sink: impl FnMut(&CaptureLock) -> Result<S> + Send + 'static,
	receive: impl FnOnce(Inbox) -> R,
	cancelled: &mut oneshot::Receiver<()>,
	control: &mut Control,
	controller: CaptureController,
	budget: impl FnOnce(Admission) -> B,
	status: CaptureStatus,
) -> Result<()>
where
	R: Future<Output = Result<()>> + Send + 'static,
	S: Sink,
	B: Future<Output = Result<()>>,
{
	// Hold ownership through final event publication, including after the
	// processor drops the sink. Refused contenders never publish events.
	let Some(capture_lock) = processor
		.acquire(&mut async || command_shutdown(control, cancelled).await)
		.await?
	else {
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
	control.state(CaptureState::WaitingForAdmission);
	let (ready, started) = oneshot::channel();
	let (admission, mut admission_closed) = Control::admission(controller);
	let mut budget = std::pin::pin!(budget(admission));
	if !wait_admission(
		control,
		cancelled,
		&mut admission_closed,
		budget.as_mut(),
		&events,
	)
	.await?
	{
		return Ok(());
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
	let state = control.state_sender();
	let outcome = async {
		let read = async {
			started.await.context("capture processor failed to start")?;
			state.send_replace(CaptureState::Running);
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
			result = command_shutdown(control, cancelled) => result.map_err(Into::into),
		};
		control.begin_draining();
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
			result = command_shutdown(control, cancelled) => result.map_err(anyhow::Error::from).and_then(|()| Err(anyhow::anyhow!("second operator interrupt"))),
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
		Ok(()) => events.record(CaptureEventKind::CaptureStop, "operator interrupt"),
		Err(error) => events.record(CaptureEventKind::CaptureFailed, &format!("{error:#}")),
	}
	events.finish(FINAL_EVENTS);
	drop(capture_lock);
	outcome
}

/// Wait for the budget monitor to grant permission while also honoring shutdown.
async fn wait_admission<B: Future<Output = Result<()>>>(
	control: &mut Control,
	cancelled: &mut oneshot::Receiver<()>,
	admission_closed: &mut oneshot::Receiver<()>,
	budget: Pin<&mut B>,
	events: &EventLog,
) -> Result<bool> {
	tokio::select! {
		biased;
		result = budget => {
			if let Err(error) = &result {
				events.record(CaptureEventKind::CaptureFailed, &format!("{error:#}"));
				events.finish(FINAL_EVENTS);
			}
			result.map(|()| false)
		}
		_ = admission_closed => Err(anyhow::anyhow!("capture admission ended")),
		transition = control.next() => match transition {
			Some(Transition::Admit) => Ok(true),
			Some(Transition::Abort(error)) => Err(error.into()),
			_ => Ok(false),
		},
		_ = cancelled => Ok(false),
	}
}

#[cfg(test)]
async fn capture<R, S, B>(
	processor: Processor,
	open_sink: impl FnMut(&CaptureLock) -> Result<S> + Send + 'static,
	receive: impl FnOnce(Inbox) -> R,
	shutdown: impl AsyncFnMut() -> std::io::Result<()>,
	budget: impl FnOnce(Admission) -> B,
	status: CaptureStatus,
) -> Result<()>
where
	R: Future<Output = Result<()>> + Send + 'static,
	S: Sink,
	B: Future<Output = Result<()>>,
{
	let (controller, mut control) = control::channel();
	let (_cancel, mut cancelled) = oneshot::channel();
	let result = controller
		.until_shutdown(
			capture_controlled(
				processor,
				open_sink,
				receive,
				&mut cancelled,
				&mut control,
				controller.clone(),
				budget,
				status,
			),
			shutdown,
		)
		.await;
	control.state(if result.is_ok() {
		CaptureState::Stopped
	} else {
		CaptureState::Failed
	});
	result
}

async fn command_shutdown(
	control: &mut Control,
	cancelled: &mut oneshot::Receiver<()>,
) -> std::io::Result<()> {
	tokio::select! {
		biased;
		_ = &mut *cancelled, if !cancelled.is_terminated() => Ok(()),
		// A listener may run without an external controller. When its
		// admission capability is consumed, the mailbox can close normally.
		// Only an actual command or host cancellation requests shutdown.
		transition = async {
			match control.next().await {
				Some(transition) => transition,
				None => std::future::pending().await,
			}
		} => match transition {
			Transition::Abort(error) => Err(error),
			_ => Ok(()),
		},
	}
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
				CaptureEventKind::CaptureLoss,
				&format!("{reason}: dropped_messages={dropped}"),
			);
		}
	}
}
