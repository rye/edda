//! Synthetic journals only.
use super::*;
use serde_json::json;

fn event(kind: &str, market: u64, time: &str, items: &[&str]) -> Value {
	let items: Vec<_> = items
		.iter()
		.map(|name| json!({"Name": name, "Name_Localised": format!("{name} (localised)")}))
		.collect();
	json!({"timestamp": time, "event": "TechnologyBroker", "BrokerType": kind,
		"MarketID": market, "ItemsUnlocked": items, "Commodities": [], "Materials": []})
}

fn reduce(limits: Limits, events: &[Value]) -> TechnologyBrokers {
	let mut brokers = TechnologyBrokers::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		brokers.apply(event, sequence);
	}
	brokers
}

fn kinds(broker: &Broker) -> Vec<BrokerKind> {
	broker.reports().map(|report| report.kind).collect()
}

#[test]
fn unlocks_report_the_kind_of_broker_by_station() {
	let brokers = reduce(
		LIMITS,
		&[
			event("Guardian", 1, "2025-01-01T00:00:00Z", &["Synthetic_A"]),
			event("human", 1, "2026-05-01T00:00:00Z", &["Synthetic_B"]),
			json!({"event": "Docked", "MarketID": 9}),
		],
	);
	let [(1, broker)] = brokers.brokers().collect::<Vec<_>>()[..] else {
		panic!("one station");
	};
	assert_eq!(kinds(broker), [BrokerKind::Human, BrokerKind::Guardian]);
	let unlocks: Vec<_> = broker.unlocks().collect();
	assert_eq!(unlocks[0].item, "Synthetic_B");
	assert_eq!(unlocks[0].name.as_deref(), Some("Synthetic_B (localised)"));
	assert_eq!(unlocks[1].item, "Synthetic_A");
	assert!(!brokers.reports_may_be_missing());
}

#[test]
fn other_kinds_and_broken_events_are_not_evidence() {
	let mut no_market = event("guardian", 1, "2026-05-10T00:00:00Z", &[]);
	no_market["MarketID"] = json!(null);
	let no_time = event("guardian", 1, "yesterday", &[]);
	let other = event("thargoid", 2, "2026-05-10T00:00:00Z", &[]);
	let only_other = reduce(LIMITS, std::slice::from_ref(&other));
	assert!(!only_other.reports_may_be_missing());
	let brokers = reduce(LIMITS, &[other, no_market, no_time]);
	assert_eq!(brokers.brokers().len(), 0);
	assert_eq!(brokers.omissions().invalid_events, 2);
	assert_eq!(brokers.omissions().unrecognized_broker_types, 1);
	assert!(brokers.reports_may_be_missing());
}

#[test]
fn a_reset_forgets_everything_but_the_limits() {
	let limits = Limits {
		stations: 1,
		..LIMITS
	};
	let unlock = event("guardian", 4, "2026-05-10T00:00:00Z", &[]);
	for kind in ["ClearSavedGame", "NewCommander"] {
		let mut brokers = reduce(limits, std::slice::from_ref(&unlock));
		brokers.unreadable_line(2);
		assert!(brokers.reports_may_be_missing());
		brokers.apply(&json!({"event": kind}), 3);
		assert_eq!(brokers, TechnologyBrokers::with_limits(limits), "{kind}");
	}
}

#[test]
fn the_newest_reports_and_unlocks_are_kept_within_the_limits() {
	let time = "2026-05-10T00:00:00Z";
	let limits = Limits {
		stations: 1,
		reports: 2,
		unlocks: 3,
	};
	let brokers = reduce(
		limits,
		&[
			event("guardian", 1, time, &["A", "B"]),
			event("human", 1, time, &["C", "D"]),
			event("human", 2, time, &["E"]),
			event("human", 1, time, &[]),
		],
	);
	let [(1, broker)] = brokers.brokers().collect::<Vec<_>>()[..] else {
		panic!("one station");
	};
	assert_eq!(kinds(broker), [BrokerKind::Human, BrokerKind::Human]);
	let unlocks: Vec<_> = broker.unlocks().map(|unlock| &*unlock.item).collect();
	assert_eq!(unlocks, ["D", "C", "B"]);
	let omissions = brokers.omissions();
	assert_eq!(omissions.stations, 1);
	assert_eq!(omissions.older_reports, 1);
	assert_eq!(omissions.older_unlocks, 1);
	assert!(brokers.reports_may_be_missing());
}

#[test]
fn long_names_and_long_lists_are_cut() {
	let names: Vec<_> = (0..MAX_EVENT_ITEMS + 2)
		.map(|n| format!("Item{n}"))
		.collect();
	let mut items: Vec<_> = names.iter().map(String::as_str).collect();
	let long = "x".repeat(MAX_TEXT + 1);
	items.insert(0, &long);
	let brokers = reduce(LIMITS, &[event("human", 1, "2026-05-10T00:00:00Z", &items)]);
	let (_, broker) = brokers.brokers().next().unwrap();
	assert_eq!(broker.unlocks().count(), MAX_EVENT_ITEMS);
	assert_eq!(brokers.omissions().items, 3);
	assert!(!brokers.reports_may_be_missing(), "the kind is known");
}
