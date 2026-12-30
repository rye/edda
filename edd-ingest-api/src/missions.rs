//! The private read of the commander's open and recently ended missions.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use chrono::{DateTime, SecondsFormat, Utc};
use edd_commander_state::missions::{LIMITS, Missions, OpenMission};
use edd_domain::query::{MissionsQuery as Query, MissionsView as View};
use serde_json::{Value, json};

/// `None` when the requested page size is out of range.
pub(crate) fn view(
	data: &Missions,
	query: &Query,
	now: DateTime<Utc>,
	position: Position,
) -> Option<Value> {
	let limit = query.rows()?;
	let offset = query.offset;
	let open = data.open(now);
	let total = open.len();
	let expired = open.iter().filter(|row| row.expired == Some(true)).count();
	let page = match query.view {
		View::Open => rows(
			open.into_iter().map(|row| OpenMission {
				// Records after a gap wait, and any of them can change a mission.
				may_be_outdated: row.may_be_outdated || position.transport_gap,
				..row
			}),
			offset,
			limit,
		),
		View::Ended => rows(data.ended(), offset, limit),
	};
	Some(json!({
		"schema_version": 1,
		"missions": {
			"as_of": now.to_rfc3339_opts(SecondsFormat::Secs, true),
			"open": total,
			"expired": expired,
			"offered_reward": data.offered(now),
			"ended": data.ended().len(),
			"last_listed": data.listed(),
		},
		"page": page_json(query.view, offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"truncated": data.truncated(),
			"missions_may_be_outdated": position.transport_gap || data.may_be_outdated(),
			"omitted": data.omissions(),
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"open_missions": LIMITS.open,
			"ended_missions": LIMITS.ended,
		},
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
	}))
}
