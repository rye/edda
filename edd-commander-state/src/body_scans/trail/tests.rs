use super::*;
use crate::body_scans::SpanEnd;
use crate::unsold_data::UnsoldData;
use chrono::{DateTime, SecondsFormat};
use serde_json::{Value, json};

const HOME: u64 = 1;
const FAR: u64 = 2;
const REACH: u64 = 3;

pub(in crate::body_scans) fn at(seconds: i64, mut fields: Value) -> Value {
	let time = DateTime::from_timestamp(seconds, 0).unwrap();
	fields["timestamp"] = json!(time.to_rfc3339_opts(SecondsFormat::Secs, true));
	fields
}

pub(in crate::body_scans) fn jump(seconds: i64, system: u64, x: f64) -> Value {
	at(
		seconds,
		json!({"event": "FSDJump", "StarSystem": format!("Synthetic {system}"), "SystemAddress": system, "StarPos": [x, 0.0, 0.0]}),
	)
}

pub(in crate::body_scans) fn honk(seconds: i64, system: u64, bodies: u64) -> Value {
	at(
		seconds,
		json!({"event": "FSSDiscoveryScan", "SystemAddress": system, "BodyCount": bodies}),
	)
}

pub(in crate::body_scans) fn scan(seconds: i64, system: u64, body: u64) -> Value {
	at(
		seconds,
		json!({"event": "Scan", "ScanType": "Detailed", "SystemAddress": system, "BodyID": body, "BodyName": "Synthetic 1",
			"PlanetClass": "Water world", "MassEM": 0.5, "DistanceFromArrivalLS": 90.0, "WasDiscovered": false, "WasMapped": false, "WasFootfalled": false}),
	)
}

pub(in crate::body_scans) fn map(seconds: i64, system: u64, body: u64) -> Value {
	at(
		seconds,
		json!({"event": "SAAScanComplete", "SystemAddress": system, "BodyID": body, "BodyName": "Synthetic 1", "ProbesUsed": 4, "EfficiencyTarget": 6}),
	)
}

pub(in crate::body_scans) fn land(seconds: i64, system: u64, body: u64) -> Value {
	at(
		seconds,
		json!({"event": "Disembark", "OnPlanet": true, "SystemAddress": system, "BodyID": body}),
	)
}

pub(in crate::body_scans) fn sample(seconds: i64, system: u64, body: u64, kind: &str) -> Value {
	at(
		seconds,
		json!({"event": "ScanOrganic", "ScanType": kind, "SystemAddress": system, "Body": body,
			"Species": "$Synthetic_Moss;", "Species_Localised": "Synthetic moss", "WasLogged": false}),
	)
}

pub(in crate::body_scans) fn game(seconds: i64, event: &str) -> Value {
	at(seconds, json!({"event": event}))
}

/// The records are numbered from 1.
pub(in crate::body_scans) fn journal(events: &[Value]) -> BodyScans {
	let mut scans = BodyScans::default();
	for (event, sequence) in events.iter().zip(1..) {
		scans.apply(event, sequence);
	}
	scans
}

/// What the unsold data says all of it is worth.
fn unsold(events: &[Value]) -> Option<u64> {
	let mut unsold = UnsoldData::default();
	for (event, sequence) in events.iter().zip(1..) {
		unsold.apply(event, sequence);
	}
	unsold.exploration().estimated_credits
}

const fn since(started_at: i64, after_sequence: u64) -> LegStart {
	LegStart {
		started_at,
		after_sequence,
	}
}

const fn part(started_at: i64, after_sequence: u64, ended: Option<SpanEnd>) -> Span {
	Span {
		started_at,
		after_sequence,
		ended,
	}
}

const fn end(at: i64, sequence: u64) -> SpanEnd {
	SpanEnd { at, sequence }
}

fn systems(trail: &Trail) -> Vec<(u64, usize, bool)> {
	let steps = trail.steps.iter();
	steps
		.map(|step| (step.system, step.leg, step.arrived))
		.collect()
}

