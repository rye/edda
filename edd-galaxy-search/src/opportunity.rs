//! Where a player can help the powers and factions that they support, or hinder others.
//!
//! The request names who to support and who to oppose, and nothing here knows who asks.
//! [`rules`] says what a report means, and [`read`] gets the reports: those of named
//! factions by the systems that they are in, and those of powers and superpowers from
//! the inhabited systems around the start.
use crate::{
	Near,
	measure::{self, Stop, Strategy},
	near::{Best, MIN_SHELL_TIME, Part, Read, Reader, Shell, walk_shells},
	refuse,
	terms::{codes, faction},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, TimeDelta, Utc};
use edd_galaxy_model::vocabulary::{ALLEGIANCE, POWER};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use std::{
	collections::HashSet,
	time::{Duration, Instant},
};

mod answer;
mod read;
mod rules;

use read::{Anchors, System};
use rules::{Chance, Side, Sides, cycle_start};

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

/// Whom the player supports and whom they oppose.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct OpportunitySearch {
	pub support: Causes,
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
		ensure!(
			count > 0,
			refuse("name at least one power, minor faction or superpower to support or oppose")
		);
		ensure!(
			count <= MOST_CAUSES,
			refuse(format!("name at most {MOST_CAUSES} to support or oppose"))
		);
		let sides = Sides {
			support: side(db, &self.support).await?,
			oppose: side(db, &self.oppose).await?,
		};
		let (for_, against) = (&sides.support, &sides.oppose);
		let is_both = for_.powers.iter().any(|one| against.powers.contains(one))
			|| (for_.factions.iter()).any(|one| against.factions.contains(one))
			|| (for_.superpowers.iter()).any(|one| against.superpowers.contains(one));
		ensure!(
			!is_both,
			refuse("the same name can't be both supported and opposed")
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

async fn side(db: &mut PgConnection, causes: &Causes) -> Result<Side> {
	let superpowers = codes(db, &ALLEGIANCE, &causes.superpowers).await?;
	ensure!(
		superpowers.iter().all(|code| (1..=3).contains(code)),
		refuse("the superpowers are alliance, empire and federation")
	);
	let mut factions = Vec::with_capacity(causes.factions.len());
	for name in &causes.factions {
		factions.push(faction(db, name).await?);
	}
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
	/// Nothing is missing that is nearer than this, as far as somebody reported it.
	pub searched_radius_ly: f64,
	pub looked_at: LookedAt,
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

/// Powerplay counts what players did once a week.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PowerplayCycle {
	pub started_at: DateTime<Utc>,
	pub ends_at: DateTime<Utc>,
}

/// Finds what a player can do for those they support and against those they oppose, the
/// most urgent first.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if the
/// database fails.
pub async fn find_opportunities(
	db: &mut PgConnection,
	search: &OpportunitySearch,
	near: &Near,
	time: Duration,
) -> Result<Opportunities> {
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
) -> Result<Opportunities> {
	near.check()?;
	let start = Instant::now();
	let sides = search.sides(db).await?;
	let finding = time.mul_f64(0.85);
	let left = || finding.saturating_sub(start.elapsed());
	let mut finder = Finder::new(search, sides, near, now);
	let mut named = near.radius_ly;
	if finder.reads_named_factions() {
		named = finder.read_named_factions(db, near, left()).await?;
	}
	let mut searched = named;
	if finder.reads_powers || finder.reads_superpowers {
		let found = walk_shells(db, near, Best::Ranked, left(), &mut finder).await?;
		searched = searched.min(found.searched_radius_ly);
	}
	let is_complete = searched >= near.radius_ly;
	// Otherwise the walk has said why it ended.
	if named < near.radius_ly {
		measure::stopped(Stop::BudgetExhausted);
	}
	measure::finished(is_complete);
	let cycle = cycle_start(now);
	let best = finder.best_within(searched);
	Ok(Opportunities {
		looked_at: LookedAt {
			systems: finder.seen.len(),
			without_report: finder.without_report.len(),
			outdated: finder.outdated.len(),
		},
		rows: answer::rows(db, best, now, time.saturating_sub(start.elapsed())).await?,
		search_complete: is_complete,
		searched_radius_ly: searched,
		powerplay_cycle: PowerplayCycle {
			started_at: cycle,
			ends_at: cycle + TimeDelta::days(7),
		},
	})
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
	anchors: Anchors,
	/// Systems that were read for their reach before the walk came to them.
	ahead: Vec<System>,
	found: Vec<Ranked>,
	/// Those whose factions were compared. A named faction can be in a system that the
	/// walk reaches too.
	societies: HashSet<i64>,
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
			anchors: Anchors::new(reaching),
			ahead: Vec::new(),
			found: Vec::new(),
			societies: HashSet::new(),
			seen: HashSet::new(),
			without_report: HashSet::new(),
			outdated: HashSet::new(),
		}
	}

	fn reads_named_factions(&self) -> bool {
		!(self.sides.support.factions.is_empty() && self.sides.oppose.factions.is_empty())
			&& self.search.wants_any(&[
				Kind::Conflict,
				Kind::Control,
				Kind::Retreat,
				Kind::Expansion,
			])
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

	/// The best ones that are not farther than what was searched. The walk and the
	/// named factions can get to different distances.
	fn best_within(&mut self, radius: f64) -> Vec<Ranked> {
		let mut best = std::mem::take(&mut self.found);
		best.retain(|one| one.distance <= radius);
		best.sort_by(Ranked::order);
		best.truncate(self.limit);
		best
	}

	/// Compares the systems that the named factions are in, the nearest first. Answers
	/// the distance up to which none is missing.
	async fn read_named_factions(
		&mut self,
		db: &mut PgConnection,
		near: &Near,
		time: Duration,
	) -> Result<f64> {
		let start = Instant::now();
		// Something is left for a walk after this.
		let time = if self.reads_powers || self.reads_superpowers {
			time / 2
		} else {
			time
		};
		let left = || time.saturating_sub(start.elapsed());
		if left() < MIN_SHELL_TIME {
			return Ok(0.0);
		}
		measure::strategy(Strategy::WholeFirst);
		let factions = [&self.sides.support, &self.sides.oppose]
			.map(|side| side.factions.clone())
			.concat();
		let Some(systems) = read::with_factions(db, factions, near, left()).await? else {
			return Ok(0.0);
		};
		let mut done = 0.0;
		for batch in systems.chunks(BATCH) {
			if left() < MIN_SHELL_TIME || !self.compare_factions(db, batch, left()).await? {
				return Ok(done);
			}
			done = batch.last().map_or(done, |system| system.distance);
		}
		measure::stopped(Stop::WholeRadius);
		Ok(near.radius_ly)
	}

	/// Compares the factions of some systems. False if the time was up.
	async fn compare_factions(
		&mut self,
		db: &mut PgConnection,
		systems: &[System],
		time: Duration,
	) -> Result<bool> {
		let addresses = systems
			.iter()
			.map(|system| system.address)
			.filter(|address| !self.societies.contains(address))
			.collect();
		let Some(mut societies) = read::societies(db, addresses, time).await? else {
			return Ok(false);
		};
		for system in systems {
			if !self.societies.insert(system.address) {
				continue;
			}
			let mut society = societies.remove(&system.address).unwrap_or_default();
			society.at = system.factions_at;
			society.controller = system.controller;
			self.note(
				system.address,
				society.at.filter(|_| !society.present.is_empty()),
				rules::is_daily_outdated(society.at.unwrap_or(self.now), self.now),
			);
			let chances = rules::of_factions(&society, &self.sides, self.now);
			self.add(chances, system);
		}
		Ok(true)
	}

	async fn read_shell(
		&mut self,
		db: &mut PgConnection,
		shell: &Shell,
		time: Duration,
	) -> Result<Option<Part>> {
		let start = Instant::now();
		let left = || time.saturating_sub(start.elapsed());
		let Some(found) = read::around(db, shell, &mut self.anchors, left()).await? else {
			return Ok(None);
		};
		self.ahead.extend(found);
		let (mut inside, outside): (Vec<_>, Vec<_>) = std::mem::take(&mut self.ahead)
			.into_iter()
			.partition(|system| system.distance <= shell.outer);
		self.ahead = outside;
		// Neighbors on the disk.
		inside.sort_by_key(|system| system.address);
		if self.reads_superpowers {
			for batch in inside.chunks(BATCH) {
				if !self.compare_factions(db, batch, left()).await? {
					return Ok(None);
				}
			}
		}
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
