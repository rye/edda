use crate::safe_cause;
use anyhow::Error;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Keeps a log from repeating why something fails that is tried again and again.
///
/// Keep one for each thing that is tried. The [crate page](crate) has an example.
#[derive(Debug, Default)]
pub struct CauseLog(Mutex<Option<String>>);

impl CauseLog {
	/// Notes a failure, and returns what to write to the log.
	///
	/// That is the [`safe_cause()`] of the error, or `None` if the try before failed with
	/// the same cause.
	pub fn failed(&self, error: &Error) -> Option<String> {
		let cause = safe_cause(error);
		let mut last = self.last();
		if last.as_ref() == Some(&cause) {
			return None;
		}
		*last = Some(cause.clone());
		Some(cause)
	}

	/// Notes a success, and returns whether the try before had failed.
	///
	/// The next failure is logged again, whatever its cause is.
	pub fn succeeded(&self) -> bool {
		self.last().take().is_some()
	}

	fn last(&self) -> MutexGuard<'_, Option<String>> {
		self.0.lock().unwrap_or_else(PoisonError::into_inner)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::anyhow;

	#[test]
	fn a_cause_is_named_once_until_it_changes_or_ends() {
		let log = CauseLog::default();
		assert!(!log.succeeded());
		assert_eq!(log.failed(&anyhow!("first")).as_deref(), Some("first"));
		assert_eq!(log.failed(&anyhow!("first")), None);
		assert_eq!(log.failed(&anyhow!("second")).as_deref(), Some("second"));
		assert!(log.succeeded());
		assert!(!log.succeeded());
		assert_eq!(log.failed(&anyhow!("second")).as_deref(), Some("second"));
	}
}
