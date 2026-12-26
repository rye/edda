//! What one worker step did.
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkOutcome {
	/// No job was ready.
	Idle,
	/// Measured resources refuse new leases, for this reason code.
	ResourcePaused(&'static str),
	/// Holds the receipt from [`finish`](crate::finish).
	Complete(Value),
	/// The job failed, or waits for a retry or its source. Holds the receipt from
	/// [`retry`](crate::retry).
	NotComplete(Value),
}
impl WorkOutcome {
	/// The progress line that the worker prints.
	#[must_use]
	pub fn into_report(self) -> Value {
		match self {
			Self::Idle => json!({"state":"idle"}),
			Self::ResourcePaused(reason) => {
				json!({"state":"idle","reason":reason,"resource_paused":true,"lease_acquired":false})
			}
			Self::Complete(receipt) | Self::NotComplete(receipt) => receipt,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_pause_is_reported_as_idle_with_its_reason() {
		assert_eq!(
			WorkOutcome::Idle.into_report().to_string(),
			r#"{"state":"idle"}"#
		);
		assert_eq!(
			WorkOutcome::ResourcePaused("resource_source_cap")
				.into_report()
				.to_string(),
			r#"{"lease_acquired":false,"reason":"resource_source_cap","resource_paused":true,"state":"idle"}"#
		);
	}
}
