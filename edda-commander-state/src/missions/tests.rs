//! Synthetic journals only.
use super::*;
use serde_json::json;

fn at(minute: u64) -> DateTime<Utc> {
	format!("2026-01-01T00:{minute:02}:00Z").parse().unwrap()
}

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`. A null
/// stands for an unreadable line.
fn reduce_with(limits: Limits, events: &[Value]) -> Missions {
	let mut missions = Missions::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		if event.is_null() {
			missions.unreadable_line(sequence);
			continue;
		}
		let mut event = event.clone();
		event["timestamp"] = json!(at(sequence).to_rfc3339());
		missions.apply(&event, sequence);
	}
	missions
}

fn reduce(events: &[Value]) -> Missions {
	reduce_with(LIMITS, events)
}

/// A delivery that expires at this minute.
fn accepted(id: u64, minute: u64) -> Value {
	json!({
		"event":"MissionAccepted", "MissionID":id, "Name":"Mission_Delivery",
		"LocalisedName":"Deliver 10 units of Beer", "Faction":"Synthetic Union",
		"Commodity":"$Beer_Name;", "Commodity_Localised":"Beer", "Count":10,
		"DestinationSystem":"Alpha", "DestinationStation":"Alpha Port", "Wing":false,
		"Expiry":format!("2026-01-01T00:{minute:02}:00Z"),
		"Influence":"++", "Reputation":"+", "Reward":100,
	})
}

fn event(kind: &str, id: u64) -> Value {
	json!({"event":kind, "MissionID":id, "Name":"Mission_Delivery_name"})
}

fn row(id: u64, seconds: i64) -> Value {
	json!({"MissionID":id, "Name":"Mission_Delivery_name", "PassengerMission":false, "Expires":seconds})
}

fn list(active: &[Value], complete: &[Value], failed: &[Value]) -> Value {
	json!({"event":"Missions", "Active":active, "Complete":complete, "Failed":failed})
}

fn redirected(id: u64) -> Value {
	json!({
		"event":"MissionRedirected", "MissionID":id, "Name":"Mission_Delivery",
		"NewDestinationSystem":"Beta", "NewDestinationStation":"Beta Port",
		"OldDestinationSystem":"Alpha", "OldDestinationStation":"",
	})
}

fn depot(id: u64, update: &str, collected: u64, delivered: u64) -> Value {
	json!({
		"event":"CargoDepot", "MissionID":id, "UpdateType":update, "StartMarketID":0,
		"EndMarketID":7, "ItemsCollected":collected, "ItemsDelivered":delivered,
		"TotalItemsToDeliver":10, "Progress":0.0,
	})
}

fn open_ids(missions: &Missions, minute: u64) -> Vec<u64> {
	let rows = missions.open(at(minute));
	rows.iter().map(|row| row.mission.mission_id).collect()
}

fn ended(missions: &Missions) -> Vec<(u64, Outcome)> {
	missions
		.ended()
		.map(|ended| (ended.mission.mission_id, ended.outcome))
		.collect()
}

fn only(missions: &Missions) -> Mission {
	let rows = missions.open(at(0));
	assert_eq!(rows.len(), 1);
	rows[0].mission.clone()
}

#[test]
fn an_accepted_mission_has_its_details() {
	let mission = only(&reduce(&[accepted(1, 50)]));
	assert_eq!(mission.kind.as_deref(), Some("Mission_Delivery"));
	assert_eq!(mission.title.as_deref(), Some("Deliver 10 units of Beer"));
	assert_eq!(mission.accepted.unwrap().evidence.sequence, 1);
	assert_eq!(mission.expires_at, Some(at(50)));
	assert_eq!(mission.reward, Some(100));
	assert_eq!(mission.influence.as_deref(), Some("++"));
	let cargo = mission.cargo.unwrap();
	assert_eq!((cargo.commodity.as_str(), cargo.count), ("beer", Some(10)));
	let destination = mission.destination.unwrap();
	assert_eq!(destination.star_systems, ["Alpha"]);
	assert_eq!(destination.station_name.as_deref(), Some("Alpha Port"));
	assert_eq!((mission.target, mission.passengers), (None, None));
	assert_eq!(mission.unreadable_fields, [""; 0]);
}

#[test]
fn kills_passengers_tours_and_donations_are_stated() {
	let missions = reduce(&[
		json!({"event":"MissionAccepted","MissionID":1,"Name":"Mission_Massacre",
			"TargetType":"$MissionUtil_FactionTag_Pirate;","TargetType_Localised":"Pirates",
			"TargetFaction":"Synthetic Raiders","KillCount":9,"Wing":true}),
		json!({"event":"MissionAccepted","MissionID":2,"Name":"Mission_Sightseeing",
			"PassengerCount":4,"PassengerType":"Tourist","PassengerVIPs":true,"PassengerWanted":false,
			"DestinationSystem":"Alpha$MISSIONUTIL_MULTIPLE_INNER_SEPARATOR;Beta$MISSIONUTIL_MULTIPLE_FINAL_SEPARATOR;Gamma"}),
		json!({"event":"MissionAccepted","MissionID":3,"Name":"Mission_AltruismCredits","Donation":"500"}),
	]);
	let rows = missions.open(at(0));
	let target = rows[0].mission.target.clone().unwrap();
	assert_eq!(target.kind.as_deref(), Some("Pirates"));
	assert_eq!(target.kill_count, Some(9));
	assert_eq!(rows[0].mission.wing, Some(true));
	assert_eq!(rows[0].expired, None);
	let tour = rows[1].mission;
	assert_eq!(tour.passenger_mission, Some(true));
	assert_eq!(tour.passengers.as_ref().unwrap().wanted, Some(false));
	assert_eq!(
		tour.destination.as_ref().unwrap().star_systems,
		["Alpha", "Beta", "Gamma"]
	);
	assert_eq!(rows[2].mission.donation, Some(500));
	assert_eq!(rows[2].mission.destination, None);
}

#[test]
fn unusable_details_are_named_and_the_mission_stays() {
	let mut event = accepted(1, 50);
	event["Count"] = json!(-1);
	event["Expiry"] = json!("soon");
	event["Faction"] = json!("x".repeat(257));
	event["DestinationSystem"] = json!("Alpha$MISSIONUTIL_MULTIPLE_INNER_SEPARATOR");
	let missions = reduce(&[list(&[], &[], &[]), event]);
	let mission = only(&missions);
	assert_eq!(
		mission.unreadable_fields,
		["Count", "DestinationSystem", "Faction", "Expiry"]
	);
	assert_eq!(mission.cargo.unwrap().count, None);
	assert!(!missions.may_be_outdated());
}

#[test]
fn every_ending_event_ends_the_mission_once() {
	let mut completed = event("MissionCompleted", 1);
	completed["Reward"] = json!(90);
	let mut failed = event("MissionFailed", 2);
	failed["Fine"] = json!(7);
	let missions = reduce(&[
		accepted(1, 50),
		accepted(2, 50),
		accepted(3, 50),
		completed.clone(),
		failed,
		event("MissionAbandoned", 3),
		completed,
	]);
	assert_eq!(missions.open(at(8)), Vec::new());
	assert_eq!(
		ended(&missions),
		[
			(1, Outcome::Completed),
			(3, Outcome::Abandoned),
			(2, Outcome::Failed)
		]
	);
	let rows: Vec<_> = missions.ended().collect();
	assert_eq!(
		(rows[0].mission.reward, rows[0].reward_paid),
		(Some(100), Some(90))
	);
	assert_eq!(rows[2].fine, Some(7));
	assert_eq!(rows[0].ended.evidence.sequence, 7);
	assert!(rows[0].mission.cargo.is_some());
}

#[test]
fn an_ending_without_an_acceptance_is_kept() {
	let mut completed = accepted(1, 50);
	completed["event"] = json!("MissionCompleted");
	let missions = reduce(&[
		list(&[row(1, 600)], &[], &[]),
		redirected(1),
		completed,
		event("MissionAbandoned", 2),
	]);
	let rows: Vec<_> = missions.ended().collect();
	assert_eq!(rows[0].mission.kind.as_deref(), Some("Mission_Delivery"));
	assert_eq!(rows[0].mission.accepted, None);
	let completed = rows[1];
	assert_eq!(
		completed.mission.faction.as_deref(),
		Some("Synthetic Union")
	);
	assert_eq!(
		(completed.mission.reward, completed.reward_paid),
		(None, Some(100))
	);
	// What was known from the list and the redirect is newer or not repeated.
	assert_eq!(completed.mission.expires_at, Some(at(11)));
	let destination = completed.mission.destination.as_ref().unwrap();
	assert_eq!(destination.star_systems, ["Beta"]);
}

#[test]
fn a_list_replaces_the_open_set_and_keeps_details() {
	let missions = reduce(&[
		accepted(1, 50),
		accepted(2, 50),
		list(&[row(1, 2820), row(3, 600)], &[], &[]),
		accepted(4, 40),
	]);
	assert_eq!(open_ids(&missions, 5), [3, 4, 1]);
	let rows = missions.open(at(5));
	assert_eq!(rows[2].mission.reward, Some(100));
	assert_eq!(rows[2].mission.listed_as, Some(ListedAs::Active));
	assert_eq!(rows[1].mission.listed_as, None);
	// Only listed: the expiry is the list's time plus the seconds left.
	let unknown = rows[0].mission;
	assert_eq!(unknown.accepted, None);
	assert_eq!(unknown.kind.as_deref(), Some("Mission_Delivery"));
	assert_eq!(unknown.passenger_mission, Some(false));
	assert_eq!(unknown.expires_at, Some(at(13)));
	assert_eq!((&unknown.cargo, unknown.reward), (&None, None));
	assert_eq!(ended(&missions), [(2, Outcome::NotListed)]);
	assert_eq!(missions.listed().unwrap().evidence.sequence, 3);
	assert_eq!(
		missions.offered(at(5)),
		Offered {
			credits: Some(200),
			missions_without_stated_reward: 1
		}
	);
}

#[test]
fn a_list_brings_back_a_mission_with_its_details() {
	for ending in [list(&[], &[], &[]), event("MissionCompleted", 1)] {
		let missions = reduce(&[accepted(1, 50), ending, list(&[row(1, 60)], &[], &[])]);
		assert_eq!(only(&missions).reward, Some(100));
		assert_eq!(ended(&missions), Vec::new());
	}
}

#[test]
fn failed_and_complete_rows_have_their_own_meaning() {
	let events = [
		accepted(1, 50),
		accepted(2, 50),
		list(&[], &[row(1, 0)], &[row(2, 0), row(3, 0)]),
	];
	let missions = reduce(&events);
	assert_eq!(only(&missions).listed_as, Some(ListedAs::Complete));
	let failed = [(3, Outcome::Failed), (2, Outcome::Failed)];
	assert_eq!(ended(&missions), failed);
	// The game can repeat a failed mission and later write its ending event.
	let mut events = events.to_vec();
	events.push(events[2].clone());
	let repeated = reduce(&events);
	assert_eq!(ended(&repeated), failed);
	let first: Vec<_> = repeated
		.ended()
		.map(|e| e.ended.evidence.sequence)
		.collect();
	assert_eq!(first, [3, 3]);
	events.push(event("MissionFailed", 2));
	assert_eq!(
		ended(&reduce(&events)),
		[(2, Outcome::Failed), (3, Outcome::Failed)]
	);
}

#[test]
fn expiry_is_by_time_and_is_not_a_failure() {
	let events = [accepted(1, 10), accepted(2, 5), accepted(3, 2)];
	let missions = reduce(&events);
	assert_eq!(open_ids(&missions, 4), [2, 1, 3]);
	assert_eq!(open_ids(&missions, 5), [1, 3, 2]);
	let rows = missions.open(at(5));
	let expired: Vec<_> = rows.iter().map(|row| row.expired).collect();
	assert_eq!(expired, [Some(false), Some(true), Some(true)]);
	assert_eq!(missions.offered(at(5)).credits, Some(100));
	assert_eq!(missions.offered(at(20)), Offered::default());
	// The list's own time decides how a mission that it leaves out ended.
	let mut events = events.to_vec();
	events.push(list(&[row(2, 60)], &[], &[]));
	let missions = reduce(&events);
	assert_eq!(
		ended(&missions),
		[(3, Outcome::Expired), (1, Outcome::NotListed)]
	);
	// The game still lists an expired mission, and its ending can follow late.
	assert_eq!(missions.open(at(30))[0].expired, Some(true));
	events.extend([event("MissionFailed", 2), event("MissionAbandoned", 3)]);
	assert_eq!(
		ended(&reduce(&events)),
		[
			(3, Outcome::Abandoned),
			(2, Outcome::Failed),
			(1, Outcome::NotListed)
		]
	);
}

#[test]
fn listed_expiry_is_seconds_left_a_unix_time_or_unknown() {
	let deadline = at(40);
	let mut undated = row(5, 60);
	undated["Expires"] = json!("soon");
	let events = [
		accepted(1, 50),
		list(
			&[
				row(1, 0),
				row(2, 0),
				row(3, 60),
				row(4, deadline.timestamp()),
				undated,
				row(6, i64::from(u32::MAX) - 300),
			],
			&[],
			&[],
		),
	];
	let missions = reduce(&events);
	// Zero is also written while time is left, so it changes nothing.
	let expiry = |id| missions.open[&id].expires_at;
	assert_eq!(expiry(1), Some(at(50)));
	assert_eq!(expiry(2), None);
	assert_eq!(expiry(3), Some(at(3)));
	assert_eq!(expiry(4), Some(deadline));
	assert_eq!(expiry(5), None);
	// A negative number written as an unsigned one is no time in 2106.
	assert_eq!(expiry(6), None);
	assert_eq!(open_ids(&missions, 2), [3, 4, 1, 2, 5, 6]);
}

#[test]
fn an_id_used_again_without_an_acceptance_gets_its_new_expiry() {
	let first = list(&[row(u64::MAX, 60)], &[], &[]);
	let again = list(&[row(u64::MAX, 600)], &[], &[]);
	let empty = list(&[], &[], &[]);
	for (events, minute) in [
		(vec![first.clone(), again.clone()], 12),
		(vec![first.clone(), empty, again], 13),
		// Zero says nothing about the time left.
		(vec![first, list(&[row(u64::MAX, 0)], &[], &[])], 2),
	] {
		assert_eq!(only(&reduce(&events)).expires_at, Some(at(minute)));
	}
}

#[test]
fn a_redirect_changes_the_destination() {
	let mission = only(&reduce(&[accepted(1, 50), redirected(1)]));
	let destination = mission.destination.unwrap();
	assert_eq!(destination.star_systems, ["Beta"]);
	assert_eq!(destination.station_name.as_deref(), Some("Beta Port"));
	let redirect = mission.redirected.unwrap();
	assert_eq!(redirect.from.star_systems, ["Alpha"]);
	assert_eq!(redirect.from.station_name, None);
	assert_eq!(redirect.source.event, "MissionRedirected");
	assert!(mission.cargo.is_some());
}

#[test]
fn cargo_progress_includes_other_wing_members() {
	let mut collect = depot(1, "Collect", 6, 0);
	collect["CargoType"] = json!("$Beer_Name;");
	collect["Count"] = json!(6);
	let events = [accepted(1, 50), collect, depot(1, "WingUpdate", 6, 4)];
	let progress = only(&reduce(&events)).cargo_progress.unwrap();
	assert_eq!(progress.update_type.as_deref(), Some("WingUpdate"));
	assert_eq!(progress.commodity.as_deref(), Some("beer"));
	assert_eq!(progress.items_collected, Some(6));
	assert_eq!(
		(progress.items_delivered, progress.items_remaining),
		(4, Some(6))
	);
	assert_eq!(progress.source.evidence.sequence, 3);
	// More delivered than asked for is no amount that remains.
	let mut over = events.to_vec();
	over.push(depot(1, "WingUpdate", 6, 11));
	let progress = only(&reduce(&over)).cargo_progress.unwrap();
	assert_eq!(progress.items_remaining, None);
}

#[test]
fn a_change_shows_an_unknown_mission_but_never_reopens_an_ended_one() {
	for change in [redirected(1), depot(1, "Deliver", 0, 4)] {
		let missions = reduce(&[list(&[], &[], &[]), change.clone()]);
		let mission = only(&missions);
		assert_eq!((mission.accepted, mission.reward), (None, None));
		assert_eq!(mission.kind.is_some(), change["Name"].is_string());
		// A wing member can report after the commander's own ending event.
		let late = reduce(&[
			accepted(1, 50),
			event("MissionCompleted", 1),
			change.clone(),
		]);
		assert_eq!(late.open(at(4)), Vec::new());
		assert_eq!(ended(&late), [(1, Outcome::Completed)]);
		// A list only left it out. The change proves more.
		let back = reduce(&[accepted(1, 50), list(&[], &[], &[]), change]);
		assert_eq!(only(&back).reward, Some(100));
		assert_eq!(ended(&back), Vec::new());
	}
}

#[test]
fn another_commander_starts_empty() {
	for kind in ["ClearSavedGame", "NewCommander"] {
		let missions = reduce(&[
			accepted(1, 50),
			event("MissionFailed", 2),
			Value::Null,
			list(&[row(1, 60)], &[], &[]),
			json!({"event":kind}),
		]);
		assert_eq!(missions, Missions::default());
		assert!(missions.may_be_outdated(), "no list yet");
	}
}

#[test]
fn malformed_events_change_nothing_and_are_counted() {
	let good = [accepted(1, 50), list(&[row(1, 60)], &[], &[])];
	let mut no_system = redirected(1);
	no_system["NewDestinationSystem"] = json!("");
	let mut no_total = depot(1, "Deliver", 0, 1);
	no_total["TotalItemsToDeliver"] = json!(null);
	for bad in [
		json!({"event":"MissionAccepted"}),
		json!({"event":"MissionCompleted","MissionID":"1"}),
		json!({"event":"MissionFailed","MissionID":-1}),
		json!({"event":"MissionAbandoned"}),
		json!({"event":"Missions","Active":[],"Complete":[]}),
		list(&[json!({"Name":"Mission_Delivery"})], &[], &[]),
		list(&[row(1, 60), row(1, 60)], &[], &[]),
		list(&[row(2, 60)], &[], &[row(2, 0)]),
		no_system,
		no_total,
	] {
		let mut events = good.to_vec();
		events.push(bad.clone());
		let missions = reduce(&events);
		assert_eq!(missions.omissions().invalid_events, 1, "{bad}");
		assert_eq!(missions.open, reduce(&good).open, "{bad}");
		assert_eq!(ended(&missions), Vec::new());
		assert!(missions.may_be_outdated());
	}
	let missions = reduce(&[json!({"MissionID":1})]);
	assert_eq!(missions.omissions().unreadable_lines, 1);
}

#[test]
fn a_new_list_ends_the_doubt_after_a_missed_record() {
	let flags = |missions: &Missions| -> Vec<bool> {
		let rows = missions.open(at(0));
		rows.iter().map(|row| row.may_be_outdated).collect()
	};
	let mut events = vec![accepted(1, 50)];
	assert!(reduce(&events).may_be_outdated(), "no list yet");
	events.push(list(&[row(1, 2880)], &[], &[]));
	assert!(!reduce(&events).may_be_outdated());
	events.extend([Value::Null, accepted(2, 55)]);
	let doubtful = reduce(&events);
	assert!(doubtful.may_be_outdated());
	assert_eq!(flags(&doubtful), [true, false]);
	// The list settles which missions are open. It says nothing about a missed
	// redirect or delivery, so that doubt lasts as long as the mission.
	events.push(list(&[row(1, 2700), row(2, 3000)], &[], &[]));
	let listed = reduce(&events);
	assert!(!listed.may_be_outdated());
	assert_eq!(flags(&listed), [true, false]);
	events.push(event("MissionCompleted", 1));
	assert_eq!(flags(&reduce(&events)), [false]);
	assert_eq!(reduce(&events).omissions().unreadable_lines, 1);
}

#[test]
fn bounds_are_counted_and_a_list_ends_their_effect() {
	let limits = Limits { open: 2, ended: 2 };
	let mut events = vec![
		list(&[], &[], &[]),
		accepted(1, 50),
		accepted(2, 50),
		accepted(3, 50),
	];
	let full = reduce_with(limits, &events);
	assert_eq!(open_ids(&full, 4), [1, 2]);
	assert_eq!(full.omissions().open_missions, 1);
	assert!(full.truncated() && full.may_be_outdated());
	events.push(list(&[row(1, 2700), row(3, 2700)], &[], &[]));
	let listed = reduce_with(limits, &events);
	assert_eq!(open_ids(&listed, 5), [1, 3]);
	assert!(!listed.truncated() && !listed.may_be_outdated());
	// Older endings drop out by design, so they are no doubt about open ones.
	events.extend([event("MissionFailed", 1), event("MissionFailed", 3)]);
	let missions = reduce_with(limits, &events);
	assert_eq!(
		ended(&missions),
		[(3, Outcome::Failed), (1, Outcome::Failed)]
	);
	assert_eq!(missions.omissions().older_ended_missions, 1);
	assert!(!missions.truncated() && !missions.may_be_outdated());
	// A longer list than the bound is refused as a whole.
	events.push(list(&[row(1, 1), row(2, 1)], &[], &[row(3, 1)]));
	let refused = reduce_with(limits, &events);
	assert_eq!(refused.omissions().invalid_events, 1);
	assert_eq!(ended(&refused), ended(&missions));
}

/// Random journals: no mission is in two places or vanishes without a trace,
/// and after a list the open missions are the listed ones.
#[test]
fn random_journals_keep_every_mission_exactly_once() {
	let mut state = 1_u64;
	let mut random = |below: u64| {
		state = state
			.wrapping_mul(6_364_136_223_846_793_005)
			.wrapping_add(1_442_695_040_888_963_407);
		(state >> 33) % below
	};
	for _ in 0..300 {
		let mut missions = Missions::default();
		let mut named = std::collections::BTreeSet::new();
		for sequence in 1..=40 {
			let id = random(6);
			let mut event = match random(8) {
				0 | 1 => accepted(id, random(60)),
				2 => event("MissionCompleted", id),
				3 => event("MissionFailed", id),
				4 => event("MissionAbandoned", id),
				5 => redirected(id),
				6 => depot(id, "WingUpdate", 1, 1),
				_ => {
					let mut rows = [const { Vec::new() }; 3];
					for id in 0..6 {
						if let Some(rows) = rows.get_mut(usize::try_from(random(6)).unwrap()) {
							rows.push(row(id, 60));
							named.insert(id);
						}
					}
					list(&rows[0], &rows[1], &rows[2])
				}
			};
			event["timestamp"] = json!(at(sequence).to_rfc3339());
			missions.apply(&event, sequence);
			if event["event"] == "Missions" {
				let mut listed: Vec<u64> = ["Active", "Complete"]
					.iter()
					.flat_map(|key| event[key].as_array().unwrap())
					.map(|row| row["MissionID"].as_u64().unwrap())
					.collect();
				listed.sort_unstable();
				assert_eq!(missions.open.keys().copied().collect::<Vec<_>>(), listed);
			} else {
				named.insert(id);
			}
			let mut seen: Vec<u64> = missions.open.keys().copied().collect();
			seen.extend(ended(&missions).iter().map(|(id, _)| id));
			seen.sort_unstable();
			assert_eq!(seen, named.iter().copied().collect::<Vec<_>>());
		}
	}
}
