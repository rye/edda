//! The private read of how much of the current system the commander has
//! surveyed.
use crate::read_models::Position;
use edd_commander_state::body_scans::BodyScans;
use serde_json::{Value, json};

pub(crate) fn view(scans: &BodyScans, position: Position) -> Value {
	let pending = position.is_behind();
	let current = scans.current().map(|mut current| {
		// Records after a gap wait, and any of them can be a scan.
		if let Some(survey) = current.survey.as_mut() {
			survey.may_be_outdated |= pending;
			survey.mapped_may_be_outdated |= pending;
		}
		current
	});
	let limits = scans.limits();
	let index_truncated = current
		.as_ref()
		.is_some_and(|current| current.survey.is_none());
	json!({
		"schema_version": 1,
		"current_system": current,
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"current_system_may_be_outdated": pending || scans.position_may_be_outdated(),
			"index_truncated": index_truncated,
			"indexed_systems": scans.systems(),
			"indexed_body_keys": scans.body_keys(),
			"omitted": scans.omissions(),
		},
		"limits": {
			"systems": limits.systems,
			"body_keys": limits.body_keys,
		},
		"caveat": "current_system is null when no arrival was captured since the last commander reset; that is unknown, not nowhere. body_count is BodyCount from FSSDiscoveryScan: stars and planets without belt clusters and rings, so bodies_found counts only stars and planets. Without a captured discovery scan, body_count, bodies_not_found and usually complete are null. found_by separates the commander's detailed scans from automatic scans and from the navigation beacon. Read may_be_outdated first: a lost record may have held a scan.",
	})
}
