//! The private read of the commander's ranks, rank progress and reputation.
use crate::read_models::Position;
use edd_commander_state::ranks::Ranks;
use serde_json::{Value, json};

pub(crate) fn view(data: &Ranks, position: Position) -> Value {
	// Records after a gap wait, and any of them can be a statement.
	let pending = position.is_behind();
	let ranks = pending || data.ranks_may_be_outdated();
	let progress = pending || data.progress_may_be_outdated();
	let reputation = pending || data.reputation_may_be_outdated();
	json!({
		"schema_version": 1,
		"ranks": data.ranks().collect::<Vec<_>>(),
		"reputation": data.reputation(),
		"statements": {
			"rank": data.rank_statement(),
			"progress": data.progress_statement(),
			"reputation": data.reputation_statement(),
		},
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"may_be_outdated": ranks || progress || reputation,
			"ranks_may_be_outdated": ranks,
			"progress_may_be_outdated": progress,
			"reputation_may_be_outdated": reputation,
			"omitted": data.omissions(),
		},
		"limits": {
			"fields": data.limits().fields,
		},
		"caveat": "rank is the game's number. name is the journal appendix label or null for an unlisted kind or number. kind and superpower are the game's own field names. progress_percent is the way to the next rank; null is unknown, not zero, as after a promotion until the next Progress. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. Each fact has the event, sequence and game time that stated it. Rank, Progress and Reputation are written at game start, so a value can be from an earlier session. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next statement of that kind.",
	})
}
