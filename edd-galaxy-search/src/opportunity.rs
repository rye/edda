//! Where a player can help the powers and factions that they support, or hinder others.
//!
//! The request names who to support and who to oppose, and nothing here knows who asks.
//! [`rules`] says what a report means, and [`read`] gets the reports from the inhabited
//! systems around the start. Named factions that are in few systems are looked up by
//! those instead, which reaches far.
use crate::{
	Near, SearchError,
	measure::{self, Stop, Strategy},
	near::{Best, MIN_SHELL_TIME, Part, Read, Reader, Shell, walk_shells},
	refuse_unless,
	terms::{codes, factions},
};
use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use edd_galaxy_model::vocabulary::{ALLEGIANCE, POWER};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};

mod answer;
mod read;
mod rules;

use read::{Anchors, System};
use rules::{Chance, Facts, Side, Sides, Society, cycle_start};

/// Powers, minor factions and superpowers. Any of them can be left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Causes {
	/// For example `aisling_duval`.
	pub powers: Vec<String>,
	/// Names of minor factions.
	pub factions: Vec<String>,
	/// alliance, empire or federation. This means every minor faction with that
	/// allegiance, but only where control of a system or a conflict is at stake.
	pub superpowers: Vec<String>,
}

impl Causes {
	fn len(&self) -> usize {
		self.powers.len() + self.factions.len() + self.superpowers.len()
	}
}

/// What a player can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OpportunityKind {
	/// Reinforce a system of a supported power that may drop a level.
	HoldSystem,
	/// Reinforce one that is close to the next level.
	RaiseSystem,
	/// Win a system that no power controls for a supported power in reach of it.
	AcquireSystem,
	/// Undermine a system of an opposed power that is close to dropping a level.
	UndermineSystem,
	/// Take a side in a war, civil war or election that is active or pending.
	Conflict,
	/// Keep or win control of a system in which two factions are nearly equal.
	Control,
	/// A faction is about to leave a system.
	Retreat,
	/// A faction is about to expand from a system.
	Expansion,
}
use OpportunityKind as Kind;

/// Whom the player supports and whom they oppose. It needs at least one name, and at most
/// 40 in all.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct OpportunitySearch {
	/// Whom to help. A name cannot also be in `oppose`.
	pub support: Causes,
	/// Whom to hinder. A name cannot also be in `support`.
	pub oppose: Causes,
	/// Only these kinds. If left out, all.
	pub kinds: Vec<OpportunityKind>,
	/// Also what was last reported before the latest weekly change of Powerplay, or
	/// more than a day ago for factions. It comes after everything newer.
	pub include_outdated: bool,
}

impl Default for OpportunitySearch {
	fn default() -> Self {
		Self {
			support: Causes::default(),
			oppose: Causes::default(),
			kinds: Vec::new(),
			include_outdated: true,
		}
	}
}

/// Names that one request may have, for and against together.
const MOST_CAUSES: usize = 40;

impl OpportunitySearch {
	/// Looks up the names.
	async fn sides(&self, db: &mut PgConnection) -> Result<Sides> {
		let count = self.support.len() + self.oppose.len();
		refuse_unless!(
			count > 0,
			"name at least one power, minor faction or superpower to support or oppose"
		);
		refuse_unless!(
			count <= MOST_CAUSES,
			"name at most {MOST_CAUSES} to support or oppose"
		);
		let names = [&*self.support.factions, &*self.oppose.factions].concat();
		let mut supported = factions(db, &names).await?;
		let opposed = supported.split_off(self.support.factions.len());
		let sides = Sides {
			support: side(db, &self.support, supported).await?,
			oppose: side(db, &self.oppose, opposed).await?,
		};
		let (for_, against) = (&sides.support, &sides.oppose);
		let is_both = for_.powers.iter().any(|one| against.powers.contains(one))
			|| (for_.factions.iter()).any(|one| against.factions.contains(one))
			|| (for_.superpowers.iter()).any(|one| against.superpowers.contains(one));
		refuse_unless!(
			!is_both,
			"the same name can't be both supported and opposed"
		);
		Ok(sides)
	}

