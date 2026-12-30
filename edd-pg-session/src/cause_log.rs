use crate::safe_cause;
use anyhow::Error;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Remembers why something that is tried again and again fails, so that a log
/// names each cause once.
#[derive(Debug, Default)]
pub struct CauseLog(Mutex<Option<String>>);

impl CauseLog {
	/// The [`safe_cause()`] of a failure, unless the previous try failed the same way.
	pub fn failed(&self, error: &Error) -> Option<String> {
		let cause = safe_cause(error);
		let mut last = self.last();
		if last.as_ref() == Some(&cause) {
			return None;
		}
		*last = Some(cause.clone());
		Some(cause)
	}

	/// Whether this success ends a failure. The next failure is new again.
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
