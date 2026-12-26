//! In-memory read models rebuilt together from the verified processed prefix.
use edd_commander::StoredRecord;
pub(crate) use edd_commander::body_scans::BodyKey;
use edd_commander::body_scans::BodyScans;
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

#[derive(Default)]
pub(crate) struct Indexes {
	/// The last record applied.
	through: u64,
	pub construction: edd_commander::construction::Construction,
	pub routes: edd_commander::route_journal::RouteJournal,
	pub unsold: edd_commander::unsold_data::UnsoldData,
	pub ships: edd_commander::owned_ships::OwnedShips,
	pub missions: edd_commander::missions::Missions,
	pub ranks: edd_commander::ranks::Ranks,
	pub goals: edd_commander::community_goals::CommunityGoals,
	pub powerplay: edd_commander::powerplay::Powerplay,
	/// Private: never written to the public galaxy tables.
	pub brokers: edd_commander::technology_brokers::TechnologyBrokers,
	/// Private: genera analyzed on bodies, for searches that hide finished ones.
	pub organics: edd_commander::analyzed_organics::AnalyzedOrganics,
	/// Scanned bodies, and the survey of the current system.
	pub scans: BodyScans,
}

impl Indexes {
	pub(crate) fn through(&self) -> u64 {
		self.through
	}

	pub(crate) fn apply(
		&mut self,
		value: Option<&Value>,
		stored: &StoredRecord,
	) -> anyhow::Result<()> {
		anyhow::ensure!(
			self.through.checked_add(1) == Some(stored.record.sequence),
			"journal indexes require the contiguous processed prefix"
		);
		if let Some(event) = value {
			self.construction.apply(event, stored);
			self.routes.apply(event, stored.record.sequence);
			self.unsold.apply(event, stored.record.sequence);
			self.ships.apply(event, stored.record.sequence);
			self.missions.apply(event, stored.record.sequence);
			self.ranks.apply(event, stored.record.sequence);
			self.goals.apply(event, stored.record.sequence);
			self.powerplay.apply(event, stored.record.sequence);
			self.brokers.apply(event, stored.record.sequence);
			self.organics.apply(event, stored.record.sequence);
			self.scans.apply(event, stored.record.sequence);
		} else {
			self.unsold.unreadable_line();
			self.ships.unreadable_line(stored.record.sequence);
			self.missions.unreadable_line(stored.record.sequence);
			self.ranks.unreadable_line(stored.record.sequence);
			self.goals.unreadable_line(stored.record.sequence);
			self.powerplay.unreadable_line(stored.record.sequence);
			self.brokers.unreadable_line(stored.record.sequence);
			self.organics.unreadable_line(stored.record.sequence);
			self.scans.unreadable_line(stored.record.sequence);
		}
		self.through = stored.record.sequence;
		Ok(())
	}

	pub(crate) fn scan_evidence(
		&self,
		keys: &[BodyKey],
		received_through: u64,
		gap: bool,
	) -> Value {
		let bodies: Vec<_> = keys
			.iter()
			.map(|key| {
				let status = if self.scans.scanned(*key) {
					"scanned"
				} else if gap || self.scans.scans_truncated() {
					"unknown"
				} else {
					"not_observed_in_imported_journals"
				};
				json!({"system_address": key.0.to_string(), "body_id": key.1.to_string(), "status": status})
			})
			.collect();
		json!({
			"bodies": bodies,
			"coverage": {
				"processed_through": self.through().to_string(),
				"received_through": received_through.to_string(),
				"transport_gap": gap,
				"index_truncated": self.scans.scans_truncated(),
				"indexed_body_keys": self.scans.scanned_keys().to_string(),
				"unscoped_scan_events": self.scans.unscoped_scan_events().to_string(),
			},
			"limits": {
				"query_bodies": MAX_QUERY_BODIES,
				"indexed_body_keys": self.scans.limits().body_keys,
			},
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_journal_protocol::{JournalRecord, event_id};

	/// Fails to compile when an index is added. Give it a
	/// `event_support::Reader` and a check in `event_support_tests.rs`, so that
	/// the published event table names it, then list it here.
	#[test]
	fn every_index_is_a_registered_reader() {
		let Indexes {
			through: _,
			construction: _,
			routes: _,
			unsold: _,
			ships: _,
			missions: _,
			ranks: _,
			goals: _,
			powerplay: _,
			brokers: _,
			organics: _,
			scans: _,
		} = Indexes::default();
	}

	/// Keeps at most `cap` bodies.
	fn apply(indexes: &mut Indexes, value: &Value, cap: usize) {
		if indexes.through() == 0 {
			indexes.scans = BodyScans::with_limits(edd_commander::body_scans::Limits {
				body_keys: cap,
				..edd_commander::body_scans::LIMITS
			});
		}
		let sequence = indexes.through() + 1;
		let raw_line = format!("{value}\n");
		let stored = StoredRecord {
			record: JournalRecord {
				sequence,
				file_id: "fixture".into(),
				byte_offset: sequence * 100,
				event_id: event_id("fixture", sequence * 100, &raw_line),
				raw_line,
			},
			received_at_unix: 1000 + sequence,
		};
		let parsed = serde_json::from_str(&stored.record.raw_line).unwrap();
		indexes.apply(Some(&parsed), &stored).unwrap();
	}

	#[test]
	fn scan_index_matches_both_unsigned_ids_and_ignores_unscoped_scans() {
		let mut indexes = Indexes::default();
		apply(
			&mut indexes,
			&json!({"event":"Scan","SystemAddress":u64::MAX,"BodyID":1}),
			8,
		);
		apply(&mut indexes, &json!({"event":"Scan","BodyID":1}), 8);
		apply(&mut indexes, &json!({"event":"Scan","SystemAddress":2}), 8);
		apply(
			&mut indexes,
			&json!({"event":"ApproachBody","SystemAddress":2,"BodyID":1}),
			8,
		);
		let evidence = indexes.scan_evidence(&[(u64::MAX, 1), (2, 1)], 4, false);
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
		let mut indexes = Indexes::default();
		let first = json!({"event":"Scan","SystemAddress":2,"BodyID":1});
		apply(&mut indexes, &first, 1);
		apply(&mut indexes, &first, 1);
		let keys = [(2, 1), (3, 1)];
		let gap = indexes.scan_evidence(&keys, 2, true);
		assert_eq!(gap["coverage"]["index_truncated"], false);
		assert_eq!(gap["coverage"]["transport_gap"], true);
		assert_eq!(gap["bodies"][0]["status"], "scanned");
		assert_eq!(gap["bodies"][1]["status"], "unknown");
		apply(
			&mut indexes,
			&json!({"event":"Scan","SystemAddress":3,"BodyID":1}),
			1,
		);
		let truncated = indexes.scan_evidence(&keys, 3, false);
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
