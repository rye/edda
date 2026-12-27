use super::*;
use Certainty::{Likely, Possible, Reported};
use Kind::{Expansion, Retreat};

/// A Wednesday, the last day of the cycle.
fn now() -> DateTime<Utc> {
	time("2026-03-04T12:00:00Z")
}

fn time(text: &str) -> DateTime<Utc> {
	text.parse().expect("a time")
}

fn ago(hours: i64) -> DateTime<Utc> {
	now() - TimeDelta::hours(hours)
}

/// Supports power 1, faction 10 and the superpower 2, and opposes power 5, faction 20
/// and the superpower 3.
fn sides() -> Sides {
	Sides {
		support: Side {
			powers: vec![1],
			factions: vec![10],
			superpowers: vec![2],
		},
		oppose: Side {
			powers: vec![5],
			factions: vec![20],
			superpowers: vec![3],
		},
	}
}

#[test]
fn powerplay_changes_on_thursdays_at_seven() {
	for (now, start) in [
		("2026-03-04T12:00:00Z", "2026-02-26T07:00:00Z"),
		("2026-03-05T06:59:59Z", "2026-02-26T07:00:00Z"),
		("2026-03-05T07:00:00Z", "2026-03-05T07:00:00Z"),
		("2026-03-08T23:00:00Z", "2026-03-05T07:00:00Z"),
		("2026-01-01T03:00:00Z", "2025-12-25T07:00:00Z"),
	] {
		assert_eq!(cycle_start(time(now)), time(start), "{now}");
	}
}

fn level(power: i16, state: i16, progress: f64, over: i32, under: i32) -> Vec<Chance> {
	level_at(now(), power, state, progress, over, under)
}

fn level_at(
	now: DateTime<Utc>,
	power: i16,
	state: i16,
	progress: f64,
	over: i32,
	under: i32,
) -> Vec<Chance> {
	let powers = Powers {
		at: Some(now - TimeDelta::hours(1)),
		controller: Some(power),
		state: Some(state),
		progress: Some(progress),
		reinforcement: Some(over),
		undermining: Some(under),
		contenders: Vec::new(),
	};
	of_powers(&powers, &[], &sides(), now)
}

/// What there is to do, the level that it is about, and the missing control points.
fn levels(found: &[Chance]) -> Vec<(Kind, i16, i64)> {
	let one = |chance: &Chance| match &chance.facts {
		#[expect(clippy::cast_possible_truncation, reason = "at most a million")]
		Facts::Level { next, points, .. } => (chance.kind, *next, *points as i64),
		other => panic!("{other:?}"),
	};
	found.iter().map(one).collect()
}

#[test]
fn a_supported_power_holds_and_raises_its_systems() {
	use Kind::{HoldSystem, RaiseSystem};
	for ((state, progress, over, under), expected) in [
		// Below its level, whatever happened this week.
		((2, -0.1, 0, 0), vec![(HoldSystem, 1, 65_000)]),
		((1, -0.02, 50, 9_000), vec![(HoldSystem, 0, 7_000)]),
		// At this pace it drops within the last 19 hours of the week.
		((3, 0.02, 10, 200_000), vec![(HoldSystem, 2, 20_000)]),
		// It would drop if that went on a little faster.
		((3, 0.04, 10, 200_000), vec![(HoldSystem, 2, 40_000)]),
		((3, 0.06, 10, 200_000), vec![]),
		// It loses points, but too few to matter before the week ends.
		((3, 0.02, 10, 20_000), vec![]),
		((1, 0.01, 0, 1), vec![]),
		// Reinforced more than undermined, or far from dropping.
		((3, 0.1, 20_000, 10), vec![]),
		((2, 0.5, 0, 90_000), vec![]),
		((1, 0.98, 0, 0), vec![(RaiseSystem, 2, 7_000)]),
		((2, 0.99, 0, 0), vec![(RaiseSystem, 3, 6_500)]),
		// So many points take a group of players, and nobody has begun.
		((1, 0.92, 0, 0), vec![]),
		((2, 0.96, 0, 0), vec![]),
		// Here one has, and gets there within the week.
		((1, 0.8, 480_000, 0), vec![(RaiseSystem, 2, 70_000)]),
		// It has reached the next level already, and a Stronghold has none.
		((1, 1.02, 0, 0), vec![]),
		((3, 0.95, 0, 0), vec![]),
		((0, 0.9, 0, 0), vec![]),
	] {
		let found = level(1, state, progress, over, under);
		assert_eq!(
			levels(&found),
			expected,
			"{state} {progress} {over} {under}"
		);
		assert!(found.iter().all(|one| one.helps == [Party::Power(1)]));
		assert!(found.iter().all(|one| one.hinders.is_empty()));
	}
}