	fn wants(&self, kind: Kind) -> bool {
		self.kinds.is_empty() || self.kinds.contains(&kind)
	}

	fn wants_any(&self, kinds: &[Kind]) -> bool {
		kinds.iter().any(|kind| self.wants(*kind))
	}
}

async fn side(db: &mut PgConnection, causes: &Causes, factions: Vec<i32>) -> Result<Side> {
	let superpowers = codes(db, &ALLEGIANCE, &causes.superpowers).await?;
	refuse_unless!(
		superpowers.iter().all(|code| (1..=3).contains(code)),
		"the superpowers are alliance, empire and federation"
	);
	Ok(Side {
		powers: codes(db, &POWER, &causes.powers).await?,
		factions,
		superpowers,
	})
}

/// The answer to [`find_opportunities`].
#[derive(Clone, Debug, Serialize)]
pub struct Opportunities {
	/// The most urgent first, and after them all that are outdated.
	pub rows: Vec<Value>,
	/// Whether the rows are the best of those within the radius.
	pub search_complete: bool,
	/// How far from the center everything was compared, in light-years. It is the smaller
	/// one of the next two.
	pub searched_radius_ly: f64,
	/// How far the systems of powers were compared, if the request asks for any.
	pub powers_radius_ly: Option<f64>,
	/// How far minor factions were compared, if the request names any or a superpower.
	pub factions_radius_ly: Option<f64>,
	/// How many systems were compared, and how many of them could not be judged.
	pub looked_at: LookedAt,
	/// The week of Powerplay by which the rows were judged.
	pub powerplay_cycle: PowerplayCycle,
}

/// How much of what is within the radius is known. What nobody reported can't be in the
/// rows, and that is not to say that there is nothing to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LookedAt {
	/// Inhabited systems that were compared.
	pub systems: usize,
	/// Those of them where nobody reported the powers or factions that were asked for.
	pub without_report: usize,
	/// Those where the report is from before the last change.
	pub outdated: usize,
}

/// One week of Powerplay, after which the game counts what players did for the powers.
///
/// The weeks change on Thursday at 07:00 UTC. Which week it is follows from the time that
/// the search goes by, not from a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PowerplayCycle {
	/// When the week began.
	pub started_at: DateTime<Utc>,
	/// When it ends and the next one begins.
	pub ends_at: DateTime<Utc>,
}

/// Finds what a player can do for those they support and against those they oppose, the
/// most urgent first.
///
/// Each row of the answer is one thing to do in one system. The fields:
///
/// - `address`, `name`, `position_ly`, `distance_ly`, `population`, `allegiance`,
///   `controlling_faction`, `power`, `power_state` and `powers` of the system
/// - `kind`: an [`OpportunityKind`]
/// - `score`: how urgent it is, less for systems that are far away. It decides the order.
/// - `helps` and `hinders`: objects with `type` and `name`, from the names of the request
/// - `why`: the facts behind it, which differ by kind. For a system of a power these are
///   for example `state`, `next_state` and `progress_percent`, and for a conflict
///   `work_for` and `against`.
/// - `actions`: words for what to do, for example `bounties`
/// - `certainty`: `possible`, `likely` or `reported`
/// - `reported_at`: when somebody reported these facts
/// - `outdated`: whether that is before the last change of the game, as
///   [`OpportunitySearch::include_outdated`] explains. Such rows come last.
/// - `details_missing`: true if the time was up before the names and the facts of the
///   system were read. Left out otherwise.
///
/// The time by the clock of this computer decides what is outdated. To give another time,
/// use [`find_opportunities_at`].
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the database fails.
pub async fn find_opportunities(
	db: &mut PgConnection,
	search: &OpportunitySearch,
	near: &Near,
	time: Duration,
) -> Result<Opportunities, SearchError> {
	find_opportunities_at(db, search, near, Utc::now(), time).await
}

