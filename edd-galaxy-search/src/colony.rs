//! Which systems would make a good colony.
//!
//! The search reads every system that can be claimed within the radius, gives it
//! [points] for four aspects, and ranks them by the weights of the request.
//! What is behind the points of the best is [read afterwards](details).
use crate::{
	Found, Near, SearchError, locate, measure,
	near::{Best, Part, Read, Reader, Shell, run, walk_shells},
	refuse, refuse_unless,
	resume::Ranked,
	system::Claim,
	terms::{codes, faction},
};
use anyhow::Result;
use edd_galaxy_model::vocabulary::{ALLEGIANCE, POWER};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, QueryBuilder, Row, postgres::PgRow};
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};

pub(crate) mod around;
mod details;
mod points;

use around::{Inhabited, Place, Surroundings};
use points::{Fact, Facts, round};

/// What a score is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aspect {
	Supplies,
	Room,
	Special,
	Location,
}

/// How much each score counts in the total, from 0 for not at all to 10, 5 if left out.
/// At least one must be above 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ColonyWeights {
	/// Worlds for its own steel, titanium and CMM Composite.
	pub supplies: u8,
	/// Many landable planets and moons to build on.
	pub room: u8,
	/// Earth-like and water worlds, life, pristine rings, black holes.
	pub special: u8,
	/// Near a home or supply system, inhabited neighbors and a supporting power.
	pub location: u8,
}
use ColonyWeights as Weights;

impl Default for ColonyWeights {
	fn default() -> Self {
		Self {
			supplies: 5,
			room: 5,
			special: 5,
			location: 5,
		}
	}
}

impl ColonyWeights {
	fn each(self) -> [(Aspect, f64); 4] {
		[
			(Aspect::Supplies, self.supplies.into()),
			(Aspect::Room, self.room.into()),
			(Aspect::Special, self.special.into()),
			(Aspect::Location, self.location.into()),
		]
	}
}

/// Something that a colony must have. What nobody has reported does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MustHave {
	/// A landable rocky world, for a surface port with a refinery economy.
	LandableRocky,
	/// A landable world with much metal, for extraction.
	LandableMetal,
	/// An Earth-like world.
	EarthLike,
	/// A water world.
	WaterWorld,
	/// A world that can be terraformed.
	Terraformable,
	/// A body with biological signals.
	Life,
	/// A body with rings where the reserves are pristine.
	PristineRings,
	/// A black hole or neutron star.
	BlackHoleOrNeutronStar,
	/// Every star, planet and moon that the game counts was scanned.
	FullScan,
}

/// What a system for a colony must be like, and what counts most.
///
/// It is always within 15 light-years of an inhabited one, without known inhabitants or
/// stations. Carriers, megaships and stations of an unknown type do not count.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ColonySearch {
	/// How much each score counts in the total.
	pub weights: ColonyWeights,
	/// Every one of these.
	pub must_have: Vec<MustHave>,
	/// Least number of landable planets and moons.
	pub min_landable: Option<u16>,
	/// The name or address of a home or supply system. The location score counts
	/// the distance to it, or to the start of the search if left out.
	pub home_system: Option<String>,
	/// A station with a System Colonisation contact in reach must belong to this
	/// minor faction.
	pub claim_faction: Option<String>,
	/// Allegiance of that same station, for example empire.
	pub claim_allegiance: Option<String>,
	/// This minor faction must control the system with that station, whoever owns
	/// the station.
	pub departure_faction: Option<String>,
	/// This power must control the system with that station.
	pub departure_power: Option<String>,
	/// Must be in reach of this power, so that it can acquire the system: within 20
	/// light-years of a Fortified system or 30 of a Stronghold.
	pub acquisition_power: Option<String>,
}

/// From where a claim must be possible, and which power must reach the system.
#[derive(Clone, Copy, Default)]
struct Politics {
	claim: Claim,
	faction: Option<i32>,
	power: Option<i16>,
	support: Option<i16>,
}