#[test]
fn an_opposed_power_is_undermined_where_it_is_weakest() {
	let found = level(5, 2, 0.01, 0, 0);
	assert_eq!(levels(&found), [(Kind::UndermineSystem, 1, 6_500)]);
	assert_eq!(found[0].hinders, [Party::Power(5)]);
	assert_eq!(found[0].helps, []);
	// So many points take a group of players, and nobody has begun.
	assert_eq!(level(5, 1, 0.05, 0, 0), []);
	assert_eq!(level(5, 2, 0.05, 0, 0), []);
	assert_eq!(level(5, 3, 0.05, 0, 0), []);
	// Here one has, and gets there within the week.
	assert_eq!(
		levels(&level(5, 1, 0.08, 0, 180_000)),
		[(Kind::UndermineSystem, 0, 28_000)]
	);
	let urgency = |progress, over, under| level(5, 1, progress, over, under)[0].urgency;
	assert!(urgency(0.01, 0, 0) > urgency(0.02, 0, 0));
	assert!(urgency(0.01, 0, 0) > urgency(0.01, 40_000, 0));
	assert!(urgency(0.01, 0, 0) < urgency(0.01, 0, 40_000));
	// The power holds it with far more than what is left.
	assert_eq!(level(5, 1, 0.01, 300_000, 0), []);
	assert_eq!(level(5, 1, 0.01, 0, 0)[0].certainty, Possible);
	// It falls anyway, unless the power gets it back in time.
	assert!(urgency(-0.02, 0, 0) < urgency(-0.001, 90_000, 0));
	assert_eq!(level(5, 1, -0.5, 0, 90_000), []);
	// Nobody asked about this one.
	assert_eq!(level(7, 1, 0.01, 0, 0), []);
}

#[test]
fn what_falls_at_this_pace_is_urgent_and_what_has_fallen_more_so() {
	let urgency = |progress, under| level(1, 1, progress, 0, under)[0].urgency;
	assert!(urgency(0.01, 90_000) > urgency(0.03, 90_000));
	assert!(urgency(-0.01, 0) > urgency(0.01, 90_000));
	// Far below its level there is less hope.
	assert!(urgency(-0.4, 0) < urgency(0.01, 90_000));
}

#[test]
fn the_weekly_decay_is_no_pace() {
	// Two hours after the change on Thursday, one before that for the report.
	let soon = time("2026-02-26T09:00:00Z");
	// The game counts the decay as undermining: here 5/24 of 700,000 control points.
	assert_eq!(level_at(soon, 1, 3, 0.804_167, 0, 145_833), []);
	assert_eq!(level_at(soon, 5, 3, 0.804_167, 0, 145_833), []);
	// Close to the next level, and only the decay has come since.
	assert_eq!(
		levels(&level_at(soon, 1, 1, 0.98, 0, 23_227)),
		[(Kind::RaiseSystem, 2, 7_000)]
	);
	// What players do on top of it counts.
	assert_eq!(
		levels(&level_at(soon, 1, 3, 0.139_583, 0, 160_417)),
		[(Kind::HoldSystem, 2, 139_583)]
	);
	for (state, start, lost) in [
		(1, 175_600.0, 7_341.7),
		(2, 301_200.0, 23_694.6),
		(3, 456_800.0, 43_083.3),
		// Below a quarter of the level nothing is lost.
		(1, 87_000.0, 0.0),
		(2, 162_000.0, 0.0),
		(3, 200.0, 0.0),
	] {
		assert!((decay(state, start) - lost).abs() < 0.1, "{state} {start}");
	}
}

