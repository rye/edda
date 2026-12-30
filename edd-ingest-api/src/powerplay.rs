//! The private read of the commander's Powerplay pledge and merit gains.
use crate::read_models::Position;
use edd_commander_state::powerplay::Powerplay;
use serde_json::{Value, json};

pub(crate) fn view(data: &Powerplay, position: Position) -> Value {
	// Records after a gap wait, and any of them can change the pledge.
	let pending = position.is_behind();
	let pledge = pending || data.pledge_may_be_outdated();
	let rank = pending || data.rank_may_be_outdated();
	let merits = pending || data.merits_may_be_outdated();
	let duration = pending || data.time_pledged_may_be_outdated();
	let limits = data.limits();
	json!({
		"schema_version": 1,
		"status": data.status(),
		"pledge": data.pledge(),
		"departure": data.departure(),
		"settled_by": data.settled_by(),
		"gains": data.gains().collect::<Vec<_>>(),
		"last_check": data.last_check(),
		"discrepancies": data.discrepancies().collect::<Vec<_>>(),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"may_be_outdated": pledge || rank || merits || duration,
			"pledge_may_be_outdated": pledge,
			"rank_may_be_outdated": rank,
			"merits_may_be_outdated": merits,
			"time_pledged_may_be_outdated": duration,
			"omitted": data.omissions(),
		},
		"limits": {
			"gains": limits.gains,
			"discrepancies": limits.discrepancies,
			"text_bytes": limits.text,
		},
		"caveat": "status is unknown until a Powerplay statement, join, defection, departure or merit or rank event; the read never infers a pledge from a missing statement. Each fact has the event, sequence and game time that stated it: rank, merits and time_pledged_seconds are as old as their source, and time_pledged_seconds is only written by the Powerplay statement at game start. null is unknown, not zero: a join or defection starts a pledge whose rank, merits and time are null until stated. PowerplayMerits names no activity, so gains give merits by time and the system the commander was in when it was recorded, never the activity that earned them; system is null when unknown or when a record was missed since the commander arrived. Each stated total (Powerplay or PowerplayMerits) is checked against the previous total plus every gain since, including gains beyond the kept list: difference is stated minus expected, and null when it can't be known (no previous total, an unknown amount, a new pledge, or a record missed since). Each comparison names its power. discrepancies keeps the latest totals that disagreed. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next event that states it.",
	})
}
