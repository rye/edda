//! Explicit rejected-record recovery.
use super::*;
impl Store {
    pub fn is_paused(&self) -> bool {
        self.state.paused
    }

    /// Explicit offline control under the existing exclusive state lock.
    /// Retains enrollment, raw records, cursors and rejection diagnostics.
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

    /// Transport diagnostics deliberately omit raw lines, file paths and server text.
    pub fn status(&self) -> serde_json::Value {
        serde_json::json!({
            "collector_id":self.state.collector_id,"stream_id":self.state.stream_id,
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

    /// Clear only a matching diagnostic block; no raw record/cursor is removed or changed.
    pub fn retry_rejections(&mut self, expected: Uuid) -> Result<serde_json::Value> {
        let report = self
            .state
            .rejection
            .as_ref()
            .context("no blocked rejection report")?;
        ensure!(
            report.id == expected,
            "rejection report changed; inspect current status"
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
        ensure!(
            !self.state.paused,
            "collector paused; use edda-collector-admin resume before capture or delivery"
        );
        ensure!(
            self.state.rejection.is_none(),
            "collector blocked by durable server rejection; inspect with edda-collector-admin status before explicit retry"
        );
        Ok(())
    }
}