#[test]
fn the_pace_of_a_week_counts_from_its_start() {
	let of = |hours, gained| {
		// So many hours after the change on Thursday.
		coming(
			gained,
			time("2026-02-26T07:00:00Z") + TimeDelta::hours(hours),
		)
	};
	assert!(
		(of(84, -7_000.0) + 7_000.0).abs() < 1e-6,
		"half of it is over"
	);
	assert!((of(144, 6_000.0) - 1_000.0).abs() < 1e-6);
	// One hour is not multiplied by 167.
	assert!((of(1, -100.0) + 100.0 * (7.0 - 1.0 / 24.0)).abs() < 1e-6);
}

#[test]
fn a_progress_that_wrapped_around_is_below_zero() {
	// 6,500 control points below Fortified, as the journal writes it.
	let written = (4_294_967_296.0 - 6_500.0) / 650_000.0;
	assert_eq!(
		levels(&level(1, 2, written, 0, 6_500)),
		[(Kind::HoldSystem, 1, 6_500)]
	);
	assert!((signed(1.4, 350_000.0) - 1.4).abs() < 1e-9);
	assert!((signed(-0.1, 350_000.0) + 0.1).abs() < 1e-9);
}

#[test]
fn what_nobody_reported_is_no_reason() {
	let mut powers = Powers {
		at: None,
		controller: Some(1),
		state: Some(1),
		progress: Some(-0.1),
		..Powers::default()
	};
	assert_eq!(of_powers(&powers, &[], &sides(), now()), []);
	powers.at = Some(ago(1));
	assert_eq!(of_powers(&powers, &[], &sides(), now()).len(), 1);
	powers.progress = None;
	assert_eq!(of_powers(&powers, &[], &sides(), now()), []);
	assert_eq!(of_factions(&Society::default(), &sides(), now()), []);
}

#[test]
fn a_report_from_before_the_change_is_outdated() {
	let powers = |hours| Powers {
		at: Some(ago(hours)),
		controller: Some(1),
		state: Some(1),
		progress: Some(-0.1),
		..Powers::default()
	};
	let of = |hours| of_powers(&powers(hours), &[], &sides(), now()).remove(0);
	// The cycle began 149 hours ago.
	assert_eq!((of(148).is_outdated, of(148).certainty), (false, Likely));
	assert_eq!((of(150).is_outdated, of(150).certainty), (true, Possible));
}

fn anchor(power: i16, hours: i64) -> Anchor {
	Anchor {
		power,
		address: 9,
		state: 3,
		distance: 12.0,
		at: Some(ago(hours)),
	}
}

fn acquisition(contenders: &[(i16, f64)], anchors: &[Anchor]) -> Vec<Chance> {
	let powers = Powers {
		at: Some(ago(1)),
		state: Some(0),
		contenders: contenders.to_vec(),
		..Powers::default()
	};
	of_powers(&powers, anchors, &sides(), now())
}

fn missing(chance: &Chance) -> (f64, bool) {
	match &chance.facts {
		Facts::Acquire {
			points,
			is_contested,
			..
		} => (*points, *is_contested),
		other => panic!("{other:?}"),
	}
}