#[test]
fn a_trail_has_every_stay_with_what_was_found_there() {
	let events = [
		jump(1000, HOME, 0.0),
		// The trip starts here.
		jump(2000, FAR, 30.0),
		honk(2010, FAR, 3),
		scan(2020, FAR, 1),
		map(2100, FAR, 1),
		map(2110, FAR, 1),
		jump(2200, REACH, 70.0),
		// Late, from the system before.
		scan(2201, FAR, 2),
		land(2300, REACH, 4),
		sample(2310, REACH, 4, "Log"),
		sample(2400, REACH, 4, "Analyse"),
		sample(2410, REACH, 4, "Analyse"),
		jump(2500, FAR, 30.0),
		land(2600, FAR, 2),
		land(2700, FAR, 2),
	];
	let trail = journal(&events).trail(&[part(1900, 1, None)], &[since(1900, 1)]);
	assert_eq!(
		systems(&trail),
		[
			(HOME, 0, false),
			(FAR, 0, true),
			(REACH, 0, true),
			(FAR, 0, true)
		]
	);
	let [home, far, reach, again] = &trail.steps[..] else {
		panic!()
	};
	assert_eq!(home.found, Findings::default());
	assert_eq!(far.name.as_deref(), Some("Synthetic 2"));
	assert_eq!(far.position_ly, Some([30.0, 0.0, 0.0]));
	assert_eq!((far.body_count, far.arrived_at), (Some(3), Some(2000)));
	assert_eq!(
		(
			far.found.honked,
			far.found.bodies,
			far.found.undiscovered,
			far.found.mapped,
			far.found.unmapped
		),
		(1, 2, 2, 1, 1)
	);
	assert_eq!(far.found.credits, unsold(&events));
	assert_eq!((reach.found.footfalls, reach.found.untrodden), (1, 0));
	assert_eq!(
		reach.found.samples,
		[Sample {
			body: 4,
			species: "$Synthetic_Moss;".into(),
			name: Some("Synthetic moss".into()),
			was_logged: Some(false),
		}]
	);
	assert_eq!(reach.found.credits, None);
	// The second stay has only what was new in it.
	assert_eq!((again.found.footfalls, again.found.untrodden), (1, 1));
	assert_eq!((again.found.bodies, again.found.credits), (0, None));
	let flown = trail.legs[0];
	assert_eq!((flown.jumps, flown.light_years), (3, 110.0));
	assert_eq!(flown.played_seconds, 800);
	assert_eq!(trail.through, Some(15));
}

#[test]
fn what_the_commander_had_before_the_trip_adds_nothing() {
	let events = [
		jump(1000, FAR, 0.0),
		honk(1010, FAR, 2),
		scan(1020, FAR, 1),
		// The trip starts here.
		honk(2000, FAR, 2),
		scan(2010, FAR, 1),
		map(2100, FAR, 1),
		scan(2110, FAR, 2),
	];
	let trail = |events: &[Value]| journal(events).trail(&[part(1900, 3, None)], &[since(1900, 3)]);
	let credits = |events: &[Value]| trail(events).steps[0].found.credits;
	assert_eq!(credits(&events[..5]), Some(0));
	let before = unsold(&events[..3]).unwrap();
	assert_eq!(
		credits(&events[..6]).unwrap(),
		unsold(&events[..6]).unwrap() - before
	);
	assert_eq!(credits(&events).unwrap(), unsold(&events).unwrap() - before);
	assert_eq!(trail(&events).steps[0].found.bodies, 2);
}

