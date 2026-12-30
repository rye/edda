//! The private read of the commander's progress with engineers.
use crate::read_models::Position;
use edd_commander_state::engineers::{Engineers, MAX_ENGINEERS};
use serde_json::{Value, json};

pub(crate) fn view(data: &Engineers, position: Position) -> Value {
	json!({
		"schema_version": 1,
		"engineers": data.engineers().collect::<Vec<_>>(),
		"last_listed": data.listed(),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			// Records after a gap wait, and any of them can be an update.
			"may_be_outdated": position.is_behind() || data.may_be_outdated(),
			"omitted": data.omissions(),
		},
		"limits": {
			"engineers": MAX_ENGINEERS,
		},
		"caveat": "progress is the game's word: Known, Invited, Acquainted, Unlocked or Barred. null is unknown, not a refusal. grade is the grade this engineer gives access to, and next_grade_percent the way to the next one; null is unknown or not stated, not zero. The game lists engineers at game start and one engineer after a change. An engineer that is missing here was not named by the game: that is no stated progress, not a statement that the engineer is undiscovered. last_listed null means that no full list was captured.",
	})
}