impl Politics {
	/// Whether the station from which to claim is named in some way. Without that an
	/// inhabited system is enough, because many contacts are not reported.
	fn needs_station(self) -> bool {
		self.claim.required() || self.faction.is_some() || self.power.is_some()
	}

	async fn new(db: &mut PgConnection, search: &ColonySearch) -> Result<Self> {
		let claim_faction = search.claim_faction.as_deref();
		let allegiance = search.claim_allegiance.as_slice();
		let power = search.departure_power.as_slice();
		let support = search.acquisition_power.as_slice();
		Ok(Self {
			claim: Claim {
				faction: faction_of(db, claim_faction).await?,
				allegiance: codes(db, &ALLEGIANCE, allegiance).await?.pop(),
			},
			faction: faction_of(db, search.departure_faction.as_deref()).await?,
			power: codes(db, &POWER, power).await?.pop(),
			support: codes(db, &POWER, support).await?.pop(),
		})
	}
}

async fn faction_of(db: &mut PgConnection, name: Option<&str>) -> Result<Option<i32>> {
	Ok(match name {
		Some(name) => Some(faction(db, name).await?),
		None => None,
	})
}

/// Finds the best systems to claim for a colony, the highest total first.
///
/// A system gets a score from 0 to 100 for each of four aspects, which are those of
/// [`ColonyWeights`]. The total is their mean, weighted as the request asks. Every aspect
/// goes by what players reported, so a low score can also mean that nobody scanned the
/// system.
///
/// # Which systems are offered
///
/// Every filter of [`ColonySearch`] must match, and besides these rules hold:
///
/// - An inhabited system is at most 15 light-years away, because a claim starts from one.
/// - No inhabitants are known. A system whose population nobody reported is offered with
///   a warning.
/// - No station is known except carriers and megaships. A station of an unknown type does
///   not exclude the system, because it can be a carrier that is gone. It gives a warning,
///   unless its name is one of a carrier.
///   [`SystemSearch::colonizable`](crate::SystemSearch::colonizable) is stricter there.
/// - A construction site excludes the system, because somebody has claimed it. If the
///   system was reported without inhabitants more than 35 days after the site, the claim
///   has probably ended, and the site only gives a warning.
///
/// # Rows
///
/// Each row is one system with `address`, `name`, `position_ly`, `distance_ly` and:
///
/// - `total` and `scores`: for each aspect the `score` and its `reasons`. A reason has a
///   `fact`, its `count` or `distance_ly`, and the `points` for it.
/// - `home_distance_ly`: from [`ColonySearch::home_system`], or else from the center
/// - `inhabited_within_15_ly`: how many inhabited systems are so near
/// - `nearest_inhabited`, `supply_hub` and `power_support`: the nearest inhabited system,
///   the nearest with at least a million people and a refinery, extraction or industrial
///   economy, and one from which a power reaches this system. Each has `address`, `name`,
///   `distance_ly` from this system, `population`, `economy`, `second_economy`,
///   `controlling_faction`, `power`, `power_state`, `power_at` and `factions_at`, or is
///   null if there is none within 30 light-years.
/// - `claim_station`: a station from which to claim, in the nearest system that has one.
///   Of several there, it is one with the largest pad. It has `id`, `name`, `faction`,
///   `allegiance`, `arrival_ls`, `docked_at`, `largest_pad`, `system` and `distance_ly`
///   from this system. Null means that nobody reported a System
///   Colonisation contact in reach. There can still be one.
/// - `warnings`: signs that the system may not be free. Each has a `kind`, which is
///   `unknown_station`, `construction_site`, `colonization_beacon` or
///   `unknown_population`, and can have a `name` and `seen_at`.
/// - `star_class`, `body_count` and `updated_at`
/// - `scan`: how completely the system was scanned. `state` is `none`, `unknown_total`,
///   `partial` or `complete`, beside the counts `reported_total`, `known` and `scanned`.
/// - `bodies`: the number of `stars`, `planets` and `landable` ones, and `kinds` with
///   `class`, `count` and `landable`
/// - `refinery_world`: the landable rocky body nearest to the arrival star, with
///   `body_id`, `name` and `arrival_ls`, or null
/// - `rings`: `body_id`, `ordinal`, `name`, `class`, `reserve` and `hotspots`, without
///   belts
/// - `port_economies`: each `economy` that a port could get from a body, and `bodies`, the
///   number of such bodies
///
/// If the time was up before all of this was read, a row has `details_missing`. What was
/// not read is then missing or null.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example for an
/// unknown faction or if all weights are 0, and [`SearchError::Execution`] if the database
/// fails.
pub async fn find_colonies(
	db: &mut PgConnection,
	search: &ColonySearch,
	near: &Near,
	time: Duration,
) -> Result<Found, SearchError> {
	find_colonies_with_execution(db, search, near, time, &mut crate::Execution::ordinary()).await
}

