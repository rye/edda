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

/// Read capture telemetry without accessing the spool or blocking on its writer.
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
	/// Publish failure information for a host that supervises capture.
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
