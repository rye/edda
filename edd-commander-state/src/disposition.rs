use serde::Serialize;

/// How one journal record was handled. It is for logs and counts, and is not
/// part of any state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
	/// The record is not JSON.
	MalformedJson,
	/// The record is JSON without an `event` name.
	MissingEventKind,
	/// No rule covers this kind, so the material counts may be wrong now.
	UnsupportedEvent,
	/// The kind is known to change nothing here.
	IgnoredKnownEvent,
	ConfirmedLocation,
	InvalidLocation,
	ExplorationObservation,
	BodyContextObservation,
	InventorySnapshot,
	InventoryDelta,
	InvalidInventoryDelta,
	InventoryTrade,
	InvalidInventoryTrade,
	InventoryConsumption,
	InventoryReward,
	InvalidInventoryTransaction,
	/// A mission that paid no materials.
	MissionCompleted,
}