#[test]
fn a_new_aim_splits_a_stay_and_a_pause_leaves_a_gap() {
	let events = [
		jump(1000, HOME, 0.0),
		jump(2000, FAR, 30.0),
		scan(2020, FAR, 1),
		// The aim changes here.
		map(3000, FAR, 1),
		jump(3100, REACH, 70.0),
		// The trip is finished here, and resumed somewhere else.
		jump(4000, HOME, 0.0),
		jump(4100, FAR, 30.0),
		jump(5000, REACH, 70.0),
	];
	let parts = [part(1900, 1, Some(end(3200, 5))), part(4500, 7, None)];
	let legs = [since(1900, 1), since(2900, 3)];
	let scans = journal(&events);
	let trail = scans.trail(&parts, &legs);
	assert_eq!(
		systems(&trail),
		[
			(HOME, 0, false),
			(FAR, 0, true),
			(FAR, 1, false),
			(REACH, 1, true),
			(FAR, 1, false),
			(REACH, 1, true)
		]
	);
	let credits: Vec<_> = trail.steps.iter().map(|step| step.found.credits).collect();
	assert!(credits[1] > Some(0) && credits[2] > Some(0));
	assert_eq!(
		credits[1].unwrap() + credits[2].unwrap(),
		unsold(&events).unwrap()
	);
	assert_eq!(trail.legs.iter().map(|leg| leg.jumps).sum::<u64>(), 3);
	assert_eq!(scans.trip(&parts).jumps, 3);
	// Before the pause, in it, and after it.
	assert_eq!(
		[1, 2, 5, 7, 8].map(|sequence| trail.place_at(sequence)),
		[HOME, FAR, REACH, FAR, REACH].map(Some)
	);
	assert!(trail.arrived_after(REACH, 7) && !trail.arrived_after(FAR, 2));

	// A leg shows where it began before anything happens in it.
	let new = [since(1900, 1), since(5100, 8)];
	let trail = scans.trail(&[part(1900, 1, None)], &new);
	assert_eq!(systems(&trail).last(), Some(&(REACH, 1, false)));
	let resumed = [part(1900, 1, Some(end(2100, 3))), part(5100, 8, None)];
	let trail = scans.trail(&resumed, &legs[..1]);
	assert_eq!(systems(&trail).last(), Some(&(REACH, 0, false)));
	assert_eq!(scans.trail(&[], &[]).steps, []);
}

#[test]
fn only_time_in_the_game_counts() {
	let events = [
		jump(1000, HOME, 0.0),
		jump(1100, FAR, 0.0),
		game(1200, "Shutdown"),
		game(9000, "LoadGame"),
		at(
			9010,
			json!({"event": "Location", "StarSystem": "Synthetic 2", "SystemAddress": FAR, "StarPos": [0.0, 0.0, 0.0]}),
		),
		jump(9100, REACH, 0.0),
		// The game ended without a word.
		game(20_000, "LoadGame"),
		jump(20_050, HOME, 0.0),
	];
	let trail = journal(&events).trail(&[part(1000, 0, None)], &[since(1000, 0)]);
	assert_eq!(trail.legs[0].played_seconds, 200 + 100 + 50);
	// The game says again where the commander is. That is no other stay.
	assert_eq!(trail.steps.len(), 4);
	// Neither is a survey, nor a lost record.
	let trip = journal(&events).trip(&[part(1000, 0, None)]);
	assert_eq!((trip.lost_records, trip.systems.len()), (0, 3));
}

#[test]
fn another_commander_ends_the_trail() {
	let events = [
		jump(1000, HOME, 0.0),
		jump(1100, FAR, 0.0),
		game(1200, "ClearSavedGame"),
		jump(1300, REACH, 0.0),
	];
	let trail = journal(&events).trail(&[part(1050, 1, None)], &[since(1050, 1)]);
	assert_eq!(systems(&trail), [(HOME, 0, false), (FAR, 0, true)]);
}

