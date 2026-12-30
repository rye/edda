//! The private read of which bodies the commander scanned.
use crate::read_models::Position;
pub(crate) use edd_commander_state::body_scans::BodyKey;
use edd_commander_state::body_scans::BodyScans;
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_QUERY_BODIES: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScanQuery {
	bodies: String,
}

pub(crate) fn decimal(text: &str) -> Option<u64> {
	if text.is_empty() || text.len() > 20 || !text.bytes().all(|b| b.is_ascii_digit()) {
		return None;
	}
	text.parse().ok()
}

impl ScanQuery {
	pub(crate) fn keys(&self) -> Option<Vec<BodyKey>> {
		if self.bodies.len() > MAX_QUERY_BODIES * 42 {
			return None;
		}
		self.bodies
			.split(',')
			.enumerate()
			.map(|(index, key)| {
				if index >= MAX_QUERY_BODIES {
					return None;
				}
				let (address, body_id) = key.split_once(':')?;
				Some((decimal(address)?, decimal(body_id)?))
			})
			.collect()
	}
}

pub(crate) fn view(data: &BodyScans, keys: &[BodyKey], position: Position) -> Value {
	let bodies: Vec<_> = keys
		.iter()
		.map(|&(address, body)| {
			let status = if data.scanned((address, body)) {
				"scanned"
			} else if position.transport_gap || data.scans_truncated() {
				"unknown"
			} else {
				"not_observed_in_imported_journals"
			};
			json!({"system_address": address.to_string(), "body_id": body.to_string(), "status": status})
		})
		.collect();
	json!({
		"bodies": bodies,
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"index_truncated": data.scans_truncated(),
			"indexed_body_keys": data.scanned_keys().to_string(),
			"unscoped_scan_events": data.unscoped_scan_events().to_string(),
		},
		"limits": {
			"query_bodies": MAX_QUERY_BODIES,
			"indexed_body_keys": data.limits().body_keys,
		},
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_commander_state::body_scans::{LIMITS, Limits};

	/// The evidence for these bodies, with at most `cap` bodies kept.
	fn read(events: &[Value], cap: usize, keys: &[BodyKey], transport_gap: bool) -> Value {
		let mut scans = BodyScans::with_limits(Limits {
			body_keys: cap,
			..LIMITS
		});
		for (event, sequence) in events.iter().zip(1..) {
			scans.apply(event, sequence);
		}
		let through = events.len() as u64;
		view(&scans, keys, Position::at(through, through, transport_gap))
	}

	#[test]
	fn scan_index_matches_both_unsigned_ids_and_ignores_unscoped_scans() {
		let evidence = read(
			&[
				json!({"event":"Scan","SystemAddress":u64::MAX,"BodyID":1}),
				json!({"event":"Scan","BodyID":1}),
				json!({"event":"Scan","SystemAddress":2}),
				json!({"event":"ApproachBody","SystemAddress":2,"BodyID":1}),
			],
			8,
			&[(u64::MAX, 1), (2, 1)],
			false,
		);
		assert_eq!(
			evidence["bodies"][0],
			json!({
				"system_address": u64::MAX.to_string(), "body_id": "1", "status": "scanned"
			})
		);
		assert_eq!(
			evidence["bodies"][1]["status"],
			"not_observed_in_imported_journals"
		);
		assert_eq!(evidence["coverage"]["processed_through"], "4");
		assert_eq!(evidence["coverage"]["unscoped_scan_events"], "2");
		assert_eq!(evidence["coverage"]["indexed_body_keys"], "1");
	}

	#[test]
	fn gaps_and_truncation_make_only_missing_keys_unknown() {
		let first = json!({"event":"Scan","SystemAddress":2,"BodyID":1});
		let mut events = vec![first.clone(), first];
		let keys = [(2, 1), (3, 1)];
		let gap = read(&events, 1, &keys, true);
		assert_eq!(gap["coverage"]["index_truncated"], false);
		assert_eq!(gap["coverage"]["transport_gap"], true);
		assert_eq!(gap["bodies"][0]["status"], "scanned");
		assert_eq!(gap["bodies"][1]["status"], "unknown");
		events.push(json!({"event":"Scan","SystemAddress":3,"BodyID":1}));
		let truncated = read(&events, 1, &keys, false);
		assert_eq!(truncated["coverage"]["index_truncated"], true);
		assert_eq!(truncated["bodies"][0]["status"], "scanned");
		assert_eq!(truncated["bodies"][1]["status"], "unknown");
	}

	#[test]
	fn query_requires_bounded_decimal_pairs() {
		let parse = |bodies: &str| {
			ScanQuery {
				bodies: bodies.into(),
			}
			.keys()
		};
		let max = format!("{}:{}", u64::MAX, u64::MAX);
		assert_eq!(parse(&max), Some(vec![(u64::MAX, u64::MAX)]));
		for invalid in [
			"",
			"2:+1",
			" 2:1",
			"2:1,",
			"2:1:0",
			"2:18446744073709551616",
		] {
			assert!(parse(invalid).is_none(), "{invalid}");
		}
		assert_eq!(
			parse(&vec![max.as_str(); MAX_QUERY_BODIES].join(","))
				.unwrap()
				.len(),
			MAX_QUERY_BODIES
		);
		assert!(parse(&["2:1"; MAX_QUERY_BODIES + 1].join(",")).is_none());
	}
}