/// Like [`find_colonies`], and it can go on where an earlier search ended.
///
/// [`Checkpoint`](crate::Checkpoint) explains how. The filter and the area must be those
/// of the search that the checkpoint is from.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the checkpoint is from another area or the database
/// fails.
pub async fn find_colonies_with_execution(
	db: &mut PgConnection,
	search: &ColonySearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<Found, SearchError> {
	near.check()?;
	let weights = search.weights.each().map(|(_, weight)| weight);
	refuse_unless!(
		weights.iter().all(|weight| *weight <= 10.0) && weights.iter().any(|weight| *weight > 0.0),
		"the weights must be 0 to 10, and at least one of them above 0"
	);
	let start = Instant::now();
	let politics = Politics::new(db, search).await?;
	let home = match &search.home_system {
		Some(name) => {
			let place = locate(db, name).await?;
			let place = place.ok_or_else(|| refuse(format!("unknown system {name:?}")))?;
			Some(place.position_ly)
		}
		None => None,
	};
	let mut candidates = Candidates {
		search,
		home: home.unwrap_or(near.center),
		must_support: politics.support.is_some(),
		inhabited: Inhabited::new(politics),
		limit: near.limit,
		radius_ly: near.radius_ly,
		read: HashSet::new(),
		waiting: Vec::new(),
	};
	let walking = time.saturating_sub(start.elapsed()).mul_f64(0.85);
	let mut found =
		walk_shells(db, near, Best::Ranked, walking, execution, &mut candidates).await?;
	measure::finished(found.search_complete);
	let left = time.saturating_sub(start.elapsed());
	details::add(db, &mut found.rows, politics, left).await?;
	Ok(found)
}

/// The facts about the bodies of a system, each with the condition for a body `b`
/// that counts.
const BODIES: [(Fact, &str); 14] = [
	(Fact::LandableRocky, "b.landable AND b.class = 103"),
	(
		Fact::NearLandableRocky,
		"b.landable AND b.class = 103 AND b.arrival_ls <= 2000",
	),
	(Fact::LandableRockyIce, "b.landable AND b.class = 104"),
	(Fact::LandableMetal, "b.landable AND b.class IN (101, 102)"),
	(Fact::Landable, "b.landable"),
	(Fact::NearLandable, "b.landable AND b.arrival_ls <= 5000"),
	(Fact::Planets, "b.kind = 3"),
	(Fact::EarthLike, "b.class = 106"),
	(Fact::WaterWorlds, "b.class = 107"),
	(Fact::AmmoniaWorlds, "b.class = 108"),
	(Fact::Terraformable, "b.terraforming = 1"),
	(Fact::PristineRings, "b.kind = 3 AND b.reserve = 5"),
	(Fact::BlackHoles, "b.class IN (61, 62)"),
	(Fact::NeutronStars, "b.class = 60"),
];

/// Those about rings and signals, each with a statement for the system `s`.
const EXTRAS: [(Fact, &str); 3] = [
	(
		Fact::OreRings,
		"SELECT count(*) FROM galaxy.ring AS r WHERE r.system_address = s.address
			AND r.class IN (2, 3, 4)",
	),
	(
		Fact::Life,
		"SELECT count(DISTINCT g.body_id) FROM galaxy.body_signal AS g
			WHERE g.system_address = s.address AND g.ring = 0
			AND (g.signal = 1 OR g.signal BETWEEN 101 AND 199)",
	),
	(
		Fact::Hotspots,
		"SELECT coalesce(sum(g.count), 0)::bigint FROM galaxy.body_signal AS g
			WHERE g.system_address = s.address AND g.ring > 0",
	),
];

/// SQL for a system `s` without a station of its own.
///
/// One of an unknown type can be a carrier that is gone, so it does not count here.
/// Neither does a construction site if the system was reported without people more
/// than five weeks later: a claim ends if its first port is not done in four. The rows
/// [warn](details) of both.
const FREE: &str = "NOT EXISTS (SELECT FROM galaxy.station AS h
	WHERE h.system_address = s.address AND h.kind NOT IN (7, 8, 9)
	AND NOT coalesce((h.kind IN (15, 16) OR 10 = ANY(h.services)) AND s.population = 0
		AND s.society_at > h.updated_at + interval '35 days', false))";

