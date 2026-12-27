//! What the game's rules make of a report: who can be helped or hindered, and why now.
//!
//! Frontier publishes few numbers. Those that players measured are marked as such here
//! and in `docs/POLITICS.md`, which has the sources.
use super::Kind;
use chrono::{DateTime, Datelike, Days, NaiveTime, TimeDelta, Utc};
use edd_galaxy_model::vocabulary::Vocabulary;
use serde::Serialize;

/// Control points between the levels, as players measured them: from the bottom of
/// Exploited, Fortified and Stronghold to the top.
const LEVELS: [f64; 3] = [350_000.0, 650_000.0, 1_000_000.0];
/// Control points that win a system nobody controls, as players measured them. A
/// contender's progress is a share of this.
pub(super) const ACQUIRED: f64 = 120_000.0;
/// From this progress of two powers on, they are in conflict over a system.
const CONFLICT: f64 = 0.3;
/// A change of level counts as close if it takes no more than winning a system does.
/// This is a judgment and no rule of the game.
const CLOSE: f64 = ACQUIRED;

/// Influence below which a faction starts to retreat.
const RETREAT: f64 = 0.025;
/// Influence from which a faction starts to expand.
const EXPANSION: f64 = 0.75;
/// Influence that a faction needs to get into a conflict, as players measured it.
const FIGHTS: f64 = 0.07;
/// Days that win a conflict.
const DAYS_TO_WIN: i16 = 4;
// How close to a threshold is close. These are judgments.
const NEAR_RETREAT: f64 = 0.035;
const NEAR_EXPANSION: f64 = 0.65;
const NEAR_CONFLICT: f64 = 0.05;

const EXPANDING: i16 = 10;
const RETREATING: i16 = 20;
/// Civil war, election and war.
const FIGHTING: [i16; 3] = [6, 9, 25];

/// Every day the game counts what players did for factions, at a time that varies.
pub(super) fn is_daily_outdated(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
	now - at > TimeDelta::hours(24)
}

/// A conflict takes at most a day to start and seven to end, and a retreat takes one
/// and six. What was reported before that is over.
fn is_over(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
	now - at > TimeDelta::days(8)
}

/// When the last weekly change of Powerplay was: on Thursday at 07:00 UTC.
pub(super) fn cycle_start(now: DateTime<Utc>) -> DateTime<Utc> {
	let shifted = now - TimeDelta::hours(7);
	let days = (shifted.weekday().num_days_from_monday() + 4) % 7;
	let day = shifted.date_naive();
	let thursday = day.checked_sub_days(Days::new(days.into())).unwrap_or(day);
	thursday.and_time(NaiveTime::MIN).and_utc() + TimeDelta::hours(7)
}

/// How sure it is that this is still so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Certainty {
	/// It is close to a threshold, or the report is from before the last change.
	Possible,
	/// It follows from numbers that the game reported and the rules.
	Likely,
	/// The game itself reported it.
	Reported,
}

/// Something that the player supports or opposes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Party {
	Power(i16),
	Faction(i32),
	Superpower(i16),
}

/// The codes of those that the player supports, or of those they oppose.
#[derive(Clone, Debug, Default)]
pub(super) struct Side {
	pub powers: Vec<i16>,
	pub factions: Vec<i32>,
	pub superpowers: Vec<i16>,
}

impl Side {
	/// Through what the side has a faction. Its own name comes before its superpower.
	fn of(&self, faction: &Presence) -> Option<Party> {
		if self.factions.contains(&faction.faction) {
			return Some(Party::Faction(faction.faction));
		}
		let superpower = faction.allegiance?;
		(self.superpowers.contains(&superpower)).then_some(Party::Superpower(superpower))
	}
}

#[derive(Clone, Debug, Default)]
pub(super) struct Sides {
	pub support: Side,
	pub oppose: Side,
}

/// What a player thinks of a faction.
#[derive(Clone, Copy, PartialEq)]
enum Stance {
	For(Party),
	Against(Party),
	Neither,
}