#[test]
fn a_map_of_what_was_scanned_before_the_trip_adds_what_the_map_is_worth() {
	let before = [
		jump(1000, FAR, 30.0),
		honk(1010, FAR, 3),
		scan(1020, FAR, 1),
	];
	let mut events = before.to_vec();
	events.extend([map(2100, FAR, 1), land(2200, FAR, 1)]);
	let trail = journal(&events).trail(&[part(1900, 3, None)], &[since(1900, 3)]);
	let found = &trail.steps[0].found;
	let rise = unsold(&events).unwrap() - unsold(&before).unwrap();
	assert!(rise > 0);
	assert_eq!((found.credits, found.unvalued), (Some(rise), 0));
	assert_eq!((found.mapped, found.unmapped), (1, 1));
	assert_eq!((found.footfalls, found.untrodden), (1, 1));

	// The scan was made while the trip was paused.
	let paused = [part(900, 0, Some(end(1005, 1))), part(1900, 3, None)];
	let trail = journal(&events).trail(&paused, &[since(900, 0)]);
	let credits = trail.steps.iter().filter_map(|step| step.found.credits);
	assert_eq!(credits.sum::<u64>(), rise);
}

#[test]
fn a_sample_or_a_landing_from_before_the_trip_is_not_new() {
	let events = [
		jump(1000, FAR, 30.0),
		scan(1010, FAR, 4),
		land(1020, FAR, 4),
		sample(1100, FAR, 4, "Analyse"),
		// The trip starts here.
		sample(2100, FAR, 4, "Analyse"),
		land(2200, FAR, 4),
		sample(2300, FAR, 5, "Analyse"),
	];
	let trail = journal(&events).trail(&[part(1900, 4, None)], &[since(1900, 4)]);
	let found = &trail.steps[0].found;
	let bodies: Vec<_> = found.samples.iter().map(|sample| sample.body).collect();
	assert_eq!(bodies, [5]);
	assert_eq!((found.footfalls, found.untrodden), (1, 0));
	// Nothing that could be sold was found, which is not the same as finds for nothing.
	assert_eq!(found.credits, None);
}

#[test]
fn no_time_is_played_twice() {
	let events = [
		jump(1000, HOME, 0.0),
		jump(1100, FAR, 0.0),
		// Written late.
		scan(1040, HOME, 1),
		jump(1200, REACH, 0.0),
	];
	let trail = journal(&events).trail(&[part(1000, 0, None)], &[since(1000, 0)]);
	assert_eq!(trail.legs[0].played_seconds, 200);
}

#[test]
fn only_the_ships_own_jumps_count_and_a_lost_one_leaves_a_gap() {
	let mut taxi = jump(1200, FAR, 50.0);
	taxi["Taxi"] = json!(true);
	let mut crew = jump(1300, REACH, 90.0);
	crew["Multicrew"] = json!(true);
	let events = [
		jump(1100, HOME, 10.0),
		taxi,
		crew,
		jump(1400, HOME, 10.0),
		at(1500, json!({"event": "FSDJump", "StarSystem": "Synthetic"})),
		jump(1600, REACH, 90.0),
		jump(1700, FAR, 50.0),
	];
	let scans = journal(&events);
	let parts = [part(1000, 0, None)];
	let trail = scans.trail(&parts, &[since(1000, 0)]);
	let jumped: Vec<_> = trail.steps.iter().map(|step| step.jumped).collect();
	assert_eq!(jumped, [true, false, false, true, true, true]);
	// Back from the last place, and the one after the gap. Nobody knows the length of the
	// one between.
	assert_eq!((trail.legs[0].jumps, trail.legs[0].light_years), (4, 120.0));
	assert_eq!(scans.trip(&parts).jumps, 4);
}

#[test]
fn a_stay_says_when_it_last_changed() {
	let events = [
		jump(1000, HOME, 0.0),
		jump(1100, FAR, 0.0),
		scan(1110, FAR, 1),
		jump(1200, REACH, 0.0),
		scan(1201, FAR, 2),
	];
	let trail = journal(&events).trail(&[part(1000, 0, None)], &[since(1000, 0)]);
	let through: Vec<_> = trail.steps.iter().map(|step| step.through).collect();
	assert_eq!(through, [1, 5, 4]);
}