/// Counts for each of these systems that is [`FREE`], by primary key: how many bodies
/// were scanned, and then the facts of [`BODIES`] and [`EXTRAS`].
fn counts(addresses: Vec<i64>) -> QueryBuilder<sqlx::Postgres> {
	let counts = std::iter::once(details::SCANNED)
		.chain(BODIES.map(|(_, condition)| condition))
		.map(|condition| format!("count(*) FILTER (WHERE {condition})"))
		.chain(EXTRAS.map(|(_, statement)| format!("({statement})")));
	let mut query = QueryBuilder::new(format!(
		"SELECT s.address, c.counts FROM galaxy.system AS s CROSS JOIN LATERAL (
			SELECT ARRAY[{}] AS counts FROM galaxy.body AS b WHERE b.system_address = s.address
		) AS c WHERE {FREE} AND s.address = ANY(",
		counts.collect::<Vec<_>>().join(", ")
	));
	query.push_bind(addresses).push(")");
	query
}

/// About how many systems are counted at once. If the time is up, what was counted
/// before stays.
const BATCH: usize = 500;

/// Where a batch ends that starts here. Systems at the same distance stay together,
/// because a walk goes on behind the distance that it reached.
fn batch_end(systems: &[(Candidate, Surroundings)], start: usize) -> usize {
	let distance = |at: usize| systems[at].0.distance;
	let mut end = (start + BATCH).min(systems.len());
	while end < systems.len() && distance(end).total_cmp(&distance(end - 1)).is_eq() {
		end += 1;
	}
	end
}

/// A system that nobody is known to live in.
struct Candidate {
	address: i64,
	at: [f64; 3],
	distance: f64,
	body_count: Option<i16>,
}

impl Candidate {
	fn read(row: &PgRow) -> Result<Self, sqlx::Error> {
		let at = |axis| row.try_get::<f32, _>(axis).map(f64::from);
		Ok(Self {
			address: row.try_get("address")?,
			at: [at("x")?, at("y")?, at("z")?],
			distance: row.try_get("distance")?,
			body_count: row.try_get("body_count")?,
		})
	}
}

struct Candidates<'a> {
	search: &'a ColonySearch,
	home: [f64; 3],
	must_support: bool,
	inhabited: Inhabited,
	limit: usize,
	radius_ly: f64,
	/// Map cells that were read. Most are in several shells, and one that was not in
	/// reach before can be later.
	read: HashSet<i32>,
	/// What was in those cells farther out than the walk has got, nearest first.
	waiting: Vec<Candidate>,
}