/// [`find_opportunities`] at another time, which decides what is outdated.
///
/// # Errors
/// As [`find_opportunities`].
pub async fn find_opportunities_at(
	db: &mut PgConnection,
	search: &OpportunitySearch,
	near: &Near,
	now: DateTime<Utc>,
	time: Duration,
) -> Result<Opportunities, SearchError> {
	near.check()?;
	let start = Instant::now();
	let sides = search.sides(db).await?;
	let finding = time.mul_f64(0.85);
	let left = || finding.saturating_sub(start.elapsed());
	let mut finder = Finder::new(search, sides, near, now);
	let reads_factions = !finder.named.is_empty() || finder.reads_superpowers;
	let mut listed = None;
	if reads_factions && !finder.reads_superpowers && left() >= MIN_SHELL_TIME {
		measure::strategy(Strategy::WholeFirst);
		listed = read::with_factions(db, &finder.named, near, left() / 3).await?;
	}
	let mut radii = Radii::default();
	let mut reached = near.radius_ly;
	if finder.reads_powers || (reads_factions && listed.is_none()) {
		// The factions are read after the walk, and need time too.
		let share = if reads_factions { 0.6 } else { 1.0 };
		let time = left().mul_f64(share);
		let found = walk_shells(
			db,
			near,
			Best::Ranked,
			time,
			&mut crate::Execution::ordinary(),
			&mut finder,
		)
		.await?;
		radii.powers = finder.reads_powers.then_some(found.searched_radius_ly);
		if listed.is_none() {
			reached = found.searched_radius_ly;
		}
	}
	if reads_factions {
		let systems = listed.unwrap_or_else(|| std::mem::take(&mut finder.passed));
		let compared = finder.compare(db, systems, left()).await?;
		if compared.is_some() {
			// Otherwise the walk has said why it ended.
			measure::stopped(Stop::BudgetExhausted);
		}
		radii.factions = Some(compared.unwrap_or(reached));
	}
	let searched = radii.smaller().unwrap_or(near.radius_ly);
	let is_complete = searched >= near.radius_ly;
	if is_complete {
		measure::stopped(Stop::WholeRadius);
	}
	measure::finished(is_complete);
	let cycle = cycle_start(now);
	let best = finder.best_within(radii);
	Ok(Opportunities {
		looked_at: LookedAt {
			systems: finder.seen.len(),
			without_report: finder.without_report.len(),
			outdated: finder.outdated.len(),
		},
		rows: answer::rows(db, best, now, time.saturating_sub(start.elapsed())).await?,
		search_complete: is_complete,
		searched_radius_ly: searched,
		powers_radius_ly: radii.powers,
		factions_radius_ly: radii.factions,
		powerplay_cycle: PowerplayCycle {
			started_at: cycle,
			ends_at: cycle + TimeDelta::days(7),
		},
	})
}

/// How far from the start the powers and the factions were compared, if somebody asked
/// for them. Either can run out of time without the other.
#[derive(Clone, Copy, Default)]
struct Radii {
	powers: Option<f64>,
	factions: Option<f64>,
}

impl Radii {
	fn smaller(self) -> Option<f64> {
		self.powers
			.into_iter()
			.chain(self.factions)
			.reduce(f64::min)
	}

	fn of(self, kind: Kind) -> f64 {
		let radius = match kind {
			Kind::HoldSystem | Kind::RaiseSystem | Kind::AcquireSystem | Kind::UndermineSystem => {
				self.powers
			}
			Kind::Conflict | Kind::Control | Kind::Retreat | Kind::Expansion => self.factions,
		};
		radius.unwrap_or_default()
	}
}

/// A chance with its place in the order.
struct Ranked {
	chance: Chance,
	address: i64,
	at: [f64; 3],
	distance: f64,
	/// The urgency less the way there.
	score: f64,
}

