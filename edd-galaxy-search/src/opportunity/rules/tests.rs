use super::*;
use Certainty::{Likely, Possible, Reported};

/// A Wednesday, the last day of the cycle.
fn now() -> DateTime<Utc> {
	time("2026-03-04T12:00:00Z")
}

fn time(text: &str) -> DateTime<Utc> {
	text.parse().expect("a time")
}

fn ago(hours: i64) -> Option<DateTime<Utc>> {
	Some(now() - TimeDelta::hours(hours))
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
	let powers = Powers {
		at: ago(1),
		controller: Some(power),
		state: Some(state),
		progress: Some(progress),
		reinforcement: Some(over),
		undermining: Some(under),
		contenders: Vec::new(),
	};
	of_powers(&powers, &[], &sides(), now())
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
		((3, 0.1, 10, 20_000), vec![(HoldSystem, 2, 100_000)]),
		// Reinforced more than undermined, or far from dropping.
		((3, 0.1, 20_000, 10), vec![]),
		((2, 0.5, 0, 90_000), vec![]),
		((1, 0.8, 0, 0), vec![(RaiseSystem, 2, 70_000)]),
		((2, 0.9, 0, 0), vec![(RaiseSystem, 3, 65_000)]),
		((2, 0.7, 0, 0), vec![]),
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
	let found = level(5, 2, 0.05, 0, 0);
	assert_eq!(levels(&found), [(Kind::UndermineSystem, 1, 32_500)]);
	assert_eq!(found[0].hinders, [Party::Power(5)]);
	assert!(found[0].helps.is_empty());
	assert!(level(5, 2, 0.5, 0, 0).is_empty());
	let urgency = |progress| level(5, 1, progress, 0, 0)[0].urgency;
	assert!(urgency(0.05) > urgency(0.2));
	// Nobody asked about this one.
	assert!(level(7, 1, 0.05, 0, 0).is_empty());
}

#[test]
fn the_faster_a_system_falls_the_more_urgent_it_is() {
	let urgency = |progress, under| level(1, 1, progress, 0, under)[0].urgency;
	assert!(urgency(0.2, 30_000) > urgency(0.2, 1_000));
	assert!(urgency(0.05, 30_000) > urgency(0.2, 30_000));
	assert!(urgency(-0.01, 0) > urgency(0.05, 90_000));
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
	assert!(of_powers(&powers, &[], &sides(), now()).is_empty());
	powers.at = ago(1);
	assert_eq!(of_powers(&powers, &[], &sides(), now()).len(), 1);
	powers.progress = None;
	assert!(of_powers(&powers, &[], &sides(), now()).is_empty());
	assert!(of_factions(&Society::default(), &sides(), now()).is_empty());
}

#[test]
fn a_report_from_before_the_change_is_outdated() {
	let powers = |hours| Powers {
		at: ago(hours),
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
		at: ago(hours),
	}
}

