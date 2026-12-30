use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

const HOME: u64 = u64::MAX;
const AWAY: u64 = 7;

fn jump(system: u64) -> Value {
	json!({"event":"FSDJump","timestamp":"2026-01-01T00:00:00Z","StarSystem":format!("Synthetic {system}"),"SystemAddress":system})
}

fn honk(system: u64, bodies: u64) -> Value {
	json!({"event":"FSSDiscoveryScan","SystemAddress":system,"BodyCount":bodies,"NonBodyCount":2,"Progress":0.5})
}

fn star(system: u64, body: u64, scan_type: &str) -> Value {
	json!({"event":"Scan","ScanType":scan_type,"SystemAddress":system,"BodyID":body,"BodyName":"Synthetic A","StarType":"K"})
}

fn planet(system: u64, body: u64, scan_type: &str) -> Value {
	json!({"event":"Scan","ScanType":scan_type,"SystemAddress":system,"BodyID":body,"BodyName":"Synthetic A 1","PlanetClass":"Icy body"})
}

fn mapped(system: u64, body: u64, name: &str) -> Value {
	json!({"event":"SAAScanComplete","SystemAddress":system,"BodyID":body,"BodyName":name,"ProbesUsed":4,"EfficiencyTarget":6})
}

fn all_found(system: u64, count: u64) -> Value {
	json!({"event":"FSSAllBodiesFound","SystemAddress":system,"Count":count})
}

fn run(index: &mut BodyScans, events: &[Value]) {
	for event in events {
		let sequence = next(index);
		index.apply(event, sequence);
	}
}