impl Sides {
	/// A name counts more than the superpower behind it, so a player can oppose one
	/// faction of a superpower that they support.
	fn stance(&self, faction: &Presence) -> Stance {
		match (self.support.of(faction), self.oppose.of(faction)) {
			(_, Some(party @ Party::Faction(_))) => Stance::Against(party),
			(Some(party), _) => Stance::For(party),
			(None, Some(party)) => Stance::Against(party),
			(None, None) => Stance::Neither,
		}
	}

	/// Which of two rivals to work for, if they matter to the player in different ways.
	fn choose<'a>(&self, one: &'a Presence, other: &'a Presence) -> Option<Choice<'a>> {
		let rank = |stance| match stance {
			Stance::For(_) => 1,
			Stance::Neither => 0,
			Stance::Against(_) => -1,
		};
		let (first, second) = (self.stance(one), self.stance(other));
		let (work_for, against, [ours, theirs]) = match rank(first) - rank(second) {
			0 => return None,
			1.. => (one, other, [first, second]),
			_ => (other, one, [second, first]),
		};
		let helps = match ours {
			Stance::For(party) => vec![party],
			_ => Vec::new(),
		};
		let hinders = match theirs {
			Stance::Against(party) => vec![party],
			_ => Vec::new(),
		};
		Some(Choice {
			work_for,
			against,
			helps,
			hinders,
		})
	}
}

struct Choice<'a> {
	work_for: &'a Presence,
	against: &'a Presence,
	helps: Vec<Party>,
	hinders: Vec<Party>,
}

/// A faction in a system.
#[derive(Clone, Debug, Default)]
pub(super) struct Presence {
	pub faction: i32,
	pub allegiance: Option<i16>,
	pub influence: Option<f64>,
	/// The states now, and those that come next.
	pub active: Vec<i16>,
	pub pending: Vec<i16>,
}

impl Presence {
	fn fights(&self) -> bool {
		let mut states = self.active.iter().chain(&self.pending);
		states.any(|state| FIGHTING.contains(state))
	}
}

/// Two factions that fight or vote about who has something.
#[derive(Clone, Debug)]
pub(super) struct Conflict {
	pub kind: Option<i16>,
	/// 0 is over, 1 pending and 2 active.
	pub status: Option<i16>,
	pub sides: [Fighter; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Fighter {
	pub faction: i32,
	pub days_won: Option<i16>,
	pub stake: Option<String>,
}

/// What is known about the factions of a system.
#[derive(Clone, Debug, Default)]
pub(super) struct Society {
	pub at: Option<DateTime<Utc>>,
	pub controller: Option<i32>,
	pub present: Vec<Presence>,
	pub conflicts: Vec<Conflict>,
}

/// What is known about the powers in a system.
#[derive(Clone, Debug, Default)]
pub(super) struct Powers {
	pub at: Option<DateTime<Utc>>,
	pub controller: Option<i16>,
	pub state: Option<i16>,
	pub progress: Option<f64>,
	pub reinforcement: Option<i32>,
	pub undermining: Option<i32>,
	/// The progress of each power that wants the system, if none controls it.
	pub contenders: Vec<(i16, f64)>,
}

/// A system from which a power reaches another one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
	pub power: i16,
	pub address: i64,
	pub state: i16,
	pub distance: f64,
	pub at: Option<DateTime<Utc>>,
}

/// Why now, in numbers. Factions and powers are still codes here.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Facts {
	Level {
		power: i16,
		state: i16,
		/// The level that it can get to.
		next: i16,
		progress: f64,
		/// Control points that are missing until then. For a system that has fallen too
		/// low already, those that bring it back.
		points: f64,
		is_below: bool,
		reinforcement: Option<i32>,
		undermining: Option<i32>,
	},
	Acquire {
		power: i16,
		progress: f64,
		/// Control points until it has won the system and leads.
		points: f64,
		anchor: Option<Anchor>,
		contenders: Vec<(i16, f64)>,
		is_contested: bool,
	},
	Conflict {
		kind: Option<i16>,
		status: i16,
		work_for: Option<Fighter>,
		against: Option<Fighter>,
		is_about_control: bool,
	},
	Control {
		controller: (i32, f64),
		challenger: (i32, f64),
		work_for: i32,
		against: i32,
	},
	Influence {
		faction: i32,
		influence: Option<f64>,
		/// Whether the state is active, or pending. Neither yet, if nothing is here.
		state: Option<&'static str>,
	},
}

