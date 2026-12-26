use serde::{Deserialize, Serialize};

/// Which event last changed or confirmed a category's counts. Parser 3 added
/// the engineering, synthesis and mission kinds; parser 5 added the
/// contribution, research and broker kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MaterialEventKind {
	Materials,
	MaterialCollected,
	MaterialDiscarded,
	MaterialTrade,
	EngineerCraft,
	Synthesis,
	MissionCompleted,
	EngineerContribution,
	ScientificResearch,
	TechnologyBroker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialEvidence {
	pub observed_at: Option<String>,
	pub received_at_unix: u64,
	pub sequence: u64,
	pub event_kind: MaterialEventKind,
}
