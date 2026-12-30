//! The kind of technology broker at stations where this commander unlocked
//! something, as a station search reads it.
//!
//! Nothing of it is written to the public galaxy tables, and only the station
//! IDs of verified brokers reach a galaxy query, as bound parameters.
use crate::read_models::Position;
use edd_commander_state::technology_brokers::{Broker, BrokerKind, LIMITS, TechnologyBrokers};
use edd_galaxy_search::{
	BrokerEvidence, BrokerReports, BrokerSource, BrokerType, MAX_BROKER_STATIONS, ObservedUnlock,
	StationBroker,
};
use serde_json::json;
use std::collections::BTreeMap;

// A strict station search reads every station kept by ID.
const _: () = assert!(LIMITS.stations <= MAX_BROKER_STATIONS);

fn station(broker: &Broker) -> StationBroker {
	StationBroker {
		evidence: broker
			.reports()
			.map(|report| BrokerEvidence {
				broker_type: match report.kind {
					BrokerKind::Guardian => BrokerType::Guardian,
					BrokerKind::Human => BrokerType::Human,
				},
				source: BrokerSource::JournalUnlock,
				observed_at: report.observed_at,
			})
			.collect(),
		observed_unlocks: broker
			.unlocks()
			.map(|unlock| ObservedUnlock {
				item: unlock.item.clone(),
				name: unlock.name.clone(),
				observed_at: unlock.observed_at,
			})
			.collect(),
	}
}

