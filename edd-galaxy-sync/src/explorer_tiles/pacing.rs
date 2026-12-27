//! How many blocks one range read asks for, and how long the build rests after it.
use std::time::Duration;

/// Quick reads in a row before a reduced size is doubled again.
const QUICK_READS: u32 = 64;

/// The size of the range reads. A size that was reduced because a read took too long
/// stays for the reads after it, and grows back once the disk is quick again.
pub(super) struct Ranges {
	most: u64,
	now: u64,
	quick: u32,
}

impl Ranges {
	/// `reduced` is what an earlier run of the same build came down to.
	pub(super) fn new(most: u64, reduced: Option<u64>) -> Self {
		Self {
			most,
			now: reduced.map_or(most, |blocks| blocks.clamp(1, most)),
			quick: 0,
		}
	}

	pub(super) fn blocks(&self) -> u64 {
		self.now
	}

	pub(super) fn reduced(&self) -> Option<u64> {
		(self.now < self.most).then_some(self.now)
	}

	/// Notes a read that asked for `asked` blocks and got `got` of them in `took`.
	pub(super) fn note(&mut self, asked: u64, got: u64, took: Duration, timeout: Duration) {
		if got < asked {
			self.now = got.max(1);
			self.quick = 0;
		} else if self.now < self.most {
			// Twice the blocks then still take less than half of the timeout.
			self.quick = if took < timeout / 4 {
				self.quick + 1
			} else {
				0
			};
			if self.quick == QUICK_READS {
				self.now = (2 * self.now).min(self.most);
				self.quick = 0;
			}
		}
	}
}

/// The rest after a read: a share of its time, so that a slow disk gets longer rests,
/// but at least `least`.
pub(super) fn rest(least: Duration, percent: u32, read: Duration) -> Duration {
	least.max(read * percent / 100)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_reduced_range_stays_reduced_until_reads_are_quick() {
		let timeout = Duration::from_secs(20);
		let (quick, slow) = (Duration::from_secs(1), Duration::from_secs(6));
		let mut ranges = Ranges::new(128, None);
		ranges.note(128, 128, quick, timeout);
		assert_eq!((ranges.blocks(), ranges.reduced()), (128, None));
		ranges.note(128, 32, timeout, timeout);
		assert_eq!((ranges.blocks(), ranges.reduced()), (32, Some(32)));
		for _ in 0..1000 {
			ranges.note(32, 32, slow, timeout);
		}
		for _ in 1..QUICK_READS {
			ranges.note(32, 32, quick, timeout);
		}
		assert_eq!(ranges.blocks(), 32);
		ranges.note(32, 32, quick, timeout);
		assert_eq!(ranges.blocks(), 64);
		for _ in 0..QUICK_READS {
			ranges.note(64, 64, quick, timeout);
		}
		assert_eq!((ranges.blocks(), ranges.reduced()), (128, None));
		// The next run goes on with the reduced size, within its own limit.
		assert_eq!(Ranges::new(128, Some(32)).blocks(), 32);
		assert_eq!(Ranges::new(8, Some(32)).blocks(), 8);
	}

	#[test]
	fn a_rest_grows_with_the_read() {
		let least = Duration::from_millis(25);
		let rested = |percent, read| rest(least, percent, Duration::from_millis(read)).as_millis();
		assert_eq!(rested(50, 10), 25);
		assert_eq!(rested(50, 8000), 4000);
		assert_eq!(rested(0, 8000), 25);
	}
}