impl Ranked {
	fn new(chance: Chance, system: &System) -> Self {
		// A point for every 10 light-years, so that the nearer one of two like ones wins.
		let score = (chance.urgency - (system.distance / 10.0).min(20.0)).max(0.0);
		Self {
			chance,
			address: system.address,
			at: system.at,
			distance: system.distance,
			score,
		}
	}

	fn order(&self, other: &Self) -> std::cmp::Ordering {
		(self.chance.is_outdated.cmp(&other.chance.is_outdated))
			.then(other.score.total_cmp(&self.score))
			.then(self.distance.total_cmp(&other.distance))
			.then(self.address.cmp(&other.address))
	}
}

/// Systems whose factions are read at once.
const BATCH: usize = 2_000;

/// Collects the chances of all systems that were read so far.
struct Finder<'a> {
	search: &'a OpportunitySearch,
	sides: Sides,
	now: DateTime<Utc>,
	limit: usize,
	reads_powers: bool,
	reads_superpowers: bool,
	/// Named factions of both sides, if what was asked for can be about them.
	named: Vec<i32>,
	anchors: Anchors,
	/// Systems that were read for their reach before the walk came to them.
	ahead: Vec<System>,
	/// Systems that the walk came to.
	passed: Vec<System>,
	found: Vec<Ranked>,
	/// When a named faction was last reported, and whether it expands. The state is one of
	/// the whole faction, but older reports from other systems lack it.
	expands: HashMap<i32, (DateTime<Utc>, bool)>,
	seen: HashSet<i64>,
	without_report: HashSet<i64>,
	outdated: HashSet<i64>,
}

impl<'a> Finder<'a> {
	fn new(search: &'a OpportunitySearch, sides: Sides, near: &Near, now: DateTime<Utc>) -> Self {
		let reads_powers = (!sides.support.powers.is_empty()
			&& search.wants_any(&[Kind::HoldSystem, Kind::RaiseSystem, Kind::AcquireSystem]))
			|| (!sides.oppose.powers.is_empty() && search.wants(Kind::UndermineSystem));
		let reads_superpowers = !(sides.support.superpowers.is_empty()
			&& sides.oppose.superpowers.is_empty())
			&& search.wants_any(&[Kind::Conflict, Kind::Control]);
		let of_factions = [
			Kind::Conflict,
			Kind::Control,
			Kind::Retreat,
			Kind::Expansion,
		];
		let named = if search.wants_any(&of_factions) {
			[&*sides.support.factions, &*sides.oppose.factions].concat()
		} else {
			Vec::new()
		};
		let reaching = if search.wants(Kind::AcquireSystem) {
			sides.support.powers.clone()
		} else {
			Vec::new()
		};
		Self {
			search,
			sides,
			now,
			limit: near.limit,
			reads_powers,
			reads_superpowers,
			named,
			anchors: Anchors::new(reaching),
			ahead: Vec::new(),
			passed: Vec::new(),
			found: Vec::new(),
			expands: HashMap::new(),
			seen: HashSet::new(),
			without_report: HashSet::new(),
			outdated: HashSet::new(),
		}
	}

	/// Notes how old the report about a system is.
	fn note(&mut self, address: i64, at: Option<DateTime<Utc>>, is_outdated: bool) {
		self.seen.insert(address);
		if at.is_none() {
			self.without_report.insert(address);
		} else if is_outdated {
			self.outdated.insert(address);
		}
	}

	fn add(&mut self, chances: Vec<Chance>, system: &System) {
		for chance in chances {
			if self.search.wants(chance.kind)
				&& (self.search.include_outdated || !chance.is_outdated)
			{
				self.found.push(Ranked::new(chance, system));
			}
		}
	}