fn acquisition(contenders: &[(i16, f64)], anchors: &[Anchor]) -> Vec<Chance> {
	let powers = Powers {
		at: ago(1),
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
	assert!(acquisition(&[], &[]).is_empty());
	assert!(acquisition(&[(7, 0.4)], &[]).is_empty());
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
	assert!(acquisition(&[(1, 1.1), (7, 0.1)], &reach).is_empty());
	assert_eq!(
		missing(&acquisition(&[(1, 1.1), (7, 0.9)], &reach)[0]),
		(0.0, true)
	);
}

#[test]
fn winning_a_system_hinders_an_opposed_power_that_leads() {
	let reach = [anchor(1, 1)];
	let leads = acquisition(&[(5, 0.4), (1, 0.2)], &reach);
	assert_eq!(leads[0].hinders, [Party::Power(5)]);
	assert_eq!(leads[0].helps, [Party::Power(1)]);
	let trails = acquisition(&[(5, 0.1), (1, 0.2)], &reach);
	assert!(trails[0].hinders.is_empty());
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
		at: ago(3),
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
	assert!(found[0].hinders.is_empty());

	// Fight for the other side of an opposed one.
	let found = war(faction(20, 1, 0.2), faction(30, 1, 0.2));
	assert_eq!(fought(&found[0]), (Some(30), Some(20), false));
	assert_eq!(found[0].hinders, [Party::Faction(20)]);
	assert!(found[0].helps.is_empty());

	// Both matter, and through their superpowers too.
	let found = war(faction(20, 1, 0.2), faction(31, 2, 0.2));
	assert_eq!(fought(&found[0]), (Some(31), Some(20), false));
	assert_eq!(found[0].helps, [Party::Superpower(2)]);
	assert_eq!(found[0].hinders, [Party::Faction(20)]);

	// An opposed faction of a supported superpower stays opposed.
	let found = war(faction(20, 2, 0.2), faction(30, 1, 0.2));
	assert_eq!(found[0].hinders, [Party::Faction(20)]);

	// Two that are supported, or two that nobody named.
	assert!(war(faction(10, 1, 0.2), faction(31, 2, 0.2)).is_empty());
	assert!(war(faction(30, 1, 0.2), faction(31, 1, 0.2)).is_empty());
}

#[test]
fn a_conflict_that_is_decided_or_long_ago_is_over() {
	let fighting = |status, days: [i16; 2], hours| {
		let red = with(faction(10, 1, 0.3), &[9], &[]);
		let blue = with(faction(30, 1, 0.3), &[9], &[]);
		let mut found = society(10, &[red, blue]);
		found.at = ago(hours);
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
	assert!(fighting(2, [4, 1], 3).is_empty());
	let old = fighting(2, [1, 1], 30);
	assert_eq!((old[0].is_outdated, old[0].certainty), (true, Possible));
	assert!(fighting(2, [1, 1], 9 * 24).is_empty());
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
	assert!(of_factions(&found, &sides(), now()).is_empty());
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
	assert!(found(faction(10, 1, 0.40), faction(30, 1, 0.30)).is_empty());
	assert!(found(faction(10, 1, 0.06), faction(30, 1, 0.06)).is_empty());
	// Influence stands still in a conflict.
	let fights = with(faction(30, 1, 0.30), &[25], &[]);
	assert!(found(faction(10, 1, 0.31), fights).is_empty());
}

#[test]
fn a_faction_retreats_and_expands_at_its_thresholds() {
	let of = |id, influence, active: &[i16], pending: &[i16]| {
		let one = with(faction(id, 1, influence), active, pending);
		let found = of_factions(&society(99, &[one]), &sides(), now());
		(found.into_iter().next()).map(|one| (one.kind, one.certainty, one.hinders.is_empty()))
	};
	use Kind::{Expansion, Retreat};
	assert_eq!(of(10, 0.05, &[20], &[]), Some((Retreat, Reported, true)));
	assert_eq!(of(10, 0.02, &[], &[20]), Some((Retreat, Reported, true)));
	assert_eq!(of(20, 0.02, &[], &[]), Some((Retreat, Likely, false)));
	assert_eq!(of(10, 0.03, &[], &[]), Some((Retreat, Possible, true)));
	assert_eq!(of(10, 0.0, &[], &[]), None);
	assert_eq!(of(10, 0.3, &[], &[]), None);
	assert_eq!(of(10, 0.7, &[], &[]), Some((Expansion, Possible, true)));
	// From here on a supported one needs no help.
	assert_eq!(of(10, 0.76, &[], &[]), None);
	assert_eq!(of(20, 0.76, &[], &[]), Some((Expansion, Likely, false)));
	assert_eq!(of(20, 0.76, &[], &[10]), None, "it can't be stopped");
	// A faction that is only one of a superpower's.
	assert_eq!(of(31, 0.02, &[], &[]), None);
}
