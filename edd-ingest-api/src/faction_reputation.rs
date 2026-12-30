//! The private read of the commander's reputation with minor factions.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use edd_commander_state::faction_reputation::FactionReputation;
use edd_domain::query::FactionReputationQuery as Query;
use serde_json::{Value, json};

/// `None` when the page size is not usable.
pub(crate) fn view(data: &FactionReputation, query: &Query, position: Position) -> Option<Value> {
	let limit = query.rows()?;
	let page = rows(data.factions().into_iter(), query.offset, limit);
	Some(json!({
		"schema_version": 1,
		"page": page_json("factions", query.offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			// Records after a gap wait, and any of them can be an arrival.
			"reports_may_be_missing": position.is_behind() || data.may_miss_reports(),
			"omitted": data.omissions(),
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"factions": data.limit(),
		},
		"caveat": "The game reports this reputation only when the commander arrives in a system, for the factions there. Each value is as old as its reported event: it can have changed since, and no event says so. A faction that is missing has an unknown reputation, not a neutral one. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. changed is the first report with this value; a value lost from the bounded index starts again. Rows have the latest change first.",
	}))
}
