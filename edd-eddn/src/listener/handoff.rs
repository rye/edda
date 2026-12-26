//! What the receive task hands over to the processing thread.
use super::{CaptureStatus, Timestamp, status::Stats};
use std::{
	sync::{Arc, Mutex, MutexGuard, atomic::Ordering::Relaxed, mpsc},
	time::{Instant, SystemTime},
};
use zeromq::ZmqMessage;

pub(super) struct Frame {
	pub(super) message: ZmqMessage,
	pub(super) oversized: bool,
	pub(super) received_at: SystemTime,
	pub(super) received: Instant,
	pub(super) charge: usize,
}

pub(super) enum Input {
	Frame(Frame),
	Lifecycle,
}

#[derive(Default)]
pub(super) struct Lifecycle {
	pub(super) connected: Option<Timestamp>,
	pub(super) reconnect: Option<(Timestamp, &'static str)>,
	pub(super) first_reconnect: Option<(Timestamp, &'static str)>,
	pub(super) reconnects: usize,
}

pub(super) struct Handoff {
	pub(super) sender: Option<mpsc::Sender<Input>>,
	pub(super) lifecycle: Lifecycle,
	pub(super) drop_times: Option<(Timestamp, Timestamp)>,
	pub(super) failure: Option<String>,
	// The processor stores what it has, and then ends capture with an error.
	pub(super) finishing: bool,
	// The capture task unwound and left the processor as the last lock holder.
	pub(super) orphaned: bool,
}

pub(super) struct Shared {
	pub(super) stats: Arc<Stats>,
	pub(super) handoff: Mutex<Handoff>,
}

impl Shared {
	pub(super) fn with_status(status: CaptureStatus) -> (Arc<Self>, mpsc::Receiver<Input>) {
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

	pub(super) fn handoff(&self) -> MutexGuard<'_, Handoff> {
		self.handoff
			.lock()
			.expect("no thread panics while it holds the handoff")
	}

	pub(super) fn close(&self, failure: Option<String>) {
		let mut handoff = self.handoff();
		if let Some(failure) = failure {
			handoff.failure.get_or_insert(failure);
			self.stats.cancelled.store(true, Relaxed);
		}
		handoff.sender.take();
	}

	/// Stop receiving without giving up what was received. Returns whether
	/// input was open.
	pub(super) fn finish(&self) -> bool {
		let mut handoff = self.handoff();
		handoff.finishing = true;
		handoff.sender.take().is_some()
	}
}

/// Close capture input if the capture task unwinds. The processor still
/// holds the spool lock, so it drains what it received, records the failure,
/// and exits instead of waiting for input that can no longer arrive.
pub(super) struct CloseInputOnPanic(pub(super) Arc<Shared>);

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