/// Something that a player can do for those they support, or against the others.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chance {
	pub kind: Kind,
	pub helps: Vec<Party>,
	pub hinders: Vec<Party>,
	pub facts: Facts,
	/// How much it matters to go there now, 0 to 100, without the distance.
	pub urgency: f64,
	pub certainty: Certainty,
	pub reported_at: DateTime<Utc>,
	pub is_outdated: bool,
	pub actions: &'static [&'static str],
}

impl Chance {
	fn outdated_if(mut self, is_outdated: bool) -> Self {
		if is_outdated {
			self.is_outdated = true;
			self.certainty = Certainty::Possible;
		}
		self
	}
}

const REINFORCE: &[&str] = &[
	"exploration_data",
	"bounties",
	"power_commodities",
	"rare_goods",
	"support_missions",
];
const UNDERMINE: &[&str] = &[
	"power_commodities",
	"cheap_goods",
	"support_missions",
	"holoscreens",
	"power_ships",
];
const ACQUIRE: &[&str] = &[
	"bounties",
	"rare_goods",
	"trade_from_support",
	"power_commodities",
	"holoscreens",
];
const ACQUIRE_CONTESTED: &[&str] = &[
	"power_conflict_zones",
	"bounties",
	"rare_goods",
	"trade_from_support",
	"support_missions",
];
const FIGHT: &[&str] = &["conflict_zones", "combat_missions", "combat_bonds"];
const VOTE: &[&str] = &["election_missions", "exploration_data", "trade"];
const INFLUENCE: &[&str] = &["missions", "exploration_data", "bounties", "trade"];

/// The progress of a system with its sign. The journal writes one below zero as a count
/// of control points in 32 bits, which wraps around.
fn signed(progress: f64, size: f64) -> f64 {
	let wrap = 4_294_967_296.0 / size;
	if progress > wrap / 2.0 {
		progress - wrap
	} else {
		progress
	}
}

/// What can be done in a system for a power or against one.
///
/// `anchors` has, for each supported power that reaches the system, the nearest place
/// from which it does.
pub(super) fn of_powers(
	powers: &Powers,
	anchors: &[Anchor],
	sides: &Sides,
	now: DateTime<Utc>,
) -> Vec<Chance> {
	// Without a report nobody knows whether a power controls it.
	let Some(at) = powers.at else {
		return Vec::new();
	};
	let is_outdated = at < cycle_start(now);
	let found = match powers.controller {
		Some(power) => of_level(powers, power, at, sides).into_iter().collect(),
		None => of_acquisition(powers, anchors, at, sides, now),
	};
	found
		.into_iter()
		.map(|chance| chance.outdated_if(is_outdated))
		.collect()
}