	/// The best ones that are not farther than what was searched for their part.
	fn best_within(&mut self, radii: Radii) -> Vec<Ranked> {
		let mut best = std::mem::take(&mut self.found);
		best.retain(|one| {
			// What a faction has begun can't be stopped and needs no help.
			let is_begun = matches!(one.chance.facts, Facts::Influence { faction, .. }
				if one.chance.kind == Kind::Expansion
					&& self.expands.get(&faction).is_some_and(|(_, expands)| *expands));
			!is_begun && one.distance <= radii.of(one.chance.kind)
		});
		best.sort_by(Ranked::order);
		best.truncate(self.limit);
		best
	}

	/// Compares the factions of some systems, the nearest first. If the time is up before
	/// the last one, answers the distance up to which none is missing.
	async fn compare(
		&mut self,
		db: &mut PgConnection,
		mut systems: Vec<System>,
		time: Duration,
	) -> Result<Option<f64>> {
		let start = Instant::now();
		// Of a superpower's factions any can matter, so every system does.
		let named = (!self.reads_superpowers).then(|| self.named.clone());
		systems.sort_by(|a, b| a.distance.total_cmp(&b.distance));
		let mut done = 0.0;
		for batch in systems.chunks(BATCH) {
			let left = time.saturating_sub(start.elapsed());
			if left < MIN_SHELL_TIME {
				return Ok(Some(done));
			}
			let addresses = batch.iter().map(|system| system.address).collect();
			let Some(mut societies) =
				read::societies(db, addresses, named.as_deref(), left).await?
			else {
				return Ok(Some(done));
			};
			for system in batch {
				let society = societies.remove(&system.address);
				if society.is_some() || named.is_none() {
					self.add_factions(society.unwrap_or_default(), system);
				}
			}
			done = batch.last().map_or(done, |system| system.distance);
		}
		Ok(None)
	}

	fn add_factions(&mut self, mut society: Society, system: &System) {
		society.at = system.factions_at;
		society.controller = system.controller;
		self.note(
			system.address,
			society.at.filter(|_| !society.present.is_empty()),
			rules::is_daily_outdated(society.at.unwrap_or(self.now), self.now),
		);
		if let Some(at) = society.at.filter(|at| !rules::is_over(*at, self.now)) {
			for presence in &society.present {
				if self.named.contains(&presence.faction) {
					let last = self.expands.entry(presence.faction).or_insert((at, false));
					*last = (*last).max((at, presence.expands()));
				}
			}
		}
		let chances = rules::of_factions(&society, &self.sides, self.now);
		self.add(chances, system);
	}

	async fn read_shell(
		&mut self,
		db: &mut PgConnection,
		shell: &Shell,
		time: Duration,
	) -> Result<Option<Part>> {
		let Some(found) = read::around(db, shell, &mut self.anchors, time).await? else {
			return Ok(None);
		};
		self.ahead.extend(found);
		let (inside, outside): (Vec<_>, Vec<_>) = std::mem::take(&mut self.ahead)
			.into_iter()
			.partition(|system| system.distance <= shell.outer);
		self.ahead = outside;
		if self.reads_powers {
			let cycle = cycle_start(self.now);
			for system in &inside {
				let at = system.powers.at;
				self.note(system.address, at, at.is_some_and(|at| at < cycle));
				let anchors = self.anchors.of(system.at);
				let chances = rules::of_powers(&system.powers, &anchors, &self.sides, self.now);
				self.add(chances, system);
			}
		}
		self.passed.extend(inside);
		// The rows are kept here, with more than what the walk needs to order them.
		Ok(Some(Part {
			rows: Vec::new(),
			reached: shell.outer,
		}))
	}
}

impl Reader for Finder<'_> {
	/// Few cells have anybody in them, so this is most of the inhabited space at once.
	fn most_cells(&self) -> f64 {
		2_000.0
	}

	fn read<'a>(
		&'a mut self,
		db: &'a mut PgConnection,
		shell: &'a Shell,
		time: Duration,
	) -> Read<'a> {
		Box::pin(self.read_shell(db, shell, time))
	}
}
