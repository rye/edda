//! The private read of the commander's name, credits, game mode and lifetime
//! totals.
use crate::read_models::Position;
use edd_commander_state::commander_profile::Profile;
use serde_json::{Value, json};

pub(crate) fn view(data: &Profile, position: Position) -> Value {
	// Records after a gap wait, and any of them can be a statement.
	let pending = position.is_behind();
	let name = pending || data.name_may_be_outdated();
	let credits = pending || data.credits_may_be_outdated();
	let totals = pending || data.statistics_may_be_outdated();
	let known = data.credits();
	let statistics = data.statistics();
	json!({
		"schema_version": 1,
		"name": data.name(),
		"name_source": data.name_source(),
		"credits": known.map(|credits| credits.balance),
		"loan": known.and_then(|credits| credits.loan),
		"credits_source": data.credits_source(),
		"game_mode": data.game_mode(),
		"game_mode_source": data.game_mode_source(),
		"unreadable_fields": data.unreadable_fields(),
		"totals": statistics.map(|statistics| &statistics.totals),
		"totals_source": data.statistics_source(),
		"unreadable_totals": statistics.map_or(&[][..], |statistics| &statistics.unreadable),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"may_be_outdated": name || credits || totals,
			"name_may_be_outdated": name,
			"credits_may_be_outdated": credits,
			"totals_may_be_outdated": totals,
			"omitted": data.omissions(),
		},
		"caveat": "credits and loan are what the last LoadGame stated when a game started, not the current balance: later income and spending are not added. game_mode is the game's word in the same event, such as Open, Solo or Group. totals are the lifetime totals that the game wrote to Statistics at a game start: credits, distances in light-years (_ly), seconds (_seconds) and counts. In credits, which can have a fraction, are current_wealth, spent_on_*, total_fines, total_bounties, highest_bounty and every name with profit, payout, reward or transaction. Every other name without _ly or _seconds is a count, also combat_bonds, on_foot_combat_bonds, bounties_received, organic_data and first_logged; notoriety is a level. combat_bonds leaves out on_foot_combat_bonds, and on-foot kills are not read. null is unknown, not zero, and totals is null when no Statistics was captured. unreadable_totals names totals, and unreadable_fields fields of that LoadGame, whose value was there but unusable. Each fact has the event, sequence and game time that stated it. credits_may_be_outdated and totals_may_be_outdated mean that a lost, unreadable or malformed record may have held a later statement; they don't say whether money moved since.",
	})
}