fn of_level(powers: &Powers, power: i16, at: DateTime<Utc>, sides: &Sides) -> Option<Chance> {
	let state = powers.state?;
	let level = LEVELS.get(usize::try_from(state).ok()?.checked_sub(1)?)?;
	let progress = signed(powers.progress?, *level);
	let left = progress * level;
	let chance = |kind, next, points: f64, urgency, certainty| Chance {
		kind,
		helps: if kind == Kind::UndermineSystem {
			Vec::new()
		} else {
			vec![Party::Power(power)]
		},
		hinders: if kind == Kind::UndermineSystem {
			vec![Party::Power(power)]
		} else {
			Vec::new()
		},
		facts: Facts::Level {
			power,
			state,
			next,
			progress,
			points: points.round(),
			is_below: left < 0.0,
			reinforcement: powers.reinforcement,
			undermining: powers.undermining,
		},
		urgency,
		certainty,
		reported_at: at,
		is_outdated: false,
		actions: if kind == Kind::UndermineSystem {
			UNDERMINE
		} else {
			REINFORCE
		},
	};
	if sides.oppose.powers.contains(&power) {
		let urgency = if left < 0.0 {
			70.0
		} else {
			80.0 - 40.0 * left / CLOSE
		};
		return (left <= CLOSE).then(|| {
			chance(
				Kind::UndermineSystem,
				state - 1,
				left.abs(),
				urgency,
				Certainty::Likely,
			)
		});
	}
	if !sides.support.powers.contains(&power) {
		return None;
	}
	if left < 0.0 {
		let urgency = 90.0 - 20.0 * (-left / CLOSE).min(1.0);
		return Some(chance(
			Kind::HoldSystem,
			state - 1,
			-left,
			urgency,
			Certainty::Likely,
		));
	}
	let net = powers
		.undermining
		.zip(powers.reinforcement)
		.map_or(0.0, |(under, over)| f64::from(under) - f64::from(over));
	if net > 0.0 && left <= CLOSE {
		// How much of the way down has gone in this cycle.
		let urgency = 45.0 + 40.0 * net / (net + left);
		return Some(chance(
			Kind::HoldSystem,
			state - 1,
			left,
			urgency,
			Certainty::Possible,
		));
	}
	// A Stronghold is the highest level, and what has reached the next one is done.
	let missing = level - left;
	(state < 3 && missing > 0.0 && missing <= CLOSE).then(|| {
		let urgency = 75.0 - 35.0 * missing / CLOSE;
		chance(
			Kind::RaiseSystem,
			state + 1,
			missing,
			urgency,
			Certainty::Likely,
		)
	})
}

fn of_acquisition(
	powers: &Powers,
	anchors: &[Anchor],
	at: DateTime<Utc>,
	sides: &Sides,
	now: DateTime<Utc>,
) -> Vec<Chance> {
	let mut contenders = powers.contenders.clone();
	contenders.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
	let is_contested = contenders
		.iter()
		.filter(|(_, own)| *own >= CONFLICT)
		.count()
		> 1;
	let mut found = Vec::new();
	for &power in &sides.support.powers {
		let progress = contenders
			.iter()
			.find(|(other, _)| *other == power)
			.map_or(0.0, |(_, progress)| *progress);
		let anchor = anchors.iter().find(|one| one.power == power).copied();
		// Out of reach nothing counts, but a missing report can hide what reaches it.
		if anchor.is_none() && progress <= 0.0 {
			continue;
		}
		let rival = contenders.iter().find(|(other, _)| *other != power);
		let best = rival.map_or(0.0, |(_, progress)| *progress);
		// It is won, and nobody else is near.
		if progress >= 1.0 && best < CONFLICT {
			continue;
		}
		let hinders: Vec<_> = contenders
			.iter()
			.filter(|(other, own)| {
				*own > 0.0 && *own >= progress && sides.oppose.powers.contains(other)
			})
			.map(|(other, _)| Party::Power(*other))
			.collect();
		let mut urgency = 20.0 + 50.0 * progress.min(1.0);
		if !hinders.is_empty() {
			urgency += 15.0;
		}
		// Another one has won it unless somebody overtakes.
		if best >= 1.0 && best > progress {
			urgency -= 15.0;
		}
		let certainty = match anchor.and_then(|anchor| anchor.at) {
			Some(at) if at >= cycle_start(now) => Certainty::Likely,
			_ => Certainty::Possible,
		};
		found.push(Chance {
			kind: Kind::AcquireSystem,
			helps: vec![Party::Power(power)],
			hinders,
			facts: Facts::Acquire {
				power,
				progress,
				points: ((best.max(1.0) - progress) * ACQUIRED).max(0.0).round(),
				anchor,
				contenders: contenders.clone(),
				is_contested,
			},
			urgency,
			certainty,
			reported_at: at,
			is_outdated: false,
			actions: if is_contested {
				ACQUIRE_CONTESTED
			} else {
				ACQUIRE
			},
		});
	}
	found
}

/// What can be done in a system for a minor faction or against one.
pub(super) fn of_factions(society: &Society, sides: &Sides, now: DateTime<Utc>) -> Vec<Chance> {
	let Some(at) = society.at else {
		return Vec::new();
	};
	let is_outdated = is_daily_outdated(at, now);
	let mut found = Vec::new();
	if !is_over(at, now) {
		for conflict in &society.conflicts {
			found.extend(of_conflict(conflict, society, sides, at));
		}
		found.extend(of_unnamed_conflicts(society, sides, at));
	}
	found.extend(of_control(society, sides, at));
	for presence in &society.present {
		found.extend(of_influence(presence, sides, at, now));
	}
	found
		.into_iter()
		.map(|chance| chance.outdated_if(is_outdated))
		.collect()
}

