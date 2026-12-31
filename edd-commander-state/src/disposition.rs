use serde::Serialize;

/// What a journal record did to the [`Situation`](crate::Situation), in one word.
///
/// It is for logs and for counting, and is not part of any state. It does not say whether
/// another part of the [`Commander`](crate::Commander) used the event: a `Docked` is an
/// [`IgnoredKnownEvent`](Self::IgnoredKnownEvent), although other parts read it. JSON has
/// the name in snake case, such as `inventory_delta`.
///
/// "Inventory" means the engineering materials, [`Materials`](crate::Materials). The
/// variants that begin with `Invalid` and name it, and those for a record that can't be
/// understood, mark all material counts as incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
	/// The record is not JSON.
	MalformedJson,
	/// The record is JSON, but has no text in its field `event`.
	MissingEventKind,
	/// The [parser version](crate#parser-versions) does not know this kind of event. It
	/// may have changed the materials, so all their counts are now marked as incomplete.
	UnsupportedEvent,
	/// The parser version knows that this event leaves the materials and the location
	/// alone.
	IgnoredKnownEvent,
	/// A `Location`, `FSDJump` or `CarrierJump` told where the commander is.
	ConfirmedLocation,
	/// The same, but without a usable position. The commander has probably moved, and
	/// [`Situation::location`](crate::Situation::location) still has the old place.
	InvalidLocation,
	/// A `Scan`, `FSSBodySignals`, `SAASignalsFound` or `SAAScanComplete`. It went to
	/// [`Situation::exploration`](crate::Situation::exploration), whether or not that
	/// could use it.
	ExplorationObservation,
	/// An `ApproachBody`, `SupercruiseExit`, `Touchdown`, `LeaveBody` or `Liftoff`. It
	/// went to [`Situation::body_context`](crate::Situation::body_context), whether or
	/// not that could use it.
	BodyContextObservation,
	/// A `Materials` event, with which the game states all counts. Even if a category in
	/// it was malformed.
	InventorySnapshot,
	/// The commander collected or discarded a material: `MaterialCollected` or
	/// `MaterialDiscarded`.
	InventoryDelta,
	/// The same, but without a usable category, name or number.
	InvalidInventoryDelta,
	/// The commander exchanged materials: `MaterialTrade`.
	InventoryTrade,
	/// The same, but what was paid or what was received is not usable. Neither was
	/// counted.
	InvalidInventoryTrade,
	/// The commander spent materials, for example with `EngineerCraft` or `Synthesis`.
	/// Since parser version 3.
	InventoryConsumption,
	/// A `MissionCompleted` with a list of materials as reward. Since parser version 3.
	InventoryReward,
	/// An event that spends or rewards materials, but it does not say clearly which or
	/// how many. Nothing of it was counted. Since parser version 3.
	InvalidInventoryTransaction,
	/// A `MissionCompleted` without materials as reward. Since parser version 3.
	MissionCompleted,
}
