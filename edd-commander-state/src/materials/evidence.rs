use serde::{Deserialize, Serialize};

/// Which event was read for a category's counts last. The names are those of the journal.
///
/// Not every [parser version](crate::Progress::parser_version) reads all of them. Version
/// 3 added `EngineerCraft`, `Synthesis` and `MissionCompleted`, and version 5 added
/// `EngineerContribution`, `ScientificResearch` and `TechnologyBroker`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MaterialEventKind {
	/// The full list at a game start.
	Materials,
	/// Material was picked up.
	MaterialCollected,
	/// Material was thrown away.
	MaterialDiscarded,
	/// One material was exchanged for another.
	MaterialTrade,
	/// Material was spent on engineering a module.
	EngineerCraft,
	/// Material was spent on synthesis, for example of ammunition.
	Synthesis,
	/// A mission paid material as a reward.
	MissionCompleted,
	/// Material was given to an engineer.
	EngineerContribution,
	/// Material was given to a research goal.
	ScientificResearch,
	/// Material was spent at a technology broker, to unlock something.
	TechnologyBroker,
}

/// The journal record that was read for a category's counts last. It is saved in a
/// [`Checkpoint`](crate::Checkpoint).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialEvidence {
	/// The time of the event by the game's clock, as an RFC 3339 text. `None` if it was
	/// missing or invalid.
	pub observed_at: Option<String>,
	/// When the server received the record, in Unix seconds by the server's clock. It
	/// says nothing about when the event happened.
	pub received_at_unix: u64,
	/// The [sequence](crate#records-and-their-order) of the record.
	pub sequence: u64,
	/// Which event it was.
	pub event_kind: MaterialEventKind,
}
