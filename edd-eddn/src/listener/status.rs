//! What a host can read about capture at any time.
use super::Timestamp;
use std::sync::{
	Arc, Mutex, MutexGuard,
	atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::Relaxed},
};

#[derive(Default)]
pub(super) struct Stats {
	pub(super) retry: Mutex<RetryStatus>,
	running: AtomicBool,
	pub(super) connected: AtomicBool,
	pub(super) last_frame_ms: AtomicI64,
	pub(super) loss_events: AtomicUsize,
	pub(super) queued_bytes: AtomicUsize,
	pub(super) high_water_bytes: AtomicUsize,
	total_dropped_messages: AtomicUsize,
	pub(super) dropped_messages: AtomicUsize,
	pub(super) closed_input_drops: AtomicUsize,
	pub(super) processor_drops: AtomicUsize,
	pub(super) cancelled: AtomicBool,
}

impl Stats {
	pub(super) fn retry(&self) -> MutexGuard<'_, RetryStatus> {
		self.retry
			.lock()
			.expect("no thread panics while it holds the retry status")
	}

	pub(super) fn begin_attempt(&self) {
		self.cancelled.store(false, Relaxed);
		self.queued_bytes.store(0, Relaxed);
		self.high_water_bytes.store(0, Relaxed);
		self.dropped_messages.store(0, Relaxed);
		self.closed_input_drops.store(0, Relaxed);
		self.processor_drops.store(0, Relaxed);
	}

	pub(super) fn record_drop(&self, attempt_counter: &AtomicUsize) {
		attempt_counter.fetch_add(1, Relaxed);
		self.total_dropped_messages.fetch_add(1, Relaxed);
	}
}

/// A handle to read how a [`Listener`](crate::Listener) is doing, at any time and without waiting
/// for it.
///
/// Get it from [`Listener::status`](crate::Listener::status). It keeps working after the listener
/// has ended. A program that starts listeners again and again can use one handle for all of them
/// with [`Listener::with_status`](crate::Listener::with_status). It then tells the handle about
/// its plans with [`retry_scheduled`](Self::retry_scheduled) and
/// [`retry_started`](Self::retry_started). A clone refers to the same status.
#[derive(Clone, Default)]
pub struct CaptureStatus(pub(super) Arc<Stats>);

impl std::fmt::Debug for CaptureStatus {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("CaptureStatus").finish_non_exhaustive()
	}
}

#[derive(Clone, Default)]
pub(super) struct RetryStatus {
	failed: bool,
	last_error: Option<String>,
	restarts: usize,
	next_retry_at: Option<Timestamp>,
	pub(super) storage_retrying_since: Option<Timestamp>,
}

/// The state of capture at one moment, from [`CaptureStatus::snapshot`].
///
/// The numbers count from the creation of the status handle, across all listeners that use it.
#[derive(Debug, serde::Serialize)]
pub struct Snapshot {
	/// Whether the thread of a listener is running.
	pub running: bool,
	/// Whether the listener is connected to EDDN and has subscribed to its messages.
	pub connected: bool,
	/// When the last message arrived, by the clock of this computer.
	///
	/// `None` if none has arrived yet.
	pub last_frame_at: Option<Timestamp>,
	/// How many bytes have been received and are not processed yet. They are only in memory.
	pub channel_depth_bytes: usize,
	/// How many received messages were lost, for example because the buffer was full or capture gave
	/// up on storage.
	pub dropped_messages: usize,
	/// How often messages may have been lost.
	///
	/// This counts lost connections and unreadable messages too, so it is not a number of messages.
	pub loss_events: usize,
	/// Whether the last attempt failed and no new one has started since.
	pub failed: bool,
	/// Why the last failed attempt ended. It stays when a new attempt starts.
	pub last_error: Option<String>,
	/// How often a new attempt was started after a failure.
	pub restarts: usize,
	/// When the next attempt is planned, or `None` if none is planned.
	pub next_retry_at: Option<Timestamp>,
	/// Since when storage has refused to write. The listener is trying again.
	///
	/// `None` if storage works.
	pub storage_retrying_since: Option<Timestamp>,
}

impl CaptureStatus {
	/// Reads the current state of the capture.
	///
	/// # Panics
	/// Panics if the capture status lock is poisoned.
	#[must_use]
	pub fn snapshot(&self) -> Snapshot {
		let stats = &self.0;
		let last_frame_ms = stats.last_frame_ms.load(Relaxed);
		let retry = stats.retry().clone();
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
	/// Records that an attempt has failed and when the next one is planned.
	///
	/// The program that runs the listeners calls this. A listener does not do it itself.
	///
	/// # Panics
	/// Panics if the capture status lock is poisoned.
	pub fn retry_scheduled(&self, error: String, next_retry_at: Timestamp) {
		let mut status = self.0.retry();
		status.failed = true;
		status.last_error = Some(error);
		status.next_retry_at = Some(next_retry_at);
	}

	/// Records that a new attempt has started.
	///
	/// # Panics
	/// Panics if the capture status lock is poisoned.
	pub fn retry_started(&self) {
		let mut status = self.0.retry();
		status.failed = false;
		status.restarts += 1;
		status.next_retry_at = None;
	}

	/// Records that no further attempt is planned.
	///
	/// # Panics
	/// Panics if the capture status lock is poisoned.
	pub fn retry_cancelled(&self) {
		self.0.retry().next_retry_at = None;
	}
}

/// Report a stopped capture once its thread finishes, including after a panic.
pub(super) struct Running(CaptureStatus);

impl Running {
	pub(super) fn start(status: CaptureStatus) -> Self {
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
