//! Batch construction and receipt reconciliation.
use super::{
	BatchReceipt, Context, HashSet, JournalBatch, MAX_BATCH_BYTES, MAX_BATCH_RECORDS,
	NoProgressReceipt, RejectedRecord, RejectionReason, RejectionReport, Result, SCHEMA_VERSION,
	Store, Uuid, ensure,
};
impl Store {
	/// Puts the oldest records of the spool into a batch, or returns `None` if the spool
	/// is empty.
	///
	/// The batch has as many records as the protocol allows. The spool does not change.
	/// So a second call returns the same records again, with another
	/// [`JournalBatch::batch_id`].
	///
	/// # Errors
	///
	/// Returns an error if the store is paused or blocked, or if a single record is too
	/// large for a batch.
	pub fn next_batch(&self) -> Result<Option<JournalBatch>> {
		self.ensure_unblocked()?;
		if self.state.pending.is_empty() {
			return Ok(None);
		}
		let mut batch = JournalBatch {
			schema_version: SCHEMA_VERSION,
			collector_id: self.state.collector_id.clone(),
			stream_id: self.state.stream_id.clone(),
			batch_id: Uuid::new_v4().to_string(),
			records: Vec::new(),
		};
		for record in self.state.pending.iter().take(MAX_BATCH_RECORDS) {
			batch.records.push(record.clone());
			if serde_json::to_vec(&batch)?.len() > MAX_BATCH_BYTES {
				batch.records.pop();
				ensure!(
					!batch.records.is_empty(),
					"record exceeds encoded batch limit; pending data preserved"
				);
				break;
			}
		}
		Ok(Some(batch))
	}

	/// Drops the records that the server confirms from the spool.
	///
	/// `batch` is what was sent, and `receipt` is the answer to it. Records that the
	/// receipt does not mention stay in the spool and are part of the next batch.
	///
	/// If the server refused a record, the confirmed ones are still dropped. The refused
	/// ones stay, the store is blocked, and this returns an error. It goes on after
	/// [`retry_rejections`](Self::retry_rejections).
	///
	/// # Errors
	///
	/// Returns [`NoProgressReceipt`] if the receipt mentions no record.
	///
	/// Returns another error, for example, if the store is paused or blocked, if the
	/// server refused a record, if the receipt does not fit the batch or the batch does
	/// not fit the spool, or if the state cannot be written.
	pub fn acknowledge(&mut self, batch: &JournalBatch, receipt: &BatchReceipt) -> Result<()> {
		self.ensure_unblocked()?;
		ensure!(
			receipt.schema_version == SCHEMA_VERSION && receipt.batch_id == batch.batch_id,
			"receipt does not match the batch"
		);
		let sent: HashSet<&str> = batch.records.iter().map(|r| r.event_id.as_str()).collect();
		ensure!(
			!sent.is_empty()
				&& sent.len() == batch.records.len()
				&& sent.len() <= MAX_BATCH_RECORDS,
			"invalid sent batch for acknowledgment"
		);
		ensure!(
			batch.schema_version == SCHEMA_VERSION
				&& batch.collector_id == self.state.collector_id
				&& batch.stream_id == self.state.stream_id
				&& batch.records.iter().all(|r| self.state.pending.contains(r)),
			"sent batch does not match retained collector spool"
		);
		let acknowledged: HashSet<&str> = receipt
			.accepted
			.iter()
			.chain(&receipt.duplicates)
			.map(String::as_str)
			.collect();
		ensure!(
			acknowledged.len() == receipt.accepted.len() + receipt.duplicates.len()
				&& receipt.accepted.len() + receipt.duplicates.len() + receipt.rejected.len()
					<= sent.len()
				&& acknowledged.iter().all(|id| sent.contains(id)),
			"receipt acknowledges records not in the batch"
		);
		let mut rejected = HashSet::new();
		ensure!(
			receipt
				.rejected
				.iter()
				.all(|r| sent.contains(r.event_id.as_str())
					&& !acknowledged.contains(r.event_id.as_str())
					&& rejected.insert(r.event_id.as_str())),
			"invalid rejection receipt"
		);
		if acknowledged.is_empty() && receipt.rejected.is_empty() {
			return Err(NoProgressReceipt.into());
		}
		let old = self.state.clone();
		if !receipt.rejected.is_empty() {
			let mut records = Vec::with_capacity(receipt.rejected.len());
			for rejection in &receipt.rejected {
				let record = batch
					.records
					.iter()
					.find(|r| r.event_id == rejection.event_id)
					.context("rejected record missing from batch")?;
				ensure!(
					record.event_id.len() == 64
						&& record.event_id.bytes().all(|c| c.is_ascii_hexdigit()),
					"invalid rejected event digest"
				);
				records.push(RejectedRecord {
					sequence: record.sequence,
					event_id: record.event_id.clone(),
					reason: RejectionReason::safe(&rejection.reason),
				});
			}
			self.state.rejection = Some(RejectionReport {
				id: Uuid::new_v4(),
				received_through: receipt.received_through,
				processed_through: receipt.processed_through,
				records,
			});
		}
		self.state
			.pending
			.retain(|r| !acknowledged.contains(r.event_id.as_str()));
		if let Err(error) = self.persist() {
			self.state = old;
			return Err(error);
		}
		ensure!(
			receipt.rejected.is_empty(),
			"the server refused {}, so nothing more is sent. Nothing is lost. To see why, stop the collector and run: {}",
			crate::count(receipt.rejected.len(), "journal line"),
			self.admin_command("status")
		);
		Ok(())
	}
}
