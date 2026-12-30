//! How far background work on the public catalog is.
use serde::{Deserialize, Serialize};

/// The state of a job that brings public data into the material catalog.
///
/// Jobs wait in a queue in the database until a worker takes one. Somebody who asked for
/// data sees how many of their jobs are in each state. The variants are in alphabetical
/// order, so comparing two of them says nothing about progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
	/// The job is done. The catalog can still lack data that the source did not have.
	///
	/// A new source for the same systems can bring the job back into the queue.
	Complete,
	/// The job ended without success, and is not tried again by itself.
	///
	/// For example, it used up its attempts or its time, or nobody wanted the result any
	/// more.
	Failed,
	/// A worker has the job. If the worker does not report in time, the job is taken
	/// back.
	Leased,
	/// The job waits for a free worker.
	Queued,
	/// An attempt failed, and the job waits before the next one.
	RetryWait,
	/// No source that the workers can read has the data.
	///
	/// The job goes on when somebody adds such a source, and fails if its time ends first.
	WaitingForSource,
}

impl WorkState {
	/// Whether the job is with a worker or on its way to one.
	///
	/// It is false for a job that waits for a source, because that may never come.
	#[must_use]
	pub const fn is_under_way(self) -> bool {
		matches!(self, Self::Queued | Self::Leased | Self::RetryWait)
	}
}