fn of_conflict(
	conflict: &Conflict,
	society: &Society,
	sides: &Sides,
	at: DateTime<Utc>,
) -> Option<Chance> {
	let status = conflict.status.filter(|status| *status > 0)?;
	let won = |fighter: &Fighter| fighter.days_won.unwrap_or(0);
	let [first, second] = &conflict.sides;
	if won(first).max(won(second)) >= DAYS_TO_WIN {
		return None;
	}
	let presence = |fighter: &Fighter| {
		society
			.present
			.iter()
			.find(|one| one.faction == fighter.faction)
	};
	let (one, other) = (presence(first)?, presence(second)?);
	let choice = sides.choose(one, other)?;
	let fighter = |of: &Presence| {
		conflict
			.sides
			.iter()
			.find(|side| side.faction == of.faction)
			.cloned()
	};
	let is_about_control = conflict
		.sides
		.iter()
		.any(|side| Some(side.faction) == society.controller);
	let is_active = status == 2;
	let is_open = is_active && (won(first) - won(second)).abs() <= 1;
	let urgency = if is_active { 78.0 } else { 62.0 }
		+ if is_about_control { 12.0 } else { 0.0 }
		+ if is_open { 5.0 } else { 0.0 };
	// A source without conflicts can have reported the factions since then.
	let is_confirmed = one.fights() || other.fights();
	Some(Chance {
		kind: Kind::Conflict,
		facts: Facts::Conflict {
			kind: conflict.kind,
			status,
			work_for: fighter(choice.work_for),
			against: fighter(choice.against),
			is_about_control,
		},
		helps: choice.helps,
		hinders: choice.hinders,
		urgency,
		certainty: if is_confirmed {
			Certainty::Reported
		} else {
			Certainty::Possible
		},
		reported_at: at,
		is_outdated: false,
		actions: if conflict.kind == Some(3) {
			VOTE
		} else {
			FIGHT
		},
	})
}

/// Conflicts of a named faction of which only its state is known, and not with whom.
fn of_unnamed_conflicts(society: &Society, sides: &Sides, at: DateTime<Utc>) -> Vec<Chance> {
	let is_named = |presence: &&Presence| {
		!society.conflicts.iter().any(|conflict| {
			conflict.status != Some(0)
				&& conflict
					.sides
					.iter()
					.any(|side| side.faction == presence.faction)
		})
	};
	let mut found = Vec::new();
	for presence in society.present.iter().filter(is_named) {
		let of = |states: &[i16]| {
			states
				.iter()
				.find(|state| FIGHTING.contains(state))
				.copied()
		};
		let (state, status) = match (of(&presence.active), of(&presence.pending)) {
			(Some(state), _) => (state, 2),
			(None, Some(state)) => (state, 1),
			(None, None) => continue,
		};
		let fighter = Some(Fighter {
			faction: presence.faction,
			..Fighter::default()
		});
		let (work_for, against, helps, hinders) = match sides.stance(presence) {
			Stance::For(party @ Party::Faction(_)) => (fighter, None, vec![party], Vec::new()),
			Stance::Against(party @ Party::Faction(_)) => (None, fighter, Vec::new(), vec![party]),
			_ => continue,
		};
		let is_about_control = society.controller == Some(presence.faction);
		found.push(Chance {
			kind: Kind::Conflict,
			helps,
			hinders,
			facts: Facts::Conflict {
				// The codes of the states, as those of the kinds of conflicts.
				kind: Some(match state {
					25 => 1,
					6 => 2,
					_ => 3,
				}),
				status,
				work_for,
				against,
				is_about_control,
			},
			urgency: if status == 2 { 74.0 } else { 58.0 }
				+ if is_about_control { 12.0 } else { 0.0 },
			certainty: Certainty::Likely,
			reported_at: at,
			is_outdated: false,
			actions: if state == 9 { VOTE } else { FIGHT },
		});
	}
	found
}

