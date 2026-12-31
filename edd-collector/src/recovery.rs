//! Explicit rejected-record recovery.
use super::{Context, HashSet, MAX_BATCH_RECORDS, Result, Store, Uuid, ensure};

/// The error of a store that somebody has paused. It names the command that ends the
/// pause.
#[derive(Debug)]
pub(crate) struct Paused(String);
impl std::fmt::Display for Paused {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"the state directory is paused. To end the pause, stop the collector, and start it again after this command: {}",
			self.0
		)
	}
}
impl std::error::Error for Paused {}

impl Store {
	/// Whether somebody paused this store with [`set_paused`](Self::set_paused).
	#[must_use]
	pub fn is_paused(&self) -> bool {
		self.state.paused
	}

	/// Stops this store from capturing and sending, or lets it go on.
	///
	/// This is remembered in the state directory, so it also holds after a restart.
	/// Nothing in the spool is lost. A store that is blocked because the server refused a
	/// record stays blocked when it is resumed.
	///
	/// The result is a JSON report. For example, `changed` is false if the store was
	/// already paused or running as asked, and `pending_records` is the number of records
	/// in the spool.
	///
	/// # Errors
	///
	/// Returns an error if the state cannot be written.
	pub fn set_paused(&mut self, paused: bool) -> Result<serde_json::Value> {
		let changed = self.state.paused != paused;
		if changed {
			let before = self.state.paused;
			self.state.paused = paused;
			if let Err(error) = self.persist() {
				self.state.paused = before;
				return Err(error);
			}
		}
		Ok(
			serde_json::json!({"status":if paused {"paused"} else {"resumed"},
            "paused":paused,"changed":changed,"pending_records":self.state.pending.len(),
            "records_removed":0,"sequences_changed":false,"uploaded":false,
            "rejection_block_retained":self.state.rejection.is_some()}),
		)
	}
	pub(super) fn validate_rejection(&self) -> Result<()> {
		if let Some(report) = &self.state.rejection {
			ensure!(
				!report.records.is_empty() && report.records.len() <= MAX_BATCH_RECORDS,
				"invalid bounded rejection report"
			);
			let pending: HashSet<_> = self
				.state
				.pending
				.iter()
				.map(|r| (r.sequence, r.event_id.as_str()))
				.collect();
			let mut seen = HashSet::new();
			ensure!(
				report.records.iter().all(|r| r.event_id.len() == 64
					&& r.event_id.bytes().all(|c| c.is_ascii_hexdigit())
					&& pending.contains(&(r.sequence, r.event_id.as_str()))
					&& seen.insert(r.event_id.as_str())),
				"rejection report does not match retained spool"
			);
		}
		Ok(())
	}

	/// Describes the store as JSON, for a person who looks for a problem.
	///
	/// For example, it has the number of unsent records, whether the store is paused or
	/// blocked, and which records the server refused and why. It has no journal lines and
	/// no paths. `source_health` counts journal files that were read before and then went
	/// missing or were replaced.
	#[must_use]
	pub fn status(&self) -> serde_json::Value {
		serde_json::json!({
			"collector_id":self.state.collector_id,"stream_id":self.state.stream_id,
			"commander":self.state.commander,
			"pending_records":self.state.pending.len(),"checkpoint_files":self.state.files.len(),
			"pending_companion_files":self.state.companion_pending.len(),
			"next_sequence":self.state.next_sequence,"blocked":self.state.rejection.is_some(),
			"paused":self.state.paused,
			"rejection":self.state.rejection,
			"source_health": {
				"unavailable_checkpoint_files": self.state.files.values().filter(|cp| cp.source_unavailable).count(),
				"checkpoint_files_with_unavailability_observed": self.state.files.values().filter(|cp| cp.source_unavailability_observed).count(),
				"replacement_pending_checkpoint_files": self.state.files.values().filter(|cp| cp.replacement_pending).count(),
				"checkpoint_files_with_replacement_observed": self.state.files.values().filter(|cp| cp.replacement_observed).count(),
				"scope": "Last successful directory scan only; reappearance does not verify uncaptured history. Reconcile source retention separately; zero counts do not certify complete history."
			},
			"retry_action":"resolve server enrollment/conflict first, then explicitly retry the matching report; never reset state or skip records"
		})
	}

	/// Lets the store send records again that the server refused.
	///
	/// `expected` is the `id` of the `rejection` in [`status`](Self::status), so that
	/// only a refusal that somebody has looked at is cleared. Solve its cause first,
	/// otherwise the server refuses the records again. They stay in the spool, unchanged.
	///
	/// A record cannot be skipped. Of the
	/// [reasons](edd_journal_protocol::RecordRejection::reason), only
	/// `sequence_gap_too_large` can go away by itself.
	///
	/// The result is a JSON report.
	///
	/// # Errors
	///
	/// Returns an error if the store is not blocked, if `expected` is another ID, or if
	/// the state cannot be written.
	pub fn retry_rejections(&mut self, expected: Uuid) -> Result<serde_json::Value> {
		let report = self.state.rejection.as_ref().context(
			"the server has not refused anything here, so there is nothing to send again",
		)?;
		ensure!(
			report.id == expected,
			"this is not the ID of the current refusal. Look it up again with \"status\""
		);
		let before = self.state.rejection.take();
		if let Err(error) = self.persist() {
			self.state.rejection = before;
			return Err(error);
		}
		Ok(
			serde_json::json!({"status":"retry_authorized","report_id":expected,"pending_records":self.state.pending.len(),"records_removed":0,"sequences_changed":false,"uploaded":false}),
		)
	}

	pub(super) fn ensure_unblocked(&self) -> Result<()> {
		if self.state.paused {
			return Err(Paused(self.admin_command("resume")).into());
		}
		ensure!(
			self.state.rejection.is_none(),
			"nothing more is sent, because the server refused journal lines earlier. To see why, stop the collector and run: {}",
			self.admin_command("status")
		);
		Ok(())
	}

	/// What to type to use `collector-admin` on this store.
	pub(crate) fn admin_command(&self, command: &str) -> String {
		format!(
			"eddington collector-admin --state-dir \"{}\" {command}",
			self.directory.display()
		)
	}
}
