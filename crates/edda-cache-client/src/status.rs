//! Bounded principal-scoped progress; completion is distinct from retained coverage.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemandStatus {
    pub status: String,
    pub demand_id: Option<String>,
    pub state: Option<String>,
    /// Last controller-computed phase, as of checked_at; not a coverage claim.
    pub phase: Option<String>,
    pub expires_at: Option<String>,
    pub checked_at: Option<String>,
    pub snapshot_at: Option<String>,
    pub admitted_systems: u32,
    /// Distinct linked jobs, with no paths, payloads or identifiers.
    pub work_counts: BTreeMap<String, u32>,
    pub reason: String,
}
impl DemandStatus {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            ["available", "not_found", "unavailable"].contains(&self.status.as_str()),
            "invalid demand status"
        );
        ensure!(
            !self.reason.is_empty()
                && self.reason.len() <= 128
                && self
                    .reason
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            "invalid demand status reason"
        );
        ensure!(
            self.admitted_systems <= 64 && self.work_counts.len() <= 6,
            "demand status exceeds bounded scope"
        );
        let mut jobs = 0u32;
        for (state, count) in &self.work_counts {
            ensure!(
                [
                    "queued",
                    "waiting_for_source",
                    "leased",
                    "retry_wait",
                    "complete",
                    "failed"
                ]
                .contains(&state.as_str())
                    && *count <= 64,
                "invalid bounded work state"
            );
            jobs = jobs
                .checked_add(*count)
                .ok_or_else(|| anyhow::anyhow!("work count overflow"))?;
        }
        ensure!(
            jobs <= self.admitted_systems && jobs <= 64,
            "work count exceeds scope"
        );
        if self.status == "available" {
            uuid::Uuid::parse_str(
                self.demand_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing demand ID"))?,
            )?;
            ensure!(
                self.state
                    .as_deref()
                    .is_some_and(|s| ["active", "expired"].contains(&s)),
                "invalid demand state"
            );
            ensure!(
                self.phase.as_deref().is_some_and(|s| [
                    "queued",
                    "waiting_for_source",
                    "processed",
                    "retained",
                    "budget_deferred"
                ]
                .contains(&s)),
                "invalid demand phase"
            );
            for time in [&self.expires_at, &self.checked_at, &self.snapshot_at] {
                ensure!(
                    time.as_deref().is_some_and(|t| !t.is_empty()
                        && t.len() <= 64
                        && chrono::DateTime::parse_from_rfc3339(t).is_ok()),
                    "invalid demand status time"
                );
            }
        } else {
            ensure!(
                self.demand_id.is_none()
                    && self.state.is_none()
                    && self.phase.is_none()
                    && self.expires_at.is_none()
                    && self.checked_at.is_none()
                    && self.snapshot_at.is_none()
                    && self.admitted_systems == 0
                    && self.work_counts.is_empty(),
                "absent demand status contains private metadata"
            );
        }
        Ok(())
    }
    pub fn unavailable(reason: &str) -> Self {
        Self::absent("unavailable", reason)
    }
    pub fn not_found() -> Self {
        Self::absent("not_found", "demand_not_found")
    }
    fn absent(status: &str, reason: &str) -> Self {
        Self {
            status: status.into(),
            demand_id: None,
            state: None,
            phase: None,
            expires_at: None,
            checked_at: None,
            snapshot_at: None,
            admitted_systems: 0,
            work_counts: BTreeMap::new(),
            reason: reason.into(),
        }
    }
}