#[test]
fn a_supported_power_can_win_what_it_reaches() {
	let reach = [anchor(1, 1)];
	let found = acquisition(&[], &reach);
	assert_eq!(found.len(), 1);
	assert_eq!(missing(&found[0]), (120_000.0, false));
	assert_eq!(found[0].certainty, Likely);
	// Out of reach there is nothing to do.
	assert_eq!(acquisition(&[], &[]), []);
	assert_eq!(acquisition(&[(7, 0.4)], &[]), []);
	// It has begun, so something must reach it that nobody reported lately.
	assert_eq!(acquisition(&[(1, 0.2)], &[])[0].certainty, Possible);
	assert_eq!(acquisition(&[], &[anchor(1, 400)])[0].certainty, Possible);

	let contested = acquisition(&[(7, 0.3), (1, 0.5)], &reach);
	assert_eq!(missing(&contested[0]), (60_000.0, true));
	assert_eq!(contested[0].actions[0], "power_conflict_zones");
	// The one that leads has to be overtaken.
	let behind = acquisition(&[(1, 0.5), (7, 1.25)], &reach);
	assert_eq!(missing(&behind[0]), (90_000.0, true));
	assert!(behind[0].urgency < contested[0].urgency);
	// It is won, unless somebody else is close.
	assert_eq!(acquisition(&[(1, 1.1), (7, 0.1)], &reach), []);
	assert_eq!(
		missing(&acquisition(&[(1, 1.1), (7, 0.9)], &reach)[0]),
		(0.0, true)
	);
}

#[test]
fn only_a_system_that_takes_part_in_powerplay_can_be_won() {
	let of = |state| {
		let powers = Powers {
			at: Some(ago(1)),
			state,
			..Powers::default()
		};
		of_powers(&powers, &[anchor(1, 1)], &sides(), now()).len()
	};
	assert_eq!([of(Some(0)), of(Some(4))], [1, 1]);
	// Nobody controls such a system, and no power ever can.
	assert_eq!([of(None), of(Some(1))], [0, 0]);
}

#[test]
fn winning_a_system_hinders_an_opposed_power_that_leads() {
	let reach = [anchor(1, 1)];
	let leads = acquisition(&[(5, 0.4), (1, 0.2)], &reach);
	assert_eq!(leads[0].hinders, [Party::Power(5)]);
	assert_eq!(leads[0].helps, [Party::Power(1)]);
	let trails = acquisition(&[(5, 0.1), (1, 0.2)], &reach);
	assert_eq!(trails[0].hinders, []);
	assert!(leads[0].urgency > trails[0].urgency);
}

fn faction(id: i32, allegiance: i16, influence: f64) -> Presence {
	Presence {
		faction: id,
		allegiance: Some(allegiance),
		influence: Some(influence),
		..Presence::default()
	}
}

fn with(mut presence: Presence, active: &[i16], pending: &[i16]) -> Presence {
	presence.active = active.to_vec();
	presence.pending = pending.to_vec();
	presence
}

fn society(controller: i32, present: &[Presence]) -> Society {
	Society {
		at: Some(ago(3)),
		controller: Some(controller),
		present: present.to_vec(),
		conflicts: Vec::new(),
	}
}

fn conflict(kind: i16, status: i16, sides: [(i32, i16); 2]) -> Conflict {
	Conflict {
		kind: Some(kind),
		status: Some(status),
		sides: sides.map(|(faction, days)| Fighter {
			faction,
			days_won: Some(days),
			stake: None,
		}),
	}
}

fn kinds(found: &[Chance]) -> Vec<Kind> {
	found.iter().map(|one| one.kind).collect()
}

fn fought(chance: &Chance) -> (Option<i32>, Option<i32>, bool) {
	let id = |side: &Option<Fighter>| side.as_ref().map(|side| side.faction);
	match &chance.facts {
		Facts::Conflict {
			work_for,
			against,
			is_about_control,
			..
		} => (id(work_for), id(against), *is_about_control),
		other => panic!("{other:?}"),
	}
}

