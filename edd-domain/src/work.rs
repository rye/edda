//! How far background work on the public catalog is.
use serde::{Deserialize, Serialize};

/// The state of an ingestion job, as its queue and the demands for it name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
	Complete,
	/// No more attempts.
	Failed,
	/// A worker has it.
	Leased,
	Queued,
	/// It waits before the next attempt.
	RetryWait,
	WaitingForSource,
}

impl WorkState {
	/// Whether a worker has the job or will take it without anything else happening.
	#[must_use]
	pub const fn is_under_way(self) -> bool {
		matches!(self, Self::Queued | Self::Leased | Self::RetryWait)
	}
}
