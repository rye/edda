use super::Timestamp;
use crate::spool::{Queue, Record, Usage};
use anyhow::Result;

/// Where a [`Listener`](crate::Listener) puts the messages it has received, in batches.
///
/// [`Queue`] is the usual one. The methods run on the processing thread of the listener. While
/// they work, new messages wait in memory. The order of the messages is the order in which they
/// arrived.
pub trait Sink: Send + 'static {
	/// Commits the batch to the sink. When this returns, the messages must be safe.
	///
	/// After an error that may pass, capture hands over the same batch again. A sink must not store
	/// it twice if the failed call did commit it.
	///
	/// # Errors
	/// Returns an error if the batch cannot be committed.
	fn write_batch(&mut self, records: &[Record]) -> Result<()>;

	/// Stored bytes and their limit, as of the last write attempt.
	fn usage(&self) -> Option<Usage> {
		None
	}

	/// When the last message before `at` was received, if the sink still has one.
	///
	/// Capture calls it at the start, to record how long the gap before it can be.
	///
	/// # Errors
	/// Returns an error if the retained receipts cannot be read.
	fn last_capture_before(&self, _at: Timestamp) -> Result<Option<Timestamp>> {
		Ok(None)
	}
}

impl Sink for Queue {
	fn write_batch(&mut self, records: &[Record]) -> Result<()> {
		self.push_batch(records).map(|_| ())
	}

	fn usage(&self) -> Option<Usage> {
		Some(Self::usage(self))
	}

	fn last_capture_before(&self, at: Timestamp) -> Result<Option<Timestamp>> {
		Self::last_capture_before(self, at)
	}
}