#[test]
fn a_conflict_has_a_side_to_fight_for() {
	let war = |one: Presence, other: Presence| {
		let mut found = society(99, &[with(one, &[25], &[]), with(other, &[25], &[])]);
		let ids = [found.present[0].faction, found.present[1].faction];
		found.conflicts = vec![conflict(1, 2, [(ids[0], 1), (ids[1], 2)])];
		of_factions(&found, &sides(), now())
	};
	let found = war(faction(10, 1, 0.2), faction(30, 1, 0.2));
	assert_eq!(kinds(&found), [Kind::Conflict]);
	assert_eq!(fought(&found[0]), (Some(10), Some(30), false));
	assert_eq!(found[0].certainty, Reported);
	assert_eq!(found[0].helps, [Party::Faction(10)]);
	assert_eq!(found[0].hinders, []);

	// Fight for the other side of an opposed one.
	let found = war(faction(20, 1, 0.2), faction(30, 1, 0.2));
	assert_eq!(fought(&found[0]), (Some(30), Some(20), false));
	assert_eq!(found[0].hinders, [Party::Faction(20)]);
	assert_eq!(found[0].helps, []);

	// Both matter, and through their superpowers too.
	let found = war(faction(20, 1, 0.2), faction(31, 2, 0.2));
	assert_eq!(fought(&found[0]), (Some(31), Some(20), false));
	assert_eq!(found[0].helps, [Party::Superpower(2)]);
	assert_eq!(found[0].hinders, [Party::Faction(20)]);

	// An opposed faction of a supported superpower stays opposed.
	let found = war(faction(20, 2, 0.2), faction(30, 1, 0.2));
	assert_eq!(found[0].hinders, [Party::Faction(20)]);

	// A named one comes before another one of the same superpower, and only it is helped.
	for (one, other) in [(10, 31), (31, 10)] {
		let found = war(faction(one, 2, 0.2), faction(other, 2, 0.2));
		assert_eq!(fought(&found[0]), (Some(10), Some(31), false));
		assert_eq!(found[0].helps, [Party::Faction(10)]);
		assert_eq!(found[0].hinders, []);
	}
	let found = war(faction(32, 3, 0.2), faction(20, 3, 0.2));
	assert_eq!(fought(&found[0]), (Some(32), Some(20), false));
	assert_eq!(
		(&found[0].helps, &found[0].hinders),
		(&vec![], &vec![Party::Faction(20)])
	);

	// Two that count the same, or two that nobody named.
	assert_eq!(war(faction(31, 2, 0.2), faction(32, 2, 0.2)), []);
	assert_eq!(war(faction(30, 1, 0.2), faction(31, 1, 0.2)), []);
}

#[test]
fn a_conflict_that_is_decided_or_long_ago_is_over() {
	let fighting = |status, days: [i16; 2], hours| {
		let red = with(faction(10, 1, 0.3), &[9], &[]);
		let blue = with(faction(30, 1, 0.3), &[9], &[]);
		let mut found = society(10, &[red, blue]);
		found.at = Some(ago(hours));
		found.conflicts = vec![conflict(3, status, [(10, days[0]), (30, days[1])])];
		let mut found = of_factions(&found, &sides(), now());
		found.retain(|one| one.kind == Kind::Conflict);
		found
	};
	let active = fighting(2, [3, 3], 3);
	assert_eq!(fought(&active[0]), (Some(10), Some(30), true));
	assert_eq!(active[0].actions, VOTE);
	assert!(active[0].urgency > fighting(2, [3, 0], 3)[0].urgency);
	assert!(active[0].urgency > fighting(1, [0, 0], 3)[0].urgency);
	assert_eq!(fighting(2, [4, 1], 3), []);
	let old = fighting(2, [1, 1], 30);
	assert_eq!((old[0].is_outdated, old[0].certainty), (true, Possible));
	assert_eq!(fighting(2, [1, 1], 9 * 24), []);
}

#[test]
fn a_conflict_that_newer_states_do_not_show_is_uncertain() {
	let mut found = society(99, &[faction(10, 1, 0.3), faction(30, 1, 0.2)]);
	found.conflicts = vec![conflict(1, 2, [(10, 0), (30, 0)])];
	assert_eq!(of_factions(&found, &sides(), now())[0].certainty, Possible);
}

#[test]
fn a_state_alone_shows_a_conflict_without_its_opponent() {
	let found = society(
		10,
		&[with(faction(10, 1, 0.3), &[], &[6]), faction(30, 1, 0.2)],
	);
	let found = of_factions(&found, &sides(), now());
	assert_eq!(fought(&found[0]), (Some(10), None, true));
	assert!(matches!(
		found[0].facts,
		Facts::Conflict {
			kind: Some(2),
			status: 1,
			..
		}
	));
	// The state of the opponent says nothing about a side to take for a superpower.
	let found = society(30, &[with(faction(31, 2, 0.3), &[25], &[])]);
	assert_eq!(of_factions(&found, &sides(), now()), []);
}

