//! Synthetic journals only.
use super::*;
use serde_json::json;

const DEPOT: u64 = 77;

fn reduce(limits: Limits, events: &[Value]) -> Construction {
	let mut construction = Construction::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		let stored: StoredRecord = serde_json::from_value(json!({"record":{
			"sequence":sequence, "file_id":"synthetic", "byte_offset":sequence * 100,
			"raw_line":format!("{event}\n"), "event_id":format!("event-{sequence}")},
			"received_at_unix":1000 + sequence}))
		.unwrap();
		construction.apply(event, &stored);
	}
	construction
}

fn report(market: u64, time: &str, provided: u64) -> Value {
	json!({"event":"ColonisationConstructionDepot","timestamp":time,"MarketID":market,
		"ConstructionProgress":0.5,"ConstructionComplete":false,"ConstructionFailed":false,
		"ResourcesRequired":[{"Name":"$steel_name;","Name_Localised":"Steel",
			"RequiredAmount":10,"ProvidedAmount":provided,"Payment":3}]})
}

fn docked(market: u64) -> Value {
	json!({"event":"Docked","MarketID":market,"StationName":"Synthetic\u{200b} depot","StarSystem":"Synthetic","SystemAddress":"2"})
}

fn sequence(observation: Option<&Observation>) -> Option<u64> {
	observation.map(|seen| seen.evidence().sequence)
}

fn kept(site: &Site) -> Vec<u64> {
	site.observations()
		.map(|seen| seen.evidence().sequence)
		.collect()
}

#[test]
fn equal_reports_share_a_status_and_contributions_subtract_nothing() {
	let construction = reduce(
		LIMITS,
		&[
			docked(DEPOT),
			report(DEPOT, "2026-01-01T00:01:00Z", 4),
			report(DEPOT, "2026-01-01T00:02:00Z", 4),
			json!({"event":"ColonisationContribution","MarketID":DEPOT}),
		],
	);
	let site = construction.site(DEPOT).unwrap();
	let [first, second] = site.observations().collect::<Vec<_>>()[..] else {
		panic!("two reports");
	};
	assert!(std::ptr::eq(first.status(), second.status()));
	assert!(first.changed() && !second.changed());
	assert_eq!(second.change_sequence(), 2);
	assert_eq!(second.status().resources[0].remaining, 6);
	assert_eq!((site.reports(), site.changes()), (2, 1));
	assert!(site.awaits_report());
	let station = site.station().unwrap();
	assert_eq!(station.station_name.as_deref(), Some("Synthetic depot"));
	assert_eq!(station.system_address, Some(2));
}

#[test]
fn a_report_without_requirements_does_not_say_that_nothing_is_left() {
	let mut empty = report(DEPOT, "2026-01-01T00:01:00Z", 4);
	empty["ResourcesRequired"] = json!([]);
	let time = "2026-01-01T00:02:00Z";
	let construction = reduce(
		LIMITS,
		&[empty, report(DEPOT, time, 4), report(DEPOT, time, 10)],
	);
	let site = construction.site(DEPOT).unwrap();
	let remaining: Vec<_> = site
		.observations()
		.map(|seen| seen.status().total_remaining)
		.collect();
	assert_eq!(remaining, [None, Some(6), Some(0)]);
}

#[test]
fn as_of_reads_follow_sequence_or_game_time() {
	let construction = reduce(
		LIMITS,
		&[
			report(DEPOT, "2026-01-01T00:02:00Z", 1),
			// Later in the journal, but earlier by the game's clock.
			report(DEPOT, "2026-01-01T00:01:00Z", 2),
			report(DEPOT, "unknown", 3),
		],
	);
	let site = construction.site(DEPOT).unwrap();
	assert_eq!(sequence(site.latest()), Some(3));
	assert_eq!(sequence(site.as_of_sequence(0)), None);
	assert_eq!(sequence(site.as_of_sequence(2)), Some(2));
	assert_eq!(sequence(site.as_of_sequence(9)), Some(3));
	let minute = |n: i64| 1_767_225_600_000 + n * 60_000;
	assert_eq!(sequence(site.as_of_time(minute(0))), None);
	assert_eq!(sequence(site.as_of_time(minute(1))), Some(2));
	assert_eq!(sequence(site.as_of_time(minute(5))), Some(1));
	let before: Vec<_> = site
		.observations_before(3)
		.map(|seen| seen.evidence().sequence)
		.collect();
	assert_eq!(before, [1, 2]);
}

#[test]
fn leaving_ends_the_docking_and_another_station_does_not_name_the_site() {
	for kind in [
		"Undocked",
		"StartJump",
		"FSDJump",
		"CarrierJump",
		"Shutdown",
	] {
		let construction = reduce(LIMITS, &[docked(DEPOT), json!({"event":kind})]);
		assert!(construction.docked().is_none(), "{kind}");
	}
	let on_foot = reduce(
		LIMITS,
		&[docked(DEPOT), json!({"event":"Location","Docked":false})],
	);
	assert!(on_foot.docked().is_none());
	let elsewhere = reduce(LIMITS, &[docked(1), report(DEPOT, "unknown", 1)]);
	assert_eq!(elsewhere.docked().unwrap().market_id, 1);
	assert!(elsewhere.site(DEPOT).unwrap().station().is_none());
}

#[test]
fn malformed_reports_are_counted_and_leave_the_requirements() {
	let time = "2026-01-01T00:01:00Z";
	let mut negative = report(DEPOT, time, 1);
	negative["ResourcesRequired"][0]["ProvidedAmount"] = json!(-1);
	let mut repeated = report(DEPOT, time, 1);
	let row = repeated["ResourcesRequired"][0].clone();
	repeated["ResourcesRequired"]
		.as_array_mut()
		.unwrap()
		.push(row);
	let mut nowhere = report(DEPOT, time, 1);
	nowhere["MarketID"] = json!(null);
	let construction = reduce(
		LIMITS,
		&[report(DEPOT, time, 4), negative, repeated, nowhere],
	);
	assert_eq!(construction.invalid_reports(), 3);
	let site = construction.site(DEPOT).unwrap();
	assert_eq!(sequence(site.latest()), Some(1));
	assert_eq!(site.invalid_report().unwrap().sequence, 3);
}

#[test]
fn the_oldest_reports_and_sites_go_first() {
	let limits = Limits {
		sites: 2,
		observations: 3,
		..LIMITS
	};
	let reports: Vec<_> = [1, 2, 1, 1]
		.map(|market| report(market, "unknown", market))
		.into();
	let mut construction = reduce(limits, &reports);
	assert_eq!(kept(construction.site(1).unwrap()), [3, 4]);
	assert!(construction.site(1).unwrap().truncated());
	assert!(!construction.site(2).unwrap().truncated());

	construction = reduce(limits, &[&reports[..], &[report(3, "unknown", 1)]].concat());
	assert!(construction.site(2).is_none(), "its report is the oldest");
	assert_eq!(construction.sites().count(), 2);
	assert!(construction.truncated());
}

#[test]
fn the_size_limit_keeps_the_latest_report() {
	let limits = Limits { bytes: 1, ..LIMITS };
	let construction = reduce(
		limits,
		&[report(DEPOT, "unknown", 1), report(DEPOT, "unknown", 2)],
	);
	let site = construction.site(DEPOT).unwrap();
	assert_eq!(sequence(site.latest()), Some(2));
	assert_eq!(site.observations().len(), 0);
}