/// Sequence numbers only need to rise.
fn next(_: &BodyScans) -> u64 {
	static SEQUENCE: AtomicU64 = AtomicU64::new(100);
	SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

fn survey(index: &BodyScans) -> Survey {
	index.current().unwrap().survey.unwrap()
}

#[test]
fn a_complete_survey_counts_stars_planets_and_mappings() {
	let mut index = BodyScans::default();
	run(
		&mut index,
		&[
			jump(HOME),
			star(HOME, 0, "AutoScan"),
			honk(HOME, 3),
			planet(HOME, 1, "Detailed"),
		],
	);
	let partial = survey(&index);
	assert_eq!(partial.body_count, Some(3));
	assert_eq!(partial.non_body_count, Some(2));
	assert_eq!(partial.bodies_found, 2);
	assert_eq!(partial.bodies_not_found, Some(1));
	assert_eq!(partial.complete, Some(false));
	assert_eq!(partial.complete_by, None);
	assert!(!partial.may_be_outdated);
	run(
		&mut index,
		&[
			planet(HOME, 2, "Detailed"),
			mapped(HOME, 2, "Synthetic A 2"),
			// A repeated scan counts the body once, by its most direct scan.
			planet(HOME, 1, "AutoScan"),
			all_found(HOME, 3),
		],
	);
	let current = index.current().unwrap();
	assert_eq!(current.system_address, HOME);
	assert_eq!(
		current.name.as_deref(),
		Some("Synthetic 18446744073709551615")
	);
	assert_eq!(current.arrived.event, "FSDJump");
	let done = current.survey.unwrap();
	assert_eq!((done.stars, done.planets, done.planets_mapped), (1, 2, 1));
	assert_eq!(
		done.found_by,
		FoundBy {
			detailed_scan: 2,
			auto_scan: 1,
			nav_beacon: 0,
			other_scan: 0
		}
	);
	assert_eq!(done.bodies_not_found, Some(0));
	assert_eq!(done.complete, Some(true));
	assert_eq!(done.complete_by, Some(CompleteBy::AllBodiesFound));
	assert_eq!(done.all_bodies_found.unwrap().count, Some(3));
	let value = serde_json::to_value(index.current().unwrap()).unwrap();
	assert_eq!(value["system_address"], HOME.to_string());
}

#[test]
fn without_a_discovery_scan_the_total_is_unknown() {
	let mut index = BodyScans::default();
	assert_eq!(index.current(), None);
	run(&mut index, &[jump(HOME)]);
	let empty = survey(&index);
	assert_eq!((empty.body_count, empty.bodies_found), (None, 0));
	assert_eq!(empty.complete, None);
	run(
		&mut index,
		&[star(HOME, 0, "AutoScan"), planet(HOME, 1, "Detailed")],
	);
	let found = survey(&index);
	assert_eq!(found.bodies_found, 2);
	assert_eq!(found.body_count, None);
	assert_eq!(found.bodies_not_found, None);
	assert_eq!(found.complete, None);
}

#[test]
fn a_navigation_beacon_is_counted_apart_from_the_commanders_scans() {
	let mut index = BodyScans::default();
	run(
		&mut index,
		&[
			jump(HOME),
			star(HOME, 0, "AutoScan"),
			honk(HOME, 3),
			json!({"event":"NavBeaconScan","SystemAddress":HOME,"NumBodies":3}),
			planet(HOME, 1, "NavBeaconDetail"),
			planet(HOME, 2, "NavBeacon"),
			star(HOME, 0, "NavBeaconDetail"),
		],
	);
	let beacon = survey(&index);
	assert_eq!(beacon.nav_beacon.as_ref().unwrap().count, Some(3));
	assert_eq!(
		beacon.found_by,
		FoundBy {
			detailed_scan: 0,
			auto_scan: 1,
			nav_beacon: 2,
			other_scan: 0
		}
	);
	assert_eq!(beacon.complete, Some(true));
	assert_eq!(beacon.complete_by, Some(CompleteBy::Count));
	// Resolving a body later moves it to the commander's own scans.
	run(&mut index, &[planet(HOME, 1, "Detailed")]);
	assert_eq!(survey(&index).found_by.detailed_scan, 1);
	assert_eq!(survey(&index).found_by.nav_beacon, 1);
}

#[test]
fn belt_clusters_and_rings_are_not_bodies() {
	let mut index = BodyScans::default();
	run(
		&mut index,
		&[
			jump(HOME),
			honk(HOME, 2),
			star(HOME, 0, "AutoScan"),
			json!({"event":"Scan","ScanType":"Detailed","SystemAddress":HOME,"BodyID":3,"BodyName":"Synthetic A A Belt Cluster 1"}),
			json!({"event":"Scan","ScanType":"Detailed","SystemAddress":HOME,"BodyID":4,"BodyName":"Synthetic odd"}),
			mapped(HOME, 5, "Synthetic A 1 A Ring"),
			mapped(HOME, 6, "Synthetic A 1"),
		],
	);
	let survey = survey(&index);
	assert_eq!(survey.bodies_found, 1);
	assert_eq!(survey.belt_clusters, 1);
	assert_eq!(survey.rings_mapped, 1);
	// Mapped without a scan, and scanned without a class.
	assert_eq!(survey.unclassified, 2);
	assert_eq!(survey.planets_mapped, 0);
	assert_eq!(survey.complete, Some(false));
	// Neither a ring nor a mapping counts as scanned for the body-scan read.
	assert!(!index.scanned((HOME, 5)));
	assert!(index.scanned((HOME, 3)));
	assert_eq!(index.scanned_keys(), 3);
	assert_eq!(index.body_keys(), 5);
}

#[test]
fn a_jump_away_in_the_middle_keeps_each_system_apart_and_a_return_keeps_both() {
	let mut index = BodyScans::default();
	run(
		&mut index,
		&[
			jump(HOME),
			honk(HOME, 3),
			star(HOME, 0, "AutoScan"),
			jump(AWAY),
			// The game can write a scan of the last system after the jump.
			planet(HOME, 1, "Detailed"),
			star(AWAY, 0, "AutoScan"),
		],
	);
	let away = index.current().unwrap();
	assert_eq!(away.system_address, AWAY);
	let away = away.survey.unwrap();
	assert_eq!((away.body_count, away.bodies_found), (None, 1));
	run(
		&mut index,
		&[json!({"event":"Location","StarSystem":"Synthetic home","SystemAddress":HOME})],
	);
	let home = index.current().unwrap();
	assert_eq!(home.arrived.event, "Location");
	let home = home.survey.unwrap();
	assert_eq!(home.body_count, Some(3));
	assert_eq!(home.bodies_found, 2);
	assert_eq!(home.complete, Some(false));
	run(
		&mut index,
		&[json!({"event":"CarrierJump","StarSystem":"Synthetic","SystemAddress":AWAY})],
	);
	assert_eq!(index.current().unwrap().system_address, AWAY);
}

#[test]
fn lost_and_malformed_records_mark_the_survey_until_all_bodies_are_found() {
	let mut index = BodyScans::default();
	run(&mut index, &[jump(HOME), honk(HOME, 2)]);
	assert!(!index.position_may_be_outdated());
	index.unreadable_line(next(&index));
	let torn = survey(&index);
	assert!(torn.may_be_outdated && torn.mapped_may_be_outdated);
	assert!(index.position_may_be_outdated());
	// A system that the lost record could not have described stays settled.
	run(&mut index, &[jump(AWAY)]);
	assert!(!survey(&index).may_be_outdated);
	assert!(!index.position_may_be_outdated());
	run(
		&mut index,
		&[jump(HOME), star(HOME, 0, "AutoScan"), all_found(HOME, 2)],
	);
	let settled = survey(&index);
	assert!(!settled.may_be_outdated);
	assert!(settled.mapped_may_be_outdated);
	// A malformed event of a kind read here is lost as well.
	run(
		&mut index,
		&[json!({"event":"SAAScanComplete","SystemAddress":HOME})],
	);
	assert!(survey(&index).may_be_outdated);
	assert_eq!(index.omissions().invalid_events, 1);
	assert_eq!(index.omissions().unreadable_lines, 1);
	// A scan that names no body may have been one of this system.
	run(
		&mut index,
		&[all_found(HOME, 2), json!({"event":"Scan","BodyID":1})],
	);
	assert!(survey(&index).may_be_outdated);
	assert_eq!(index.unscoped_scan_events(), 1);
	// Unusable counts are unknown, not zero, and the event is invalid.
	let mut fresh = BodyScans::default();
	run(
		&mut fresh,
		&[
			jump(HOME),
			json!({"event":"FSSDiscoveryScan","SystemAddress":HOME,"BodyCount":-1}),
		],
	);
	assert_eq!(survey(&fresh).body_count, None);
	assert!(survey(&fresh).may_be_outdated);
	run(
		&mut fresh,
		&[json!({"event":"FSSAllBodiesFound","SystemAddress":HOME,"Count":"x"})],
	);
	assert!(survey(&fresh).all_bodies_found.is_none());
	assert!(survey(&fresh).may_be_outdated);
	assert!(!fresh.position_may_be_outdated());
	run(&mut fresh, &[all_found(HOME, 2)]);
	assert!(!survey(&fresh).may_be_outdated);
}

#[test]
fn a_record_lost_before_any_arrival_marks_the_next_system() {
	let mut index = BodyScans::default();
	index.unreadable_line(1);
	assert!(index.position_may_be_outdated());
	run(&mut index, &[jump(HOME)]);
	assert!(!index.position_may_be_outdated());
	assert!(survey(&index).may_be_outdated);
	// An arrival without a system leaves the position unknown.
	run(
		&mut index,
		&[json!({"event":"FSDJump","StarSystem":"Synthetic"})],
	);
	assert_eq!(index.current(), None);
	assert_eq!(index.omissions().invalid_events, 1);
}

#[test]
fn a_commander_reset_clears_the_survey_but_not_the_scanned_bodies() {
	let mut index = BodyScans::default();
	run(
		&mut index,
		&[jump(HOME), honk(HOME, 1), star(HOME, 0, "Detailed")],
	);
	index.unreadable_line(next(&index));
	for reset in ["ClearSavedGame", "NewCommander"] {
		run(&mut index, &[json!({"event":reset,"Name":"Synthetic"})]);
		assert_eq!(index.current(), None, "{reset}");
		assert_eq!(index.omissions(), Omissions::default());
		assert!(!index.position_may_be_outdated());
		assert!(index.scanned((HOME, 0)));
		run(&mut index, &[jump(HOME)]);
		let survey = survey(&index);
		assert_eq!(survey.body_count, None);
		assert_eq!(survey.bodies_found, 0);
		assert!(!survey.may_be_outdated && !survey.mapped_may_be_outdated);
	}
	run(&mut index, &[star(HOME, 0, "AutoScan")]);
	assert_eq!(survey(&index).found_by.auto_scan, 1);
	assert_eq!(index.scanned_keys(), 1);
}

#[test]
fn bounds_mark_what_did_not_fit() {
	let limits = Limits {
		body_keys: 2,
		systems: 2,
		facts: 100,
	};
	let mut index = BodyScans::with_limits(limits);
	run(
		&mut index,
		&[
			jump(HOME),
			star(HOME, 0, "AutoScan"),
			mapped(HOME, 1, "Synthetic A 1"),
		],
	);
	assert!(!index.scans_truncated());
	run(&mut index, &[planet(HOME, 2, "Detailed")]);
	assert!(index.scans_truncated());
	assert!(!index.scanned((HOME, 2)));
	assert!(survey(&index).may_be_outdated);
	// A body already kept is still updated.
	run(&mut index, &[planet(HOME, 1, "Detailed")]);
	assert!(index.scanned((HOME, 1)));
	run(&mut index, &[honk(AWAY, 4), jump(3)]);
	assert_eq!(index.systems(), 2);
	// Facts of the current system may have been left out.
	assert_eq!(index.current().unwrap().survey, None);
	assert_eq!(index.limits(), limits);
}

#[test]
fn applying_the_same_records_again_gives_the_same_index() {
	let events = [
		jump(HOME),
		honk(HOME, 3),
		star(HOME, 0, "AutoScan"),
		json!({"event":"Scan"}),
		jump(AWAY),
		planet(HOME, 1, "Detailed"),
		json!({"event":"NewCommander"}),
		jump(HOME),
		mapped(HOME, 1, "Synthetic A 1"),
	];
	let mut first = BodyScans::default();
	let mut second = BodyScans::default();
	for (sequence, event) in (1..).zip(&events) {
		first.apply(event, sequence);
	}
	for (sequence, event) in (1..).zip(&events) {
		second.apply(event, sequence);
	}
	assert_eq!(first, second);
	assert_eq!(first.current(), second.current());
}

#[test]
fn torn_late_scans_and_malformed_arrivals_have_different_scope() {
	let mut index = BodyScans::default();
	run(&mut index, &[jump(HOME), honk(HOME, 2), jump(AWAY)]);
	index.unreadable_line(next(&index));
	run(&mut index, &[jump(HOME)]);
	assert!(survey(&index).may_be_outdated);
	assert!(!index.position_may_be_outdated());
	run(&mut index, &[all_found(HOME, 2)]);
	assert_eq!(survey(&index).bodies_not_found, Some(0));
	assert_eq!(survey(&index).bodies_found, 0);
	run(&mut index, &[json!({"event":"FSDJump"})]);
	assert!(index.position_may_be_outdated());
	run(&mut index, &[jump(99)]);
	assert!(!survey(&index).mapped_may_be_outdated);
	run(
		&mut index,
		&[json!({"event":"NavBeaconScan","SystemAddress":99,"NumBodies":-1})],
	);
	assert!(survey(&index).may_be_outdated);
	assert!(survey(&index).nav_beacon.is_none());
	assert!(!index.position_may_be_outdated());
}

/// 2026-01-01T00:00:00Z.
const START: i64 = 1_767_225_600;

/// The event this many seconds after the start.
fn at(seconds: i64, mut event: Value) -> Value {
	let time = chrono::DateTime::from_timestamp(START + seconds, 0).unwrap();
	event["timestamp"] = json!(time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
	event
}

fn ongoing(after_sequence: u64) -> Span {
	Span {
		started_at: START,
		after_sequence,
		ended: None,
	}
}

/// Applies the events as the records 1, 2, …
fn journal(events: &[Value]) -> BodyScans {
	let mut index = BodyScans::default();
	for (event, sequence) in events.iter().zip(1..) {
		index.apply(event, sequence);
	}
	index
}

fn scan(system: u64, body: u64, was_discovered: bool) -> Value {
	let mut event = planet(system, body, "Detailed");
	event["WasDiscovered"] = json!(was_discovered);
	event["WasMapped"] = json!(false);
	event
}

const PLOTTED: u64 = 70;

fn synthetic_trip() -> Vec<Value> {
	vec![
		// Before the trip, in the system where it starts.
		at(-900, jump(HOME)),
		at(-800, scan(HOME, 9, true)),
		// Plotting is not in the journal's survey facts, and is no visit.
		at(5, json!({"event":"NavRoute"})),
		at(5, json!({"event":"FSDTarget","SystemAddress":PLOTTED})),
		at(60, jump(AWAY)),
		at(62, star(AWAY, 0, "AutoScan")),
		at(70, honk(AWAY, 3)),
		at(90, scan(AWAY, 1, false)),
		at(120, jump(8)),
		// The game can write a scan of the last system after the jump.
		at(121, scan(AWAY, 2, false)),
		at(121, scan(AWAY, 2, true)),
		at(150, honk(8, 1)),
		at(155, star(8, 0, "Detailed")),
		// A repeated jump into the first system, and the rest of its survey.
		at(200, jump(AWAY)),
		at(210, honk(AWAY, 3)),
		at(220, all_found(AWAY, 3)),
		at(300, mapped(AWAY, 1, "Synthetic A 1")),
	]
}

#[test]
fn a_trip_counts_each_system_and_body_once() {
	let index = journal(&synthetic_trip());
	let trip = index.trip(&[ongoing(2)]);
	assert_eq!(
		trip.systems.keys().copied().collect::<Vec<_>>(),
		[AWAY, 8, HOME]
	);
	assert_eq!(trip.jumps, 3);
	assert!(!trip.truncated && !trip.commander_reset && trip.lost_records == 0);
	let home = &trip.systems[&HOME];
	assert!(home.began_here && home.visited() && home.arrivals == 0);
	// The scan from before the trip is not a part of it.
	assert_eq!((home.survey.bodies_found, home.bodies.len()), (0, 0));
	let away = &trip.systems[&AWAY];
	assert_eq!((away.arrivals, away.began_here), (2, false));
	assert_eq!(away.first_arrived_at, Some(START + 60));
	assert_eq!(away.last_arrived_at, Some(START + 200));
	assert_eq!(away.survey.body_count, Some(3));
	assert_eq!(away.survey.bodies_found, 3);
	assert_eq!((away.survey.stars, away.survey.planets), (1, 2));
	assert_eq!(away.survey.planets_mapped, 1);
	assert_eq!(away.survey.complete, Some(true));
	assert_eq!(away.honked_at, [START + 70, START + 210].into());
	let late = &away.bodies[&2];
	assert_eq!(late.scanned_at, [START + 121].into());
	// What the first scan of the trip said.
	assert_eq!(late.was_discovered, Some(false));
	assert!(away.bodies[&1].mapped && away.bodies[&1].counted);
	assert_eq!(trip.systems[&8].survey.complete, Some(true));
	assert_eq!(trip.systems[&8].survey.complete_by, Some(CompleteBy::Count));
	assert!(!trip.systems.contains_key(&PLOTTED));
	// Reading the same journal again, as after a restart, gives the same trip.
	assert_eq!(journal(&synthetic_trip()).trip(&[ongoing(2)]), trip);
	assert_eq!(index.trip(&[]), Trip::default());
}

#[test]
fn a_finished_trip_keeps_its_end_and_a_resumed_one_skips_the_pause() {
	let mut events = synthetic_trip();
	let finished = Span {
		ended: Some(SpanEnd {
			at: START + 170,
			sequence: 13,
		}),
		..ongoing(2)
	};
	let before = journal(&events).trip(&[finished]);
	assert_eq!(before.jumps, 2);
	assert_eq!(before.systems[&AWAY].survey.complete, Some(true));
	assert_eq!(before.systems[&AWAY].survey.planets_mapped, 0);
	// A record of the trip that arrives after its end still counts.
	events.push(at(160, scan(8, 5, false)));
	let index = journal(&events);
	assert_eq!(index.trip(&[finished]).systems[&8].survey.bodies_found, 2);
	let resumed = Span {
		started_at: START + 290,
		after_sequence: 16,
		ended: None,
	};
	let trip = index.trip(&[finished, resumed]);
	let away = &trip.systems[&AWAY];
	// The jump of the pause doesn't count, but the commander is there.
	assert_eq!((trip.jumps, away.arrivals), (2, 1));
	assert!(away.began_here);
	assert_eq!(away.survey.planets_mapped, 1);
	assert!(away.survey.all_bodies_found.is_none());
}

#[test]
fn records_of_a_trip_are_told_by_their_time_too() {
	let index = journal(&[
		at(-900, jump(HOME)),
		// Sent only after the trip had started.
		at(-300, jump(AWAY)),
		at(-200, scan(AWAY, 1, false)),
		// The clock of the game may be a little slow.
		at(-10, jump(8)),
		// Without a time, the order decides.
		star(8, 0, "AutoScan"),
	]);
	let trip = index.trip(&[ongoing(1)]);
	assert_eq!(trip.jumps, 1);
	assert!(!trip.systems.contains_key(&HOME));
	let away = &trip.systems[&AWAY];
	assert!(away.began_here && away.bodies.is_empty());
	assert_eq!(trip.systems[&8].survey.bodies_found, 1);
	assert!(trip.systems[&8].bodies[&0].scanned_at.is_empty());
	let mut records = vec![at(-900, jump(HOME)), star(HOME, 0, "AutoScan")];
	records[1]["timestamp"] = Value::Null;
	let over = Span {
		ended: Some(SpanEnd {
			at: START + 10,
			sequence: 1,
		}),
		..ongoing(1)
	};
	assert!(
		journal(&records).trip(&[over]).systems[&HOME]
			.bodies
			.is_empty()
	);
}

#[test]
fn a_late_scan_alone_is_no_visit() {
	let trip = journal(&[
		at(-900, jump(HOME)),
		at(-800, jump(AWAY)),
		at(3, scan(HOME, 1, false)),
	])
	.trip(&[ongoing(2)]);
	assert!(!trip.systems[&HOME].visited());
	assert_eq!(trip.systems[&HOME].survey.bodies_found, 1);
	assert!(trip.systems[&AWAY].visited());
}

#[test]
fn lost_records_and_a_new_commander_leave_the_trip_uncertain() {
	let mut index = journal(&[at(-900, jump(HOME))]);
	index.unreadable_line(2);
	// The lost line may have been a jump.
	assert!(index.trip(&[ongoing(2)]).systems.is_empty());
	index.apply(&at(10, jump(AWAY)), 3);
	index.unreadable_line(4);
	index.apply(
		&at(20, json!({"event":"SAAScanComplete","SystemAddress":8})),
		5,
	);
	index.apply(&at(30, json!({"event":"FSDJump"})), 6);
	index.apply(&at(31, json!({"event":"SAAScanComplete"})), 7);
	index.apply(&at(40, jump(9)), 8);
	let trip = index.trip(&[ongoing(2)]);
	assert_eq!((trip.lost_records, trip.jumps), (4, 2));
	for system in [AWAY, 8, 9] {
		assert!(trip.systems[&system].survey.may_be_outdated, "{system}");
	}
	assert!(!trip.systems.contains_key(&0));
	index.apply(&at(50, json!({"event":"NewCommander"})), 9);
	index.apply(&at(60, jump(HOME)), 10);
	let reset = index.trip(&[ongoing(2)]);
	assert!(reset.commander_reset);
	assert_eq!(reset.jumps, 2);
	// The other commander's own trip has none of it.
	let own = Span {
		started_at: START + 55,
		..ongoing(9)
	};
	let own = index.trip(&[own]);
	assert!(!own.commander_reset);
	assert_eq!(own.systems.keys().copied().collect::<Vec<_>>(), [HOME]);
	let over = Span {
		ended: Some(SpanEnd {
			at: START + 45,
			sequence: 8,
		}),
		..ongoing(2)
	};
	assert!(!index.trip(&[over]).commander_reset);
	let resumed = Span {
		started_at: START + 55,
		..ongoing(9)
	};
	let resumed = index.trip(&[over, resumed]);
	assert!(resumed.commander_reset && !resumed.systems[&HOME].visited());
}

#[test]
fn a_trip_that_is_longer_than_the_kept_facts_says_so() {
	let mut index = BodyScans::with_limits(Limits { facts: 2, ..LIMITS });
	for (event, sequence) in synthetic_trip().iter().zip(1..) {
		index.apply(event, sequence);
	}
	assert!(index.trip(&[ongoing(2)]).truncated);
	assert!(!index.trip(&[ongoing(15)]).truncated);
	let mut none = BodyScans::with_limits(Limits { facts: 0, ..LIMITS });
	none.apply(&jump(HOME), 1);
	assert!(none.trip(&[ongoing(0)]).truncated);
}
