//! Synthetic journals only.
use super::*;
use serde_json::json;

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`. A null
/// stands for an unreadable line.
fn reduce_with(limits: Limits, events: &[Value]) -> Powerplay {
	let mut powerplay = Powerplay::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		if event.is_null() {
			powerplay.unreadable_line(sequence);
			continue;
		}
		let mut event = event.clone();
		event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
		powerplay.apply(&event, sequence);
	}
	powerplay
}

fn reduce(events: &[Value]) -> Powerplay {
	reduce_with(LIMITS, events)
}

fn statement(power: &str, rank: u64, merits: u64) -> Value {
	json!({"event":"Powerplay","Power":power,"Rank":rank,"Merits":merits,"Votes":0,"TimePledged":3600})
}

fn gain(power: &str, gained: u64, total: u64) -> Value {
	json!({"event":"PowerplayMerits","Power":power,"MeritsGained":gained,"TotalMerits":total})
}

fn jump(name: &str, address: u64) -> Value {
	json!({"event":"FSDJump","StarSystem":name,"SystemAddress":address})
}

fn sequence(source: Option<&Source>) -> Option<u64> {
	source.map(|source| source.evidence.sequence)
}

fn fact(fact: Option<&Fact<u64>>) -> Option<(u64, String, u64)> {
	fact.map(|fact| {
		(
			fact.value,
			fact.source.event.clone(),
			fact.source.evidence.sequence,
		)
	})
}

fn differences(powerplay: &Powerplay) -> Vec<Option<i64>> {
	powerplay.gains().map(|gain| gain.difference).collect()
}

#[test]
fn a_statement_gives_each_fact_with_its_source_and_gains_agree_with_it() {
	let powerplay = reduce(&[
		statement("Synthetic Power", 3, 1_000),
		jump("Synthetic A", u64::MAX),
		gain("Synthetic Power", 50, 1_050),
		gain("Synthetic Power", 100, 1_150),
		json!({"event":"PowerplayRank","Power":"Synthetic Power","Rank":4}),
	]);
	assert_eq!(powerplay.status(), Status::Pledged);
	let pledge = powerplay.pledge().unwrap();
	assert_eq!(pledge.power, "Synthetic Power");
	// The statement named the power; the latest event confirms it.
	assert_eq!(pledge.power_source.event, "Powerplay");
	assert_eq!(sequence(powerplay.settled_by()), Some(5));
	assert!(pledge.began.is_none());
	assert_eq!(
		fact(pledge.rank.as_ref()),
		Some((4, "PowerplayRank".into(), 5))
	);
	assert_eq!(
		fact(pledge.merits.as_ref()),
		Some((1_150, "PowerplayMerits".into(), 4))
	);
	assert_eq!(
		fact(pledge.time_pledged_seconds.as_ref()),
		Some((3600, "Powerplay".into(), 1))
	);
	assert_eq!(
		pledge.merits.as_ref().unwrap().source.evidence.observed_at,
		Some("2026-01-01T00:04:00Z".into())
	);
	// The latest first, each with the system the commander was in.
	let gains: Vec<_> = powerplay.gains().collect();
	assert_eq!(gains.len(), 2);
	assert_eq!(gains[0].merits_gained, Some(100));
	assert_eq!(gains[0].total_merits, Some(1_150));
	assert_eq!(gains[0].difference, Some(0));
	let system = gains[0].system.as_ref().unwrap();
	assert_eq!(system.name.as_deref(), Some("Synthetic A"));
	assert_eq!(system.system_address, Some(u64::MAX));
	assert_eq!(system.source.evidence.sequence, 2);
	let value = serde_json::to_value(gains[0]).unwrap();
	assert_eq!(value["system"]["system_address"], u64::MAX.to_string());
	let check = powerplay.last_check().unwrap();
	assert_eq!(check.expected, Some(1_150));
	assert_eq!(check.difference, Some(0));
	assert_eq!(powerplay.discrepancies().len(), 0);
	assert!(!powerplay.pledge_may_be_outdated());
	assert!(!powerplay.rank_may_be_outdated());
	assert!(!powerplay.merits_may_be_outdated());
}

#[test]
fn a_statement_that_disagrees_with_the_gains_before_it_reports_the_difference() {
	let powerplay = reduce(&[
		statement("Synthetic Power", 2, 500),
		gain("Synthetic Power", 40, 540),
		gain("Synthetic Power", 60, 600),
		// The next session states fewer merits than the gains add up to.
		statement("Synthetic Power", 2, 590),
		// And a gain whose total disagrees with the statement before it.
		gain("Synthetic Power", 10, 620),
	]);
	let discrepancies: Vec<_> = powerplay.discrepancies().collect();
	assert_eq!(discrepancies.len(), 2);
	let merits = &discrepancies[0];
	assert_eq!(merits.statement.event, "PowerplayMerits");
	assert_eq!(merits.expected, Some(600));
	assert_eq!(merits.stated, 620);
	assert_eq!(merits.difference, Some(20));
	let restated = &discrepancies[1];
	assert_eq!(restated.statement.event, "Powerplay");
	assert_eq!(fact(restated.previous.as_ref()).unwrap().0, 600);
	assert_eq!(restated.gains, 0);
	assert_eq!(restated.expected, Some(600));
	assert_eq!(restated.difference, Some(-10));
	assert_eq!(differences(&powerplay), [Some(20), Some(0), Some(0)]);
	// Between two statements, the gains add up as well.
	let between = reduce(&[
		statement("Synthetic Power", 2, 500),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":40}),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":60}),
		statement("Synthetic Power", 2, 650),
	]);
	let check = between.last_check().unwrap();
	assert_eq!((check.gains, check.merits_gained), (2, Some(100)));
	assert_eq!(check.expected, Some(600));
	assert_eq!(check.difference, Some(50));
	// A gain without a total leaves the total unknown, not the old one.
	let unknown = reduce(&[
		statement("Synthetic Power", 2, 500),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":40}),
	]);
	assert!(unknown.pledge().unwrap().merits.is_none());
	assert!(unknown.merits_may_be_outdated());
}

#[test]
fn the_difference_counts_gains_beyond_the_bounded_history() {
	let limits = Limits {
		gains: 2,
		discrepancies: 1,
		..LIMITS
	};
	let mut events = vec![statement("Synthetic Power", 1, 0)];
	for _ in 0..5 {
		events.push(json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":10}));
	}
	events.push(statement("Synthetic Power", 1, 45));
	events.push(statement("Synthetic Power", 1, 44));
	let powerplay = reduce_with(limits, &events);
	assert_eq!(powerplay.gains().len(), 2);
	assert_eq!(powerplay.omissions().gains_dropped, 3);
	let kept: Vec<_> = powerplay.discrepancies().collect();
	assert_eq!(kept.len(), 1);
	assert_eq!(kept[0].difference, Some(-1));
	assert_eq!(powerplay.omissions().discrepancies_dropped, 1);
	// The first check, now dropped, counted all five gains.
	let first = reduce_with(limits, &events[..7]);
	let check = first.last_check().unwrap();
	assert_eq!((check.gains, check.merits_gained), (5, Some(50)));
	assert_eq!(check.difference, Some(-5));
}

#[test]
fn joining_starts_a_pledge_with_unknown_rank_and_merits() {
	let powerplay = reduce(&[
		json!({"event":"PowerplayJoin","Power":"Synthetic Power"}),
		gain("Synthetic Power", 10, 10),
	]);
	assert_eq!(powerplay.status(), Status::Pledged);
	let pledge = powerplay.pledge().unwrap();
	assert_eq!(sequence(pledge.began.as_ref()), Some(1));
	assert!(pledge.rank.is_none());
	assert!(pledge.time_pledged_seconds.is_none());
	assert_eq!(fact(pledge.merits.as_ref()).unwrap().0, 10);
	// Nothing stated a total before, so nothing can be compared.
	assert_eq!(differences(&powerplay), [None]);
	assert!(!powerplay.pledge_may_be_outdated());
	assert!(powerplay.rank_may_be_outdated());
	assert!(!powerplay.merits_may_be_outdated());
}

#[test]
fn defecting_starts_anew_with_the_new_power_and_keeps_past_gains() {
	let powerplay = reduce(&[
		statement("Synthetic Power", 5, 2_000),
		gain("Synthetic Power", 100, 2_100),
		json!({"event":"PowerplayDefect","FromPower":"Synthetic Power","ToPower":"Synthetic Rival"}),
		gain("Synthetic Rival", 30, 30),
	]);
	let pledge = powerplay.pledge().unwrap();
	assert_eq!(pledge.power, "Synthetic Rival");
	assert_eq!(pledge.began.as_ref().unwrap().event, "PowerplayDefect");
	assert!(pledge.rank.is_none());
	assert_eq!(fact(pledge.merits.as_ref()).unwrap().0, 30);
	let powers: Vec<_> = powerplay.gains().map(|gain| gain.power.as_str()).collect();
	assert_eq!(powers, ["Synthetic Rival", "Synthetic Power"]);
	// The total of the old power is no base for the new one.
	assert_eq!(differences(&powerplay), [None, Some(0)]);
	assert_eq!(powerplay.discrepancies().len(), 0);
}

#[test]
fn leaving_ends_the_pledge() {
	let powerplay = reduce(&[
		statement("Synthetic Power", 5, 2_000),
		json!({"event":"PowerplayLeave","Power":"Synthetic Power"}),
	]);
	assert_eq!(powerplay.status(), Status::NotPledged);
	assert!(powerplay.pledge().is_none());
	let departure = powerplay.departure().unwrap();
	assert_eq!(departure.power, "Synthetic Power");
	assert_eq!(departure.source.evidence.sequence, 2);
	assert!(!powerplay.pledge_may_be_outdated());
	assert!(!powerplay.rank_may_be_outdated());
	// A later statement pledges again.
	let again = reduce(&[
		json!({"event":"PowerplayLeave","Power":"Synthetic Power"}),
		statement("Synthetic Rival", 1, 0),
	]);
	assert_eq!(again.status(), Status::Pledged);
	assert!(again.departure().is_none());
}

#[test]
fn a_merit_event_for_another_power_starts_a_new_pledge() {
	let powerplay = reduce(&[
		statement("Synthetic Power", 5, 2_000),
		gain("Synthetic Rival", 30, 30),
	]);
	let pledge = powerplay.pledge().unwrap();
	assert_eq!(pledge.power, "Synthetic Rival");
	assert!(pledge.began.is_none());
	assert!(pledge.rank.is_none());
	assert_eq!(differences(&powerplay), [None]);
}

#[test]
fn a_missed_record_marks_the_answer_until_a_statement_settles_it() {
	let events = [
		statement("Synthetic Power", 3, 1_000),
		jump("Synthetic A", 2),
		Value::Null,
		gain("Synthetic Power", 50, 1_200),
	];
	let missed = reduce(&events);
	assert_eq!(missed.omissions().unreadable_lines, 1);
	assert!(missed.rank_may_be_outdated());
	// The gain names the power and its own total, both newer than the missed
	// record.
	assert!(!missed.pledge_may_be_outdated());
	assert!(!missed.merits_may_be_outdated());
	let before_gain = reduce(&events[..3]);
	assert!(before_gain.pledge_may_be_outdated());
	assert!(before_gain.merits_may_be_outdated());
	let gain = missed.gains().next().unwrap();
	// The missed record may have been a gain or a jump.
	assert_eq!(gain.difference, None);
	assert!(gain.system.is_none());
	assert_eq!(missed.last_check().unwrap().expected, None);
	assert_eq!(missed.discrepancies().len(), 0);
	let mut settled = events.to_vec();
	settled.push(statement("Synthetic Power", 3, 1_200));
	let settled = reduce(&settled);
	assert!(!settled.pledge_may_be_outdated());
	assert!(!settled.rank_may_be_outdated());
	assert_eq!(settled.last_check().unwrap().difference, Some(0));
}

#[test]
fn malformed_events_change_nothing_and_unusable_fields_are_unknown() {
	let base = reduce(&[statement("Synthetic Power", 3, 1_000)]);
	for invalid in [
		json!({"event":"Powerplay","Rank":1}),
		json!({"event":"Powerplay","Power":""}),
		json!({"event":"PowerplayJoin","Power":7}),
		json!({"event":"PowerplayJoin","Power":"   "}),
		json!({"event":"PowerplayLeave"}),
		json!({"event":"PowerplayLeave","Power":7}),
		json!({"event":"PowerplayLeave","Power":"x".repeat(LIMITS.text + 1)}),
		json!({"event":"PowerplayDefect","FromPower":"Synthetic Power"}),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power"}),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":-1,"TotalMerits":"x"}),
		json!({"event":"PowerplayRank","Power":"Synthetic Power","Rank":"high"}),
		json!({"event":"PowerplayRank","Power":"x".repeat(LIMITS.text + 1),"Rank":1}),
	] {
		let mut after = base.clone();
		after.apply(&invalid, 2);
		assert_eq!(after.omissions().invalid_events, 1, "{invalid}");
		assert_eq!(after.pledge(), base.pledge(), "{invalid}");
		assert!(after.pledge_may_be_outdated(), "{invalid}");
	}
	let partial = reduce(&[json!({
		"event":"Powerplay","Power":"Synthetic Power","Rank":"three","Merits":1.5,"TimePledged":60
	})]);
	let pledge = partial.pledge().unwrap();
	assert_eq!(pledge.unreadable_fields, ["Rank", "Merits"]);
	assert!(pledge.rank.is_none());
	assert!(pledge.merits.is_none());
	assert_eq!(fact(pledge.time_pledged_seconds.as_ref()).unwrap().0, 60);
	assert!(partial.rank_may_be_outdated());
	assert!(partial.merits_may_be_outdated());
	assert!(!partial.pledge_may_be_outdated());
}

#[test]
fn a_malformed_leave_cannot_erase_the_pledge() {
	let state = reduce(&[statement("Alpha", 3, 20), json!({"event":"PowerplayLeave"})]);
	assert_eq!(state.status(), Status::Pledged);
	assert!(state.pledge_may_be_outdated());
	assert_eq!(state.pledge().unwrap().power, "Alpha");
}

#[test]
fn later_readable_facts_clear_only_their_own_field_warnings() {
	let mut state = reduce(&[
		json!({"event":"Powerplay","Power":"Alpha","Rank":"?","Merits":"?","TimePledged":40}),
	]);
	state.apply(
		&json!({"event":"PowerplayRank","Power":"Alpha","Rank":4}),
		2,
	);
	assert_eq!(state.pledge().unwrap().unreadable_fields, ["Merits"]);
	state.apply(&gain("Alpha", 10, 50), 3);
	assert_eq!(state.pledge().unwrap().unreadable_fields, [] as [&str; 0]);
}

#[test]
fn discrepancies_stay_with_the_power_that_reported_them() {
	let state = reduce(&[
		statement("Alpha", 3, 20),
		gain("Alpha", 2, 23),
		json!({"event":"PowerplayDefect","FromPower":"Alpha","ToPower":"Beta"}),
		statement("Beta", 1, 10),
	]);
	assert_eq!(state.last_check().unwrap().power, "Beta");
	let mismatch = state.discrepancies().next().unwrap();
	assert_eq!(mismatch.power, "Alpha");
	assert_eq!(mismatch.difference, Some(1));
}

#[test]
fn activity_is_never_attributed_from_nearby_events() {
	let plain = reduce(&[
		statement("Synthetic Power", 1, 0),
		gain("Synthetic Power", 10, 10),
	]);
	let busy = reduce(&[
		statement("Synthetic Power", 1, 0),
		json!({"event":"PowerplayDeliver","Power":"Synthetic Power","Type":"synthetic","Count":5}),
		json!({"event":"Bounty","Reward":1000}),
		gain("Synthetic Power", 10, 10),
	]);
	let [plain, busy] = [&plain, &busy].map(|state| {
		let mut gain = serde_json::to_value(state.gains().next().unwrap()).unwrap();
		gain.as_object_mut().unwrap().remove("source");
		gain
	});
	assert_eq!(plain, busy);
	assert!(busy.get("activity").is_none());
}

#[test]
fn a_commander_reset_forgets_the_pledge() {
	for reset in ["ClearSavedGame", "NewCommander"] {
		let powerplay = reduce(&[
			statement("Synthetic Power", 3, 1_000),
			gain("Synthetic Power", 1, 1_001),
			Value::Null,
			json!({"event":reset,"Name":"Synthetic"}),
		]);
		assert_eq!(powerplay, Powerplay::default(), "{reset}");
		assert_eq!(powerplay.status(), Status::Unknown);
		assert!(powerplay.pledge_may_be_outdated());
	}
}

#[test]
fn applying_one_by_one_equals_rebuilding_from_the_start() {
	let events = [
		statement("Synthetic Power", 3, 1_000),
		jump("Synthetic A", 2),
		gain("Synthetic Power", 50, 1_050),
		Value::Null,
		gain("Synthetic Power", 50, 1_120),
		json!({"event":"PowerplayDefect","FromPower":"Synthetic Power","ToPower":"Synthetic Rival"}),
		statement("Synthetic Rival", 1, 5),
	];
	// Reads between events change nothing.
	let mut incremental = Powerplay::default();
	for (event, sequence) in events.iter().zip(1..) {
		if event.is_null() {
			incremental.unreadable_line(sequence);
		} else {
			let mut event = event.clone();
			event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
			incremental.apply(&event, sequence);
		}
		let _ = (
			incremental.gains().len(),
			incremental.merits_may_be_outdated(),
		);
	}
	assert_eq!(incremental, reduce(&events));
}
