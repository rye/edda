//! Which systems would make a good colony.
//!
//! The search reads every system that can be claimed within the radius, gives it
//! [points](points) for four aspects, and ranks them by the weights of the request.
//! What is behind the points of the best is [read afterwards](details).
use crate::{
	Found, Near, locate, measure,
	near::{Best, Read, Reader, Shell, run, walk_shells},
	refuse,
	resume::Ranked,
	system::{Claim, UNCLAIMED},
	terms::{codes, faction},
};
use anyhow::{Result, ensure};
use edd_galaxy_model::vocabulary::{ALLEGIANCE, POWER};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, QueryBuilder, Row, postgres::PgRow};
use std::{
	collections::HashMap,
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

/// How much each score counts in the total, from 0 for not at all to 10. If left
/// out it is 5.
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
	EarthLike,
	WaterWorld,
	Terraformable,
	/// A body with biological signals.
	Life,
	PristineRings,
	/// A black hole or neutron star.
	BlackHoleOrNeutronStar,
	/// Every star, planet and moon that the game counts was scanned.
	FullScan,
}

/// What a colony must be like, and what counts most. A filter that is left out
/// accepts every uninhabited system without a station within 15 light-years of an
/// inhabited one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ColonySearch {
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
	/// This minor faction must control the system with that station.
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

/// Finds the best systems to claim, the highest total first.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_colonies(
	db: &mut PgConnection,
	search: &ColonySearch,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	near.check()?;
	let weights = search.weights.each().map(|(_, weight)| weight);
	ensure!(
		weights.iter().all(|weight| *weight <= 10.0) && weights.iter().any(|weight| *weight > 0.0),
		refuse("the weights must be 0 to 10, and at least one of them above 0")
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
	};
	let walking = time.saturating_sub(start.elapsed()).mul_f64(0.85);
	let mut found = walk_shells(db, near, Best::Ranked, walking, &mut candidates).await?;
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

/// Those about rings and signals, each with a statement for the system of `b`.
const EXTRAS: [(Fact, &str); 3] = [
	(
		Fact::OreRings,
		"SELECT count(*) FROM galaxy.ring AS r WHERE r.system_address = b.system_address
			AND r.class IN (2, 3, 4)",
	),
	(
		Fact::Life,
		"SELECT count(DISTINCT g.body_id) FROM galaxy.body_signal AS g
			WHERE g.system_address = b.system_address AND g.ring = 0
			AND (g.signal = 1 OR g.signal BETWEEN 101 AND 199)",
	),
	(
		Fact::Hotspots,
		"SELECT coalesce(sum(g.count), 0)::bigint FROM galaxy.body_signal AS g
			WHERE g.system_address = b.system_address AND g.ring > 0",
	),
];

/// Counts of a list of systems, by primary key: how many bodies were scanned, and
/// then the facts of [`BODIES`] and [`EXTRAS`]. A system without bodies has no row.
fn counts(addresses: Vec<i64>) -> QueryBuilder<sqlx::Postgres> {
	let counts = std::iter::once(details::SCANNED)
		.chain(BODIES.map(|(_, condition)| condition))
		.map(|condition| format!("count(*) FILTER (WHERE {condition})"))
		.chain(EXTRAS.map(|(_, statement)| format!("({statement})")));
	let mut query = QueryBuilder::new(format!(
		"SELECT b.system_address AS address, ARRAY[{}] AS counts
		FROM galaxy.body AS b WHERE b.system_address = ANY(",
		counts.collect::<Vec<_>>().join(", ")
	));
	query
		.push_bind(addresses)
		.push(") GROUP BY b.system_address");
	query
}

/// Systems whose bodies are read at once.
const BATCH: usize = 2_000;

/// A system that can be claimed.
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
}

impl Reader for Candidates<'_> {
	/// A dense shell of this size takes about a second.
	fn most_cells(&self) -> f64 {
		250.0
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
	async fn read_shell(
		&mut self,
		db: &mut PgConnection,
		shell: &Shell,
		time: Duration,
	) -> Result<Option<Vec<Ranked>>> {
		let start = Instant::now();
		let left = || time.saturating_sub(start.elapsed());
		if !self.inhabited.load(db, shell, time).await? {
			return Ok(None);
		}
		let Some(shell) = self.inhabited.within_reach(shell) else {
			return Ok(Some(Vec::new()));
		};
		let mut query = QueryBuilder::new("SELECT s.address, s.x, s.y, s.z, s.body_count, ");
		shell.distance(&mut query, "s");
		query.push(" AS distance FROM galaxy.system AS s WHERE ");
		shell.bound(&mut query, "s");
		query.push(" AND ").push(UNCLAIMED);
		let Some(rows) = run(db, query, left()).await? else {
			return Ok(None);
		};
		let mut systems = Vec::new();
		for row in &rows {
			let system = Candidate::read(row)?;
			let around = self.inhabited.around(system.at);
			if around.has_departure && (!self.must_support || around.support.is_some()) {
				systems.push((system, around));
			}
		}
		// Neighbors on the disk, and an order for systems with the same total.
		systems.sort_by_key(|(system, _)| system.address);
		let mut best: Vec<Ranking<'_>> = Vec::new();
		for batch in systems.chunks(BATCH) {
			let addresses = batch.iter().map(|(system, _)| system.address).collect();
			let Some(rows) = run(db, counts(addresses), left()).await? else {
				return Ok(None);
			};
			let mut known: HashMap<i64, Vec<i64>> = HashMap::with_capacity(rows.len());
			for row in &rows {
				known.insert(row.try_get("address")?, row.try_get("counts")?);
			}
			for (system, around) in batch {
				let counts = known
					.get(&system.address)
					.map_or(&[] as &[_], Vec::as_slice);
				best.extend(self.rank(system, around, counts));
			}
			best.sort_by(|a, b| {
				(b.total.total_cmp(&a.total))
					.then(a.system.distance.total_cmp(&b.system.distance))
					.then(a.system.address.cmp(&b.system.address))
			});
			best.truncate(self.limit);
		}
		Ok(Some(best.iter().map(Ranking::row).collect()))
	}

	/// The place of a system in the order, or nothing if it lacks what it must have.
	fn rank<'s>(
		&self,
		system: &'s Candidate,
		around: &'s Surroundings,
		counts: &[i64],
	) -> Option<Ranking<'s>> {
		// Nobody has scanned a system without counts.
		let (scanned, counts) = counts
			.split_first()
			.map_or((0, counts), |(&scanned, counts)| (scanned, counts));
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
		(self.total, self.system.distance, row)
	}
}