/// Who can lose control to whom. A conflict starts when two factions have the same
/// influence, and one about control decides who has the system.
fn of_control(society: &Society, sides: &Sides, at: DateTime<Utc>) -> Option<Chance> {
	let controller = society.controller?;
	let influence = |one: &Presence| one.influence.unwrap_or(0.0);
	let owner = society
		.present
		.iter()
		.find(|one| one.faction == controller)?;
	let challenger = society
		.present
		.iter()
		.filter(|one| one.faction != controller)
		.max_by(|a, b| influence(a).total_cmp(&influence(b)))?;
	// The influence of those who fight already is held until the end.
	if owner.fights() || challenger.fights() {
		return None;
	}
	let (own, other) = (owner.influence?, challenger.influence?);
	let gap = (own - other).max(0.0);
	if gap > NEAR_CONFLICT || own < FIGHTS || other < FIGHTS {
		return None;
	}
	let choice = sides.choose(owner, challenger)?;
	Some(Chance {
		kind: Kind::Control,
		facts: Facts::Control {
			controller: (owner.faction, own),
			challenger: (challenger.faction, other),
			work_for: choice.work_for.faction,
			against: choice.against.faction,
		},
		helps: choice.helps,
		hinders: choice.hinders,
		urgency: 70.0 - 30.0 * gap / NEAR_CONFLICT,
		certainty: if gap <= 0.02 {
			Certainty::Likely
		} else {
			Certainty::Possible
		},
		reported_at: at,
		is_outdated: false,
		actions: INFLUENCE,
	})
}

/// Whether a named faction is about to leave or to expand. For a superpower one of its
/// thousands of factions hardly matters.
fn of_influence(
	presence: &Presence,
	sides: &Sides,
	at: DateTime<Utc>,
	now: DateTime<Utc>,
) -> Option<Chance> {
	let (helps, hinders, supports) = match sides.stance(presence) {
		Stance::For(party @ Party::Faction(_)) => (vec![party], Vec::new(), true),
		Stance::Against(party @ Party::Faction(_)) => (Vec::new(), vec![party], false),
		_ => return None,
	};
	let state = |code| {
		if is_over(at, now) {
			None
		} else if presence.active.contains(&code) {
			Some("active")
		} else {
			presence.pending.contains(&code).then_some("pending")
		}
	};
	let influence = presence.influence;
	let chance = |kind, state, urgency, certainty| {
		Some(Chance {
			kind,
			helps,
			hinders,
			facts: Facts::Influence {
				faction: presence.faction,
				influence,
				state,
			},
			urgency,
			certainty,
			reported_at: at,
			is_outdated: false,
			actions: INFLUENCE,
		})
	};
	if let Some(state) = state(RETREATING) {
		return chance(Kind::Retreat, Some(state), 75.0, Certainty::Reported);
	}
	let influence = influence?;
	// A conflict keeps the influence as it is. An expansion can't be stopped.
	if presence.fights() || state(EXPANDING).is_some() {
		return None;
	}
	match influence {
		// One that has left stays with zero until somebody reports the others.
		own if own <= 0.0 => None,
		own if own < RETREAT => chance(Kind::Retreat, None, 65.0, Certainty::Likely),
		own if own < NEAR_RETREAT => chance(Kind::Retreat, None, 45.0, Certainty::Possible),
		// It expands without help from here on, but it can still be pulled down.
		own if own >= EXPANSION => {
			if supports {
				None
			} else {
				chance(Kind::Expansion, None, 65.0, Certainty::Likely)
			}
		}
		own if own >= NEAR_EXPANSION => {
			let urgency = 35.0 + 300.0 * (own - NEAR_EXPANSION);
			chance(Kind::Expansion, None, urgency, Certainty::Possible)
		}
		_ => None,
	}
}

/// The name of a code that the model knows.
pub(super) fn word(vocabulary: &Vocabulary, code: Option<i16>) -> Option<&str> {
	vocabulary.name_of(code?)
}

#[cfg(test)]
mod tests;