impl Reader for Candidates<'_> {
	/// One statement reads all systems in the new cells of a shell, and what an
	/// unfinished one has read is lost. In a dense place that is some thousand systems.
	fn most_cells(&self) -> f64 {
		64.0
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

impl Candidates<'_> {
	/// The cells of a shell that are in reach and not read yet, out to the radius.
	fn unread(&self, shell: &Shell) -> Option<Shell> {
		shell.in_cells(self.radius_ly, |cell| {
			self.inhabited.can_reach(*cell) && !self.read.contains(cell)
		})
	}

	/// Reads the systems in the cells of a shell that are not read yet. False if the
	/// time was up.
	async fn load(&mut self, db: &mut PgConnection, shell: &Shell, time: Duration) -> Result<bool> {
		let Some(unread) = self.unread(shell) else {
			return Ok(true);
		};
		let mut query = QueryBuilder::new("SELECT s.address, s.x, s.y, s.z, s.body_count, ");
		unread.distance(&mut query, "s");
		query.push(" AS distance FROM galaxy.system AS s WHERE ");
		unread.bound(&mut query, "s");
		query.push(" AND coalesce(s.population, 0) = 0");
		let Some(rows) = run(db, query, time).await? else {
			return Ok(false);
		};
		self.read.extend(unread.cells());
		for row in &rows {
			self.waiting.push(Candidate::read(row)?);
		}
		self.waiting
			.sort_by(|a, b| (a.distance.total_cmp(&b.distance)).then(a.address.cmp(&b.address)));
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
		if !self.inhabited.load(db, shell, time).await? || !self.load(db, shell, left()).await? {
			return Ok(None);
		}
		let inside = (self.waiting).partition_point(|system| system.distance <= shell.outer);
		let mut systems: Vec<_> = (self.waiting.drain(..inside))
			.map(|system| {
				let around = self.inhabited.around(system.at);
				(system, around)
			})
			.filter(|(_, around)| {
				around.has_departure && (!self.must_support || around.support.is_some())
			})
			.collect();
		let mut best: Vec<Ranking<'_>> = Vec::new();
		let mut done = 0;
		while done < systems.len() {
			let end = batch_end(&systems, done);
			let batch = &systems[done..end];
			let mut addresses: Vec<_> = batch.iter().map(|(system, _)| system.address).collect();
			// Neighbors on the disk.
			addresses.sort_unstable();
			let Some(rows) = run(db, counts(addresses), left()).await? else {
				break;
			};
			let mut known: HashMap<i64, Vec<i64>> = HashMap::with_capacity(rows.len());
			for row in &rows {
				known.insert(row.try_get("address")?, row.try_get("counts")?);
			}
			best.extend(batch.iter().filter_map(|(system, around)| {
				self.rank(system, around, known.get(&system.address)?)
			}));
			best.sort_by(|a, b| {
				(b.total.total_cmp(&a.total))
					.then(a.system.distance.total_cmp(&b.system.distance))
					.then(a.system.address.cmp(&b.system.address))
			});
			best.truncate(self.limit);
			done = end;
		}
		let rows = best.iter().map(Ranking::row).collect();
		let reached = if done == systems.len() {
			shell.outer
		} else if done == 0 {
			return Ok(None);
		} else {
			let reached = systems[done - 1].0.distance;
			let rest = systems.drain(done..).map(|(system, _)| system);
			self.waiting.splice(..0, rest);
			reached
		};
		Ok(Some(Part { rows, reached }))
	}

	/// The place of a system in the order, or nothing if it lacks what it must have.
	fn rank<'s>(
		&self,
		system: &'s Candidate,
		around: &'s Surroundings,
		counts: &[i64],
	) -> Option<Ranking<'s>> {
		let (&scanned, counts) = counts.split_first()?;
		let mut facts = Facts::default();
		let names = BODIES.iter().chain(&EXTRAS).map(|(fact, _)| *fact);
		#[expect(clippy::cast_precision_loss, reason = "counts of bodies are small")]
		for (fact, count) in names.zip(counts) {
			facts.set(fact, *count as f64);
		}
		let has_all = self.search.must_have.iter().all(|wanted| match wanted {
			MustHave::LandableRocky => facts.has(Fact::LandableRocky),
			MustHave::LandableMetal => facts.has(Fact::LandableMetal),
			MustHave::EarthLike => facts.has(Fact::EarthLike),
			MustHave::WaterWorld => facts.has(Fact::WaterWorlds),
			MustHave::Terraformable => facts.has(Fact::Terraformable),
			MustHave::Life => facts.has(Fact::Life),
			MustHave::PristineRings => facts.has(Fact::PristineRings),
			MustHave::BlackHoleOrNeutronStar => {
				facts.has(Fact::BlackHoles) || facts.has(Fact::NeutronStars)
			}
			MustHave::FullScan => system
				.body_count
				.is_some_and(|total| total > 0 && scanned >= i64::from(total)),
		});
		let least = self.search.min_landable.unwrap_or(0);
		if !has_all || (least > 0 && !facts.at_least(Fact::Landable, least.into())) {
			return None;
		}
		let home = (0..3)
			.map(|axis| (system.at[axis] - self.home[axis]).powi(2))
			.sum::<f64>()
			.sqrt();
		facts.set(Fact::Home, home);
		facts.set(Fact::Neighbors, around.neighbors.into());
		if let Some((distance, _)) = around.hub {
			facts.set(Fact::SupplyHub, distance);
		}
		if around.support.is_some() {
			facts.set(Fact::PowerSupport, 1.0);
		}
		Some(Ranking {
			total: facts.total(self.search.weights),
			system,
			around,
			home,
			facts,
		})
	}
}

