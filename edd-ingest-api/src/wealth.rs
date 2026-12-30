//! The private read of the commander's credits and wealth at each game start.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use edd_commander_state::commander_profile::{MAX_STARTS, Profile};
use edd_domain::query::WealthQuery as Query;
use serde_json::{Value, json};

/// `None` when the page size is not usable.
pub(crate) fn view(data: &Profile, query: &Query, position: Position) -> Option<Value> {
	let limit = query.rows()?;
	let page = rows(data.starts(), query.offset, limit);
	Some(json!({
		"schema_version": 1,
		"page": page_json("game_starts", query.offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			// Records after a gap wait, and any of them can be a game start.
			"starts_may_be_missing": position.is_behind() || data.may_miss_starts(),
			"omitted": data.omissions(),
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"game_starts": MAX_STARTS,
		},
		"caveat": "One row for each captured LoadGame, the latest first. A Statistics that has no LoadGame of its own, because a record was lost or a second one followed the same LoadGame, has a row with null credits. credits and loan are what LoadGame stated, and current_wealth is what the following Statistics counts as everything the commander owns. null is unknown, not zero. No event states either between game starts, so nothing here is calculated from income or spending.",
	}))
}