#[test]
fn control_is_at_stake_between_near_equals() {
	let found = |own: Presence, other: Presence| {
		let controller = own.faction;
		let mut found = of_factions(&society(controller, &[own, other]), &sides(), now());
		found.retain(|one| one.kind == Kind::Control);
		found
	};
	let sides_of = |chance: &Chance| match chance.facts {
		Facts::Control {
			work_for, against, ..
		} => (work_for, against),
		_ => panic!("{chance:?}"),
	};
	let holds = found(faction(10, 1, 0.31), faction(30, 1, 0.30));
	assert_eq!(sides_of(&holds[0]), (10, 30));
	assert_eq!(holds[0].certainty, Likely);
	let takes = found(faction(30, 1, 0.34), faction(10, 1, 0.30));
	assert_eq!(sides_of(&takes[0]), (10, 30));
	assert_eq!(takes[0].certainty, Possible);
	assert!(holds[0].urgency > takes[0].urgency);
	let against = found(faction(20, 1, 0.31), faction(30, 1, 0.30));
	assert_eq!(sides_of(&against[0]), (30, 20));
	assert_eq!(against[0].hinders, [Party::Faction(20)]);
	assert_eq!(found(faction(10, 1, 0.40), faction(30, 1, 0.30)), []);
	// The challenger has overtaken without a conflict, a little or far.
	for ahead in [0.31, 0.55] {
		for (own, other) in [(30, 10), (10, 30)] {
			let found = found(faction(own, 1, 0.27), faction(other, 1, ahead));
			assert_eq!(found, [], "{own} {ahead}");
		}
	}
	assert_eq!(found(faction(10, 1, 0.06), faction(30, 1, 0.06)), []);
	// Influence stands still in a conflict.
	let fights = with(faction(30, 1, 0.30), &[25], &[]);
	assert_eq!(found(faction(10, 1, 0.31), fights), []);
}

#[test]
fn a_faction_retreats_and_expands_at_its_thresholds() {
	let among = |others: &[Presence], id, influence, active: &[i16], pending: &[i16]| {
		let mut present = others.to_vec();
		present.push(with(faction(id, 1, influence), active, pending));
		let found = of_factions(&society(99, &present), &sides(), now());
		(found.into_iter().next()).map(|one| (one.kind, one.certainty, one.hinders.is_empty()))
	};
	let of = |id, influence, active: &[i16], pending: &[i16]| {
		among(&[faction(98, 1, 0.1)], id, influence, active, pending)
	};
	assert_eq!(of(10, 0.05, &[20], &[]), Some((Retreat, Reported, true)));
	assert_eq!(of(10, 0.02, &[], &[20]), Some((Retreat, Reported, true)));
	assert_eq!(of(20, 0.02, &[20], &[]), Some((Retreat, Reported, false)));
	// Almost all factions with so little stay all the same.
	assert_eq!(of(10, 0.02, &[], &[]), None);
	assert_eq!(of(20, 0.02, &[], &[]), None);
	assert_eq!(of(10, 0.0, &[], &[]), None);
	assert_eq!(of(10, 0.3, &[], &[]), None);
	assert_eq!(of(10, 0.7, &[], &[]), Some((Expansion, Possible, true)));
	// From here on a supported one needs no help.
	assert_eq!(of(10, 0.76, &[], &[]), None);
	assert_eq!(of(20, 0.76, &[], &[]), Some((Expansion, Likely, false)));
	assert_eq!(of(20, 0.76, &[], &[10]), None, "it can't be stopped");
	assert_eq!(among(&[], 20, 1.0, &[], &[]), None, "nobody else is there");
	// A faction that is only one of a superpower's.
	assert_eq!(of(31, 0.02, &[20], &[]), None);
}