/// A system with its place in the order.
struct Ranking<'s> {
	total: f64,
	system: &'s Candidate,
	around: &'s Surroundings,
	home: f64,
	facts: Facts,
}

impl Ranking<'_> {
	/// The row, in which [`details`] adds what is known about the places.
	fn row(&self) -> Ranked {
		let place = |place: Option<Place>| {
			place.map(|(distance, address)| {
				json!({"address": address.to_string(), "distance_ly": round(distance, 100.0)})
			})
		};
		let row = json!({
			"address": self.system.address.to_string(),
			"distance_ly": round(self.system.distance, 100.0),
			"home_distance_ly": round(self.home, 100.0),
			"total": round(self.total, 10.0),
			"scores": self.facts.scores(),
			"inhabited_within_15_ly": self.around.neighbors,
			"nearest_inhabited": place(self.around.nearest),
			"supply_hub": place(self.around.hub),
			"power_support": place(self.around.support),
		});
		Ranked {
			rank: self.total,
			distance_ly: self.system.distance,
			row,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn system(address: i64, distance: f64) -> (Candidate, Surroundings) {
		let system = Candidate {
			address,
			at: [distance, 0.0, 0.0],
			distance,
			body_count: None,
		};
		(system, Surroundings::default())
	}

	#[test]
	fn systems_at_the_same_distance_are_in_the_same_batch() {
		let distances = (0..BATCH + 20).map(|at| if at < BATCH - 5 { 1.0 } else { 2.0 });
		let systems: Vec<_> = (0..)
			.zip(distances)
			.map(|(id, at)| system(id, at))
			.collect();
		assert_eq!(batch_end(&systems, 0), systems.len());
		assert_eq!(batch_end(&systems[..BATCH], 0), BATCH);
		assert_eq!(batch_end(&systems[..3], 1), 3);
	}

	/// Thin shells share most of their cells, and reading those again would take more
	/// time than anything else.
	#[test]
	fn no_cell_is_read_twice() {
		let search = ColonySearch::default();
		let center = [3.0, -8.0, 20.0];
		let mut candidates = Candidates {
			search: &search,
			home: center,
			must_support: false,
			inhabited: Inhabited::everywhere(center, 300.0),
			limit: 10,
			radius_ly: 300.0,
			read: HashSet::new(),
			waiting: Vec::new(),
		};
		let whole = Shell::new(center, 0.0, 300.0);
		let mut read = Vec::new();
		let mut inner = 0.0;
		while inner < 300.0 {
			let shell = Shell::new(center, inner, inner + 4.0);
			if let Some(unread) = candidates.unread(&shell) {
				read.extend_from_slice(unread.cells());
				candidates.read.extend(unread.cells());
			}
			inner += 4.0;
		}
		read.sort_unstable();
		assert_eq!(read, whole.cells());
	}
}
