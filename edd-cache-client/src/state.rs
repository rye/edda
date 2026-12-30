//! The states that receipts and their progress name.
use serde::{Deserialize, Serialize};

/// What the controller did with a demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
	/// The controller took the demand on.
	Accepted,
	/// An earlier demand covers it: the same request was sent before, or the area lies inside an
	/// area that the caller has already asked for.
	///
	/// The receipt names that earlier demand, whose end does not move. The earlier demand can have
	/// ended already. The reason is then `intent_expired`.
	Coalesced,
	/// The caller asked too often, or repeated a request too soon after its demand ended.
	RateLimited,
	/// The policy has no room for it, or the idempotency key belongs to a different request.
	RejectedBudget,
	/// There is no decision: the controller did not answer or could not decide, or was not asked.
	Unavailable,
}

/// How far the work for a demand was when the controller last checked it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DemandPhase {
	/// At least one job for the demand waits in the queue or is being worked on.
	Queued,
	/// No work is under way, and not everything is done.
	///
	/// A job may lack the data it reads from, which somebody has to provide, so it may wait until the
	/// demand ends. It may also have failed, which
	/// [`work_counts`](crate::DemandStatus::work_counts) shows. Or the controller knows no system in
	/// the area yet.
	WaitingForSource,
	/// All jobs of the demand are done.
	Processed,
	/// Reserved for details that are kept. The controller does not report it at present.
	Retained,
	/// Resources or limits do not allow the work now. The controller checks the demand again later.
	BudgetDeferred,
}
impl DemandPhase {
	/// The name in the database and in JSON.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Queued => "queued",
			Self::WaitingForSource => "waiting_for_source",
			Self::Processed => "processed",
			Self::Retained => "retained",
			Self::BudgetDeferred => "budget_deferred",
		}
	}
}

/// Whether a demand still asks for work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DemandState {
	/// The demand still counts, and the controller works on it when it can.
	Active,
	/// The demand has reached its end. Details that were already loaded are not removed by this.
	Expired,
}

/// Whether the progress of a demand could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
	/// The progress is in the other fields.
	Available,
	/// The controller has no such demand for this caller.
	///
	/// It gives the same answer for a demand that belongs to someone else.
	NotFound,
	/// The controller did not answer or could not read the progress.
	Unavailable,
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_phase_has_one_name() -> anyhow::Result<()> {
		for phase in [
			DemandPhase::Queued,
			DemandPhase::WaitingForSource,
			DemandPhase::Processed,
			DemandPhase::Retained,
			DemandPhase::BudgetDeferred,
		] {
			assert_eq!(serde_json::to_value(phase)?, phase.as_str());
		}
		Ok(())
	}
}
