//! The progress of one demand, as the controller reports it to the caller that made it.
use crate::{Availability, DemandPhase, DemandState};
use anyhow::{Result, ensure};
use edd_domain::WorkState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The progress of one demand, returned by [`DemandClient::status`](crate::DemandClient::status).
///
/// If [`status`](Self::status) is not [`Availability::Available`], the optional fields are
/// `None`, the number of systems is 0 and there are no counts. The times come from the clock of
/// the controller's database, as RFC 3339 text in UTC.
///
/// The status describes work, not the result: details can be missing even if all work is done.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemandStatus {
	/// Whether the other fields say something.
	pub status: Availability,
	/// The demand that was asked for.
	pub demand_id: Option<String>,
	/// Whether the demand still asks for work.
	pub state: Option<DemandState>,
	/// How far the work was at [`checked_at`](Self::checked_at).
	pub phase: Option<DemandPhase>,
	/// When the demand ends, or when it ended.
	pub expires_at: Option<String>,
	/// When the controller last checked the demand and set its [`phase`](Self::phase).
	pub checked_at: Option<String>,
	/// When the controller read this status.
	pub snapshot_at: Option<String>,
	/// The number of systems that the demand covers, or for which it reserves room while none is
	/// known in the area.
	pub admitted_systems: u32,
	/// The number of jobs of this demand in each state. A state without jobs is left out.
	pub work_counts: BTreeMap<WorkState, u32>,
	/// A short code for programs: `receipt_snapshot` with progress, and otherwise for example
	/// `demand_not_found` or `demand_store_unavailable`.
	pub reason: String,
}
impl DemandStatus {
	/// Checks that the fields fit the availability, and that the counts are within their
	/// bounds.
	///
	/// # Errors
	/// Returns an error if a field does not fit the availability, or a count or text is out
	/// of bounds.
	pub fn validate(&self) -> Result<()> {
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
			self.admitted_systems <= 64,
			"demand status exceeds bounded scope"
		);
		let mut jobs = 0u32;
		for count in self.work_counts.values() {
			ensure!(*count <= 64, "invalid bounded work state");
			jobs = jobs
				.checked_add(*count)
				.ok_or_else(|| anyhow::anyhow!("work count overflow"))?;
		}
		ensure!(
			jobs <= self.admitted_systems && jobs <= 64,
			"work count exceeds scope"
		);
		if self.status == Availability::Available {
			uuid::Uuid::parse_str(
				self.demand_id
					.as_deref()
					.ok_or_else(|| anyhow::anyhow!("missing demand ID"))?,
			)?;
			ensure!(self.state.is_some(), "missing demand state");
			ensure!(self.phase.is_some(), "missing demand phase");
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
	/// A status without progress, for a controller that could not be asked. `reason` is a short code.
	#[must_use]
	pub fn unavailable(reason: &str) -> Self {
		Self::absent(Availability::Unavailable, reason)
	}
	/// A status for a demand that does not exist for this caller.
	#[must_use]
	pub fn not_found() -> Self {
		Self::absent(Availability::NotFound, "demand_not_found")
	}
	fn absent(status: Availability, reason: &str) -> Self {
		Self {
			status,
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