/// The reports, for a station search, with how far they go.
pub(crate) fn reports(data: &TechnologyBrokers, position: Position) -> BrokerReports {
	let known = data.brokers().len();
	let stations: BTreeMap<_, _> = data
		.brokers()
		.filter_map(|(market, broker)| Some((i64::try_from(market).ok()?, station(broker))))
		.collect();
	// Market IDs that do not fit a galaxy station ID.
	let out_of_range = known - stations.len();
	let mut omitted = json!(data.omissions());
	omitted["market_ids_out_of_range"] = json!(out_of_range);
	let limits = data.limits();
	BrokerReports {
		stations,
		coverage: json!({
			"source": "this commander's TechnologyBroker journal events since the last reset",
			"stations": known,
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"reports_may_be_missing": position.transport_gap || data.reports_may_be_missing() || out_of_range > 0,
			"omitted": omitted,
			"limits": {
				"stations": limits.stations,
				"reports": limits.reports,
				"unlocks": limits.unlocks,
			},
			"caveat": "The journal reports a broker's kind only where this commander unlocked something. Other brokers are unknown, not absent. observed_unlocks lists what was unlocked and when, not what the broker or Outfitting offers now.",
		}),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::Value;

	const MAX_EVENT_ITEMS: usize = 32;

	fn read(
		brokers: &TechnologyBrokers,
		processed: u64,
		received: u64,
		gap: bool,
	) -> BrokerReports {
		reports(brokers, Position::at(processed, received, gap))
	}

	fn event(kind: &str, market: u64, time: &str, items: &[&str]) -> Value {
		let items: Vec<_> = items
			.iter()
			.map(|name| json!({"Name": name, "Name_Localised": format!("{name} (localised)")}))
			.collect();
		json!({"timestamp": time, "event": "TechnologyBroker", "BrokerType": kind,
			"MarketID": market, "ItemsUnlocked": items, "Commodities": [], "Materials": []})
	}

	fn apply(brokers: &mut TechnologyBrokers, events: &[Value]) {
		for (sequence, event) in events.iter().enumerate() {
			brokers.apply(event, sequence as u64 + 1);
		}
	}

	#[test]
	fn unlocks_report_the_kind_of_broker_by_station() {
		let mut brokers = TechnologyBrokers::default();
		apply(
			&mut brokers,
			&[
				event(
					"guardian",
					4,
					"2026-05-10T00:00:00Z",
					&["Int_GuardianFSDBooster_Size1"],
				),
				event("Guardian", 1, "2025-01-01T00:00:00Z", &[]),
				event(
					"human",
					1,
					"2026-05-01T00:00:00Z",
					&["Int_Engineered_FSD_V1"],
				),
				json!({"event": "Docked", "MarketID": 9}),
			],
		);
		let reports = read(&brokers, 4, 4, false);
		let now = "2026-06-01T00:00:00Z".parse().unwrap();
		assert_eq!(reports.verified(BrokerType::Guardian, now, None), [4]);
		assert_eq!(reports.verified(BrokerType::Human, now, None), [1]);
		let first = &reports.stations[&1];
		assert_eq!(first.evidence.len(), 2);
		assert_eq!(
			first.evidence[0].broker_type,
			BrokerType::Human,
			"newest first"
		);
		assert_eq!(first.evidence[0].source, BrokerSource::JournalUnlock);
		let unlock = &reports.stations[&4].observed_unlocks[0];
		assert_eq!(unlock.item, "Int_GuardianFSDBooster_Size1");
		assert_eq!(
			unlock.name.as_deref(),
			Some("Int_GuardianFSDBooster_Size1 (localised)")
		);
		assert!(!reports.stations.contains_key(&9));
		assert_eq!(reports.coverage["reports_may_be_missing"], false);
		assert_eq!(reports.coverage["stations"], 2);
	}

	#[test]
	fn other_kinds_and_broken_events_are_not_evidence() {
		let mut brokers = TechnologyBrokers::default();
		let mut no_market = event("guardian", 1, "2026-05-10T00:00:00Z", &[]);
		no_market["MarketID"] = json!(null);
		let mut no_time = event("guardian", 1, "2026-05-10T00:00:00Z", &[]);
		no_time["timestamp"] = json!("yesterday");
		apply(
			&mut brokers,
			&[
				event("thargoid", 2, "2026-05-10T00:00:00Z", &[]),
				no_market,
				no_time,
			],
		);
		let reports = read(&brokers, 3, 3, false);
		assert!(reports.stations.is_empty());
		assert_eq!(reports.coverage["omitted"]["invalid_events"], 2);
		assert_eq!(reports.coverage["omitted"]["unrecognized_broker_types"], 1);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
	}

	#[test]
	fn a_reset_forgets_and_gaps_are_reported() {
		let mut brokers = TechnologyBrokers::default();
		apply(
			&mut brokers,
			&[
				event("guardian", 4, "2026-05-10T00:00:00Z", &[]),
				json!({"event": "NewCommander", "Name": "Synthetic"}),
			],
		);
		assert!(read(&brokers, 2, 2, false).stations.is_empty());
		assert_eq!(
			brokers,
			TechnologyBrokers::default(),
			"nothing of the old commander"
		);
		brokers.apply(&event("guardian", 4, "2026-05-10T00:00:00Z", &[]), 3);
		let gap = read(&brokers, 3, 5, true);
		assert_eq!(gap.coverage["transport_gap"], true);
		assert_eq!(gap.coverage["reports_may_be_missing"], true);
		brokers.unreadable_line(6);
		let unreadable = read(&brokers, 6, 6, false);
		assert_eq!(unreadable.coverage["reports_may_be_missing"], true);
		assert_eq!(unreadable.coverage["omitted"]["unreadable_lines"], 1);
	}

	#[test]
	fn the_index_is_bounded() {
		let mut brokers = TechnologyBrokers::default();
		let time = "2026-05-10T00:00:00Z";
		let many: Vec<String> = (0..MAX_EVENT_ITEMS + 2)
			.map(|n| format!("Item{n}"))
			.collect();
		let many: Vec<&str> = many.iter().map(String::as_str).collect();
		let mut events: Vec<_> = (0..=LIMITS.reports)
			.map(|_| event("human", 1, time, &many))
			.collect();
		events.extend(
			(0..LIMITS.stations).map(|market| event("human", market as u64 + 2, time, &[])),
		);
		events.push(event("human", u64::MAX, time, &[]));
		apply(&mut brokers, &events);
		let reports = read(&brokers, 1, 1, false);
		assert_eq!(reports.stations.len(), LIMITS.stations);
		assert_eq!(reports.stations[&1].evidence.len(), LIMITS.reports);
		assert_eq!(reports.stations[&1].observed_unlocks.len(), LIMITS.unlocks);
		let omitted = &reports.coverage["omitted"];
		let events = LIMITS.reports + 1;
		assert_eq!(omitted["items"], 2 * events);
		assert_eq!(omitted["older_reports"], 1);
		assert_eq!(
			omitted["older_unlocks"],
			MAX_EVENT_ITEMS * events - LIMITS.unlocks
		);
		assert_eq!(omitted["stations"], 2);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
		assert_eq!(reports.coverage["limits"]["stations"], LIMITS.stations);
	}

	#[test]
	fn a_dropped_older_report_may_have_contradicted() {
		let mut brokers = TechnologyBrokers::default();
		let mut events = vec![event("guardian", 1, "2025-01-01T00:00:00Z", &[])];
		events.extend((0..LIMITS.reports).map(|_| event("human", 1, "2026-05-01T00:00:00Z", &[])));
		apply(&mut brokers, &events);
		let reports = read(&brokers, 17, 17, false);
		let station = &reports.stations[&1];
		assert!(
			station
				.evidence
				.iter()
				.all(|report| report.broker_type == BrokerType::Human),
			"the guardian report is gone"
		);
		assert_eq!(reports.coverage["omitted"]["older_reports"], 1);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
	}

	#[test]
	fn market_ids_beyond_station_ids_are_counted() {
		let mut brokers = TechnologyBrokers::default();
		brokers.apply(&event("guardian", u64::MAX, "2026-05-10T00:00:00Z", &[]), 1);
		let reports = read(&brokers, 1, 1, false);
		assert!(reports.stations.is_empty());
		assert_eq!(reports.coverage["omitted"]["market_ids_out_of_range"], 1);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
	}
}
