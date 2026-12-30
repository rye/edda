//! The states that receipts and their progress name.
use serde::{Deserialize, Serialize};

/// What the controller did with a demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
	Accepted,
	/// An earlier demand already covers it.
	Coalesced,
	RateLimited,
	/// The policy has no room for it, or it contradicts an earlier demand.
	RejectedBudget,
	/// Nobody could decide about it, or nobody asked.
	Unavailable,
}

/// How far the controller was with a demand when it last looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DemandPhase {
	Queued,
	WaitingForSource,
	Processed,
	Retained,
	/// Resources or limits do not allow the work now.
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
	Active,
	Expired,
}

/// Whether the progress of a demand could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
	Available,
	NotFound,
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
