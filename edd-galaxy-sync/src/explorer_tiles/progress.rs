//! When a long phase last reported.
use std::time::{Duration, Instant};

const PROGRESS_INTERVAL: Duration = Duration::from_secs(15);

pub(super) struct Progress {
	pub(super) started: Instant,
	last: Instant,
}

impl Progress {
	pub(super) fn new() -> Self {
		let now = Instant::now();
		Self {
			started: now,
			last: now,
		}
	}

	pub(super) fn due(&mut self) -> bool {
		if self.last.elapsed() >= PROGRESS_INTERVAL {
			self.last = Instant::now();
			return true;
		}
		false
	}
}
