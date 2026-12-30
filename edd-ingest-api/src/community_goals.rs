//! The private read of the community goals the commander joined.
use crate::read_models::Position;
use chrono::{DateTime, SecondsFormat, Utc};
use edd_commander_state::community_goals::CommunityGoals;
use serde_json::{Value, json};

pub(crate) fn view(data: &CommunityGoals, now: DateTime<Utc>, position: Position) -> Value {
	// Records after a gap wait, and any of them can be a list.
	let pending = position.is_behind();
	let limits = data.limits();
	json!({
		"schema_version": 1,
		"as_of": now.to_rfc3339_opts(SecondsFormat::Secs, true),
		"joined": data.joined(now),
		"ended": data.ended(now),
		"last_list": data.last_list(),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"may_be_outdated": pending || data.may_be_outdated(),
			"omitted": data.omissions(),
		},
		"limits": {
			"joined_goals": limits.joined,
			"ended_goals": limits.ended,
			"text_bytes": limits.text,
		},
		"caveat": "Joined goals are ordered by deadline (expiry), soonest first. Their numbers are as old as listed.observed_at, the CommunityGoal that gave them, because other players keep contributing. null is unknown, not zero: a joined goal has null numbers until the next CommunityGoal, and tier_reached and bonus are null in a listed goal that has reached no tier. past_deadline compares expiry with as_of, the server's clock. status not_listed means that a later list left the goal out without a captured discard or reward. reward is the latest CommunityGoalReward; null means none was captured. For not_listed goals, end_may_be_missed warns of a possible lost payout or discard even after membership is current. Read coverage first: may_be_outdated means that a lost, unreadable or malformed record may have changed a goal, until the next readable CommunityGoal.",
	})
}
