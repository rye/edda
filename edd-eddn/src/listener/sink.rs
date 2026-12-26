use super::Timestamp;
use crate::spool::{Queue, Record, Usage};
use anyhow::Result;

/// A sink commits ordered, validated records on the processing thread.
pub trait Sink: Send + 'static {
	/// Commit the batch to the sink. After an error that may pass, capture
	/// hands over the same batch again; a sink must not store it twice if the
	/// failed call did commit it.
	///
	/// # Errors
	/// Returns an error if the batch cannot be committed.
	fn write_batch(&mut self, records: &[Record]) -> Result<()>;

	/// Stored bytes and their limit, as of the last write attempt.
	fn usage(&self) -> Option<Usage> {
		None
	}

	/// Return the last retained receipt before capture started, if available.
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
		Some(Queue::usage(self))
	}

	fn last_capture_before(&self, at: Timestamp) -> Result<Option<Timestamp>> {
		Queue::last_capture_before(self, at)
	}
}
