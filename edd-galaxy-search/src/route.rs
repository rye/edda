//! Routes for a ship through the systems of the catalog, with the fewest jumps that
//! the search finds.
//!
//! The catalog has only systems that somebody reported. So a route that is found can
//! be flown as far as positions go, but one that is not found says nothing about the
//! galaxy.
//!
//! A search reads the map cells near the straight line and looks for a route in them.
//! It reads more cells around those only while that can help.
use crate::{Place, Refused, SearchError, measure, near, refuse_unless};
use anyhow::{Context, Result, bail, ensure};
use atlas::{Atlas, Cell, Cells, Corridor, MOST_CELLS, Read};
use graph::{Deadline, ENDLESS, Graph, Path, Star, Task};
use serde::{Deserialize, Serialize, Serializer};
use sqlx::PgConnection;
use std::{
	collections::HashMap,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};

mod atlas;
mod graph;
#[cfg(test)]
mod tests;

/// The longest straight line of one leg in light-years.
pub const MOST_LEG_LY: f64 = 5_000.0;
/// The most stops that several legs or a table of jumps can have.
pub const MOST_ROUTE_STOPS: usize = 64;
/// The most jumps that a leg may need at least.
const MOST_JUMPS: usize = 300;
/// About the most systems to hold at once. A table looks at all of them once for each
/// stop, so it has fewer.
const MOST_SYSTEMS: usize = 300_000;
const MOST_SYSTEMS_OF_TABLE: usize = 120_000;
/// How many systems of a map cell are read first at least. More of them hardly ever save
/// a long jump, except with boosts, because those need rare stars.
const DEPTH: usize = 96;
const DEPTH_WITH_BOOSTS: usize = 256;
const DEPTH_OF_TABLE: usize = 48;
/// How many systems should be within one jump, for which short jumps need more of a cell.
const CHOICES: f64 = 200.0;
/// So much is read for a table first, between the stops that are near each other. Their
/// numbers are there then, also if there is not enough time to count with more.
const FIRST_SYSTEMS_OF_TABLE: usize = 50_000;
const FIRST_CELLS_OF_TABLE: usize = 10_000;
/// So few systems are read at once, so looking for a better route is not a burden.
const FEW_SYSTEMS: usize = 20_000;
/// The radius of the first corridor, and how fast it grows.
const FIRST_REACH: f64 = 40.0;
const GROWTH: f64 = 1.6;
/// What is left out of the reach around the cells that are read as a whole.
const PADDING: f64 = 28.0;

/// How the ship jumps, and where it may stop.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RouteRules {
	/// The farthest that the ship jumps, in light-years, 1 to 500. It gets shorter with
	/// more fuel and cargo, so give the range with a full tank and the cargo aboard.
	pub jump_range_ly: f64,
	/// The range of the first jump, if it differs.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub first_jump_range_ly: Option<f64>,
	/// Stop at a star that gives fuel at least once in so many jumps, 1 to 100. The
	/// tank is full at the start. If left out, fuel does not matter.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub scoopable_every: Option<u8>,
	/// Stop at a neutron star or white dwarf only to use a boost that is allowed. The
	/// start and the end may be one.
	#[serde(default)]
	pub avoid_remnants: bool,
	/// Jump four times as far from neutron stars. Each boost damages the drive.
	#[serde(default)]
	pub neutron_boost: bool,
	/// Jump one and a half times as far from white dwarfs, which is dangerous.
	#[serde(default)]
	pub white_dwarf_boost: bool,
}

impl RouteRules {
	/// Rules for a ship with this range and no other wishes.
	#[must_use]
	pub fn new(jump_range_ly: f64) -> Self {
		Self {
			jump_range_ly,
			first_jump_range_ly: None,
			scoopable_every: None,
			avoid_remnants: false,
			neutron_boost: false,
			white_dwarf_boost: false,
		}
	}

	pub(crate) fn check(&self) -> Result<(), Refused> {
		refuse_unless!(
			(1.0..=500.0).contains(&self.jump_range_ly),
			"jump_range_ly must be 1 to 500 light-years"
		);
		refuse_unless!(
			self.first_jump_range_ly
				.is_none_or(|range| (1.0..=500.0).contains(&range)),
			"first_jump_range_ly must be 1 to 500 light-years"
		);
		refuse_unless!(
			self.scoopable_every
				.is_none_or(|jumps| (1..=100).contains(&jumps)),
			"scoopable_every must be 1 to 100 jumps"
		);
		Ok(())
	}

	fn tank(&self) -> u8 {
		self.scoopable_every.unwrap_or(ENDLESS)
	}

	fn has_boosts(&self) -> bool {
		self.neutron_boost || self.white_dwarf_boost
	}

	/// Whether each route can be flown in the other direction as well.
	fn is_same_back(&self) -> bool {
		self.scoopable_every.is_none() && !self.has_boosts()
	}

	/// How many systems of each of some cells to read first. A short jump needs more of
	/// them to choose from.
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "ranges are bounded"
	)]
	fn depth(&self, least: usize, most_systems: usize, cells: usize) -> usize {
		let around = 4.0 / 3.0 * std::f64::consts::PI * self.jump_range_ly.powi(3);
		let enough = (CHOICES * near::CELL.powi(3) / around).ceil() as usize;
		// The rest is for a second look or a wider one.
		enough.min(most_systems / 3 / cells.max(1)).max(least)
	}

	/// The longest jump from any star.
	fn longest(&self) -> f64 {
		let boost = if self.neutron_boost {
			4.0
		} else if self.white_dwarf_boost {
			1.5
		} else {
			1.0
		};
		self.jump_range_ly * boost
	}
}

/// A request for one route, as clients send it.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RouteSearch {
	/// The name or address of the system to start from. Without it, the last confirmed
	/// place of the commander.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub from_system: Option<String>,
	/// The name or address of the system to go to.
	pub to_system: String,
	/// How the ship jumps, and where it may stop.
	pub rules: RouteRules,
}

/// How a search for a route ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteStatus {
	/// There is a route.
	Found,
	/// No route goes through the systems that were read. The search read all reported
	/// systems within `corridor_ly` of the straight line, except in crowded cells. A route
	/// through other systems can still exist.
	NotFoundInCorridor,
	/// The time was up before there was one.
	OutOfTime,
	/// There were too many systems or map cells to read before there was one.
	ReadLimit,
}

/// One of the two ends of a route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteEnd {
	/// The system where the route begins.
	Start,
	/// The system where the route ends.
	End,
}

/// How a search for a route ended.
///
/// No route in the catalog does not mean that there is none in the galaxy, because the
/// catalog has only systems that somebody reported.
///
/// ```
/// use edd_galaxy_search::Route;
/// /// Whether the search was cut short before it found a route.
/// fn was_interrupted(result: &Route) -> bool {
///     match result {
///         Route::Found(_) | Route::NotFoundInCorridor(_) => false,
///         Route::OutOfTime(_) | Route::ReadLimit(_) => true,
///     }
/// }
/// ```
///
/// A route cannot be in a result without one:
///
/// ```compile_fail
/// use edd_galaxy_search::{FoundRoute, Route};
/// fn wrong(found: FoundRoute) -> Route {
///     Route::OutOfTime(found)
/// }
/// ```
///
/// As JSON it is one flat object with `status`, `stops` and the other facts. Without a
/// route, `stops` is empty, `is_fewest` is false, and the other facts about a route are
/// null.
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
	/// A route through reported systems.
	Found(FoundRoute),
	/// No route through the systems that were read, see
	/// [`RouteStatus::NotFoundInCorridor`].
	NotFoundInCorridor(FailedRoute),
	/// The time was up before there was a route.
	OutOfTime(FailedRoute),
	/// There were too many systems or map cells to read before there was a route.
	ReadLimit(FailedRoute),
}

/// The stops of a route in their order, from the first system to the last.
///
/// There is at least one stop. A route from a system to itself has one stop and no jumps.
/// Only the search makes itineraries, so the numbers fit the stops.
///
/// ```compile_fail
/// use edd_galaxy_search::Itinerary;
/// let empty = Itinerary { stops: vec![], distance_ly: 0.0 };
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Itinerary {
	stops: Vec<RouteStop>,
	// The graph accumulated this value in its search order. Preserve it rather
	// than introducing a second floating-point sum at the wire boundary.
	distance_ly: f64,
}

impl Itinerary {
	/// The stops with both ends.
	#[must_use]
	pub fn stops(&self) -> &[RouteStop] {
		&self.stops
	}

	/// The stops with both ends, taken out of the itinerary.
	#[must_use]
	pub fn into_stops(self) -> Vec<RouteStop> {
		self.stops
	}

	/// How many jumps there are, one fewer than stops.
	#[must_use]
	pub fn jumps(&self) -> usize {
		self.stops.len() - 1
	}

	/// The lengths of all jumps added up, in light-years.
	#[must_use]
	pub fn distance_ly(&self) -> f64 {
		self.distance_ly
	}
}

/// A route through reported systems. There can be a better one, see
/// [`FoundRoute::is_fewest`].
#[derive(Clone, Debug, PartialEq)]
pub struct FoundRoute {
	/// The stops.
	pub itinerary: Itinerary,
	/// Whether no route through reported systems can have fewer jumps. If false, nobody
	/// knows.
	pub is_fewest: bool,
	/// Jumps since the ship was last at a star that gives fuel, counted at the end of the
	/// route. `None` if the rules do not ask for such stars.
	pub jumps_since_fuel: Option<u8>,
	/// What the search looked at.
	pub evidence: RouteEvidence,
}

/// What is known when no route was found.
#[derive(Clone, Debug, PartialEq)]
pub struct FailedRoute {
	/// The end from which the ship cannot get away: every reported system that it can
	/// reach from there was looked at, and the other end is not among them. `None` if
	/// that is not known.
	pub cut_off: Option<RouteEnd>,
	/// How close to the end ships can get, if that is known.
	pub nearest_reached: Option<NearestReached>,
	/// What the search looked at.
	pub evidence: RouteEvidence,
}

/// What a search for a route looked at, whether it found one or not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteEvidence {
	/// The distance between the two systems in light-years.
	pub straight_line_ly: f64,
	/// No route can have fewer jumps than this, because of the straight line alone.
	pub fewest_possible_jumps: usize,
	/// How much of the catalog the search has seen.
	pub searched: Searched,
}

impl Route {
	/// The result as one word.
	#[must_use]
	pub fn status(&self) -> RouteStatus {
		match self {
			Self::Found(_) => RouteStatus::Found,
			Self::NotFoundInCorridor(_) => RouteStatus::NotFoundInCorridor,
			Self::OutOfTime(_) => RouteStatus::OutOfTime,
			Self::ReadLimit(_) => RouteStatus::ReadLimit,
		}
	}

	/// The route, if there is one.
	#[must_use]
	pub fn found(&self) -> Option<&FoundRoute> {
		match self {
			Self::Found(found) => Some(found),
			Self::NotFoundInCorridor(_) | Self::OutOfTime(_) | Self::ReadLimit(_) => None,
		}
	}

	/// What is known without a route. `None` if there is one.
	#[must_use]
	pub fn failure(&self) -> Option<&FailedRoute> {
		match self {
			Self::Found(_) => None,
			Self::NotFoundInCorridor(failed)
			| Self::OutOfTime(failed)
			| Self::ReadLimit(failed) => Some(failed),
		}
	}

	/// What the search looked at.
	#[must_use]
	pub fn evidence(&self) -> &RouteEvidence {
		match self {
			Self::Found(found) => &found.evidence,
			Self::NotFoundInCorridor(failed)
			| Self::OutOfTime(failed)
			| Self::ReadLimit(failed) => &failed.evidence,
		}
	}
}

/// The established flat HTTP/MCP response, for serialization only. Domain
/// callers use the outcome variants instead of independent nullable fields.
#[derive(Serialize)]
struct RouteWire<'a> {
	status: RouteStatus,
	stops: &'a [RouteStop],
	jumps: Option<usize>,
	distance_ly: Option<f64>,
	straight_line_ly: f64,
	fewest_possible_jumps: usize,
	is_fewest: bool,
	jumps_since_fuel: Option<u8>,
	cut_off: Option<RouteEnd>,
	nearest_reached: Option<&'a NearestReached>,
	searched: Searched,
}

impl Serialize for Route {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let evidence = self.evidence();
		let found = self.found();
		let failed = self.failure();
		RouteWire {
			status: self.status(),
			stops: found.map_or(&[], |found| found.itinerary.stops()),
			jumps: found.map(|found| found.itinerary.jumps()),
			distance_ly: found.map(|found| found.itinerary.distance_ly()),
			straight_line_ly: evidence.straight_line_ly,
			fewest_possible_jumps: evidence.fewest_possible_jumps,
			is_fewest: found.is_some_and(|found| found.is_fewest),
			jumps_since_fuel: found.and_then(|found| found.jumps_since_fuel),
			cut_off: failed.and_then(|failed| failed.cut_off),
			nearest_reached: failed.and_then(|failed| failed.nearest_reached.as_ref()),
			searched: evidence.searched,
		}
		.serialize(serializer)
	}
}

/// A stop of a route. What nobody reported is null.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RouteStop {
	/// The address of the system, as a decimal string.
	pub address: String,
	/// The name of the system.
	pub name: Option<String>,
	/// Light-years from Sol as `[x, y, z]`.
	pub position_ly: [f64; 3],
	/// The class of the star at which ships arrive.
	pub star_class: Option<String>,
	/// Whether ships can scoop fuel at that star.
	pub scoopable: Option<bool>,
	/// The length of the jump to here. Null at the start.
	pub jump_ly: Option<f64>,
	/// How many times the range was needed for that jump: 4 from a neutron star, 1.5
	/// from a white dwarf. Null without a boost.
	pub boost: Option<f64>,
	/// When somebody last reported anything from there. Null for most systems that are
	/// known only from plotted routes.
	pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The system nearest to the end of a leg that the ship can get to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NearestReached {
	/// That system.
	pub system: RouteStop,
	/// Jumps from the start of the leg to there.
	pub jumps: usize,
	/// From there to the end in a straight line.
	pub left_ly: f64,
}

/// How much of the catalog a search has seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Searched {
	/// Every map cell within so many light-years of the straight line was read. For a
	/// table, of the lines between the stops that still had no number then.
	pub corridor_ly: f64,
	/// Systems that were read for the whole request so far, counted again if they were
	/// read again.
	pub systems: usize,
	/// Map cells there with so many systems that only a part of them was read. A route
	/// can go through the others.
	pub crowded_cells: usize,
}

/// A route through several systems, one leg after the other.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RouteLegs {
	/// The route of each leg. They end with the first that was not found.
	pub legs: Vec<Route>,
	/// Whether every leg was found.
	pub is_complete: bool,
}

/// How many jumps some stops are apart.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JumpTable {
	/// `jumps[from][to]`, in the order of the stops. There is a route with so many
	/// jumps, and perhaps one with fewer. Null means that none was found. If a limit
	/// ends the search, those between stops that are near each other are there first.
	pub jumps: Vec<Vec<Option<u16>>>,
	/// [`RouteStatus::Found`] if no number is missing.
	pub status: RouteStatus,
	/// How much of the catalog the search has seen.
	pub searched: Searched,
}

/// Looks for the route with the fewest jumps between two systems, and of several the
/// shortest.
///
/// It goes only through systems of the catalog. It reads those near the straight line
/// first, and others farther from it while time is left and that can help. There can still
/// be a better route, and [`FoundRoute::is_fewest`] says whether that is ruled out. A good
/// value for `time` is [`DEFAULT_TIME`](crate::DEFAULT_TIME).
///
/// A line longer than [`MOST_LEG_LY`] is refused, and so is one that needs more than 300
/// jumps even if it were straight. For a longer way, use [`plot_legs`] with stops
/// between.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense or goes too far, and
/// [`SearchError::Execution`] if the database fails.
pub async fn plot_route(
	db: &mut PgConnection,
	from: Place,
	to: Place,
	rules: &RouteRules,
	time: Duration,
) -> Result<Route, SearchError> {
	let mut found = plot_legs(db, &[from, to], rules, time).await?;
	Ok(found.legs.remove(0))
}

/// Looks for a route through some systems in the order in which they are given, 2 to 64.
///
/// The tank goes on from leg to leg, and the legs share what was read and the time. Each
/// leg has the fewest jumps that the search finds. With `scoopable_every`, another way
/// there could make a later leg shorter.
///
/// # Errors
/// As [`plot_route`].
pub async fn plot_legs(
	db: &mut PgConnection,
	stops: &[Place],
	rules: &RouteRules,
	time: Duration,
) -> Result<RouteLegs, SearchError> {
	let atlas = Atlas::new(MOST_SYSTEMS, true);
	let (mut plotter, stops) = Plotter::new(db, stops, rules, atlas, time).await?;
	let legs: Vec<Leg> = stops
		.windows(2)
		.enumerate()
		.map(|(number, leg)| Leg {
			from: leg[0],
			to: leg[1],
			used: 0,
			first_range: rules
				.first_jump_range_ly
				.filter(|_| number == 0)
				.unwrap_or(rules.jump_range_ly),
			goes_on: number + 2 < stops.len(),
		})
		.collect();
	for leg in &legs {
		leg.check(rules)?;
	}
	let mut plots = Vec::new();
	let mut used = 0;
	for (rest, mut leg) in (1..=u32::try_from(legs.len()).context("the legs")?)
		.rev()
		.zip(legs)
	{
		leg.used = used;
		// This is for a better route than the first, so that every leg gets the same.
		// Without a route the trip ends, so there is nothing to save.
		let share = plotter.left() / rest;
		let plot = plotter.plot(&leg, share).await?;
		let end = plot.path.as_ref().map(|path| path.used);
		plots.push((leg, plot));
		let Some(end) = end else {
			break;
		};
		used = end;
	}
	let addresses = plots.iter().flat_map(|(_, plot)| {
		let path = plot.path.iter().flat_map(|path| &path.stars);
		path.chain(plot.nearest.iter().map(|(star, _)| star))
			.map(|star| star.address)
	});
	let facts = read_facts(db, addresses.collect()).await?;
	let legs: Vec<Route> = plots
		.into_iter()
		.map(|(leg, plot)| plot.answer(&leg, rules, &facts))
		.collect::<Result<_>>()?;
	Ok(RouteLegs {
		is_complete: legs.len() == stops.len() - 1
			&& legs.iter().all(|leg| matches!(leg, Route::Found(_))),
		legs,
	})
}

/// Counts the jumps between each two of some systems, 2 to 64. Every count is for a
/// ship that begins with a full tank, and `first_jump_range_ly` is not used.
///
/// # Errors
/// As [`plot_route`]. No two of the systems may be farther apart than [`MOST_LEG_LY`].
pub async fn count_jumps(
	db: &mut PgConnection,
	stops: &[Place],
	rules: &RouteRules,
	time: Duration,
) -> Result<JumpTable, SearchError> {
	let atlas = Atlas::new(FIRST_SYSTEMS_OF_TABLE, false);
	let (mut plotter, stops) = Plotter::new(db, stops, rules, atlas, time).await?;
	Ok(plotter.count(&stops).await?)
}

/// The facts about a stop that only the answer needs.
struct Facts {
	name: Option<String>,
	star_class: Option<String>,
	updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn read_facts(db: &mut PgConnection, addresses: Vec<i64>) -> Result<HashMap<i64, Facts>> {
	let _measured = measure::statement();
	let rows: Vec<(i64, Option<String>, Option<String>, Option<_>)> =
		sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT s.address, galaxy.system_name(s.address, s.region, s.name), {}, s.updated_at
			FROM galaxy.system AS s WHERE s.address = ANY($1)",
			crate::terms::name_of(&edd_galaxy_model::vocabulary::BODY_CLASS, "s.star_class"),
		)))
		.bind(addresses)
		.fetch_all(db)
		.await?;
	Ok(rows
		.into_iter()
		.map(|(address, name, star_class, updated_at)| {
			(
				address,
				Facts {
					name,
					star_class,
					updated_at,
				},
			)
		})
		.collect())
}

/// What a leg asks for.
struct Leg {
	from: Star,
	to: Star,
	used: u8,
	first_range: f64,
	goes_on: bool,
}

impl Leg {
	fn straight(&self) -> f64 {
		self.from.distance(&self.to)
	}

	fn check(&self, rules: &RouteRules) -> Result<(), Refused> {
		let straight = self.straight();
		refuse_unless!(
			straight <= MOST_LEG_LY,
			"the systems are {straight:.0} light-years apart, and a route can go \
				{MOST_LEG_LY:.0}: choose a system on the way and plot the route in parts"
		);
		let fewest = self.fewest(rules);
		refuse_unless!(
			fewest <= MOST_JUMPS,
			"the route takes at least {fewest} jumps, and can have {MOST_JUMPS}: choose a \
				system on the way and plot the route in parts"
		);
		Ok(())
	}

	/// How far some jumps go at most.
	fn reach(&self, rules: &RouteRules, jumps: usize) -> f64 {
		let more = u32::try_from(jumps.saturating_sub(1)).unwrap_or(u32::MAX);
		self.first_range * self.from.boost(rules) + f64::from(more) * rules.longest()
	}

	/// The fewest jumps that the straight line allows.
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "legs and ranges are bounded"
	)]
	fn fewest(&self, rules: &RouteRules) -> usize {
		if self.from.address == self.to.address {
			return 0;
		}
		let rest = self.straight() - self.reach(rules, 1);
		if rest <= 0.0 {
			1
		} else {
			// A tiny part of a light-year is only rounding.
			1 + (rest / rules.longest() - 1e-9).ceil().max(1.0) as usize
		}
	}

	/// The route of a leg that has nothing on its way, if the tank allows it.
	fn direct(&self, rules: &RouteRules) -> Option<Path> {
		let stars = match self.fewest(rules) {
			0 => vec![self.from],
			1 => vec![self.from, self.to],
			_ => return None,
		};
		let tank = rules.tank();
		let path = Path::direct(stars, self.used, tank);
		(path.used < tank || (path.used == tank && !self.goes_on)).then_some(path)
	}

	/// Orders cells by their distance from the start.
	fn far_from_start(&self, cell: &Cell) -> i64 {
		let from = atlas::cell_of(&self.from);
		(0..3)
			.map(|axis| i64::from(cell[axis] - from[axis]).pow(2))
			.sum()
	}

	/// How far from the straight line a route with so many jumps can go.
	fn widest(&self, rules: &RouteRules, jumps: usize) -> f64 {
		let reach = self.reach(rules, jumps);
		(reach.powi(2) - self.straight().powi(2)).max(0.0).sqrt() / 2.0
	}

	fn corridor(&self, radius: f64) -> Corridor {
		Corridor {
			from: self.from.at.map(f64::from),
			to: self.to.at.map(f64::from),
			radius,
		}
	}
}

/// What was found for a leg.
struct Plot {
	status: RouteStatus,
	path: Option<Path>,
	is_fewest: bool,
	cut_off: Option<RouteEnd>,
	nearest: Option<(Star, usize)>,
	searched: Searched,
}

/// What a look can see.
struct Seen {
	corridor: Corridor,
	/// Those of the corridor, as far as they were read.
	cells: Vec<Cell>,
	/// Whether every system of the corridor was read.
	is_whole: bool,
}

/// What one look at the systems of a corridor gave.
struct Look {
	path: Option<Path>,
	is_late: bool,
	cut_off: Option<RouteEnd>,
	nearest: Option<(Star, usize)>,
}

/// Tells the threads that search for a request when it ends, also if the caller left.
struct Asked(Arc<AtomicBool>);

impl Drop for Asked {
	fn drop(&mut self) {
		self.0.store(true, Ordering::Relaxed);
	}
}

struct Plotter<'a> {
	db: &'a mut PgConnection,
	rules: &'a RouteRules,
	atlas: Atlas,
	end: Instant,
	asked: Asked,
}

impl<'a> Plotter<'a> {
	/// Checks the request, and reads what the catalog has about the stops.
	async fn new(
		db: &'a mut PgConnection,
		stops: &[Place],
		rules: &'a RouteRules,
		atlas: Atlas,
		time: Duration,
	) -> Result<(Self, Vec<Star>)> {
		// The names of the stops are read after the search.
		let end = Instant::now() + time.mul_f64(0.9);
		rules.check()?;
		refuse_unless!(
			(2..=MOST_ROUTE_STOPS).contains(&stops.len()),
			"give 2 to {MOST_ROUTE_STOPS} stops"
		);
		let measured = measure::statement();
		let addresses: Vec<i64> = stops.iter().map(|stop| stop.address.to_i64()).collect();
		let classes: HashMap<i64, i16> = sqlx::query_as(
			"SELECT address, star_class FROM galaxy.system
			WHERE address = ANY($1) AND star_class IS NOT NULL",
		)
		.bind(addresses)
		.fetch_all(&mut *db)
		.await?
		.into_iter()
		.collect();
		drop(measured);
		#[expect(
			clippy::cast_possible_truncation,
			reason = "positions are 32 bits in the game and the table"
		)]
		let stops: Vec<Star> = stops
			.iter()
			.map(|stop| Star {
				address: stop.address.to_i64(),
				at: stop.position_ly.map(|at| at as f32),
				class: classes
					.get(&stop.address.to_i64())
					.copied()
					.unwrap_or_default(),
			})
			.collect();
		Ok((
			Self {
				db,
				rules,
				atlas,
				end,
				asked: Asked(Arc::default()),
			},
			stops,
		))
	}

	fn left(&self) -> Duration {
		self.end.saturating_duration_since(Instant::now())
	}

	fn deadline(&self, end: Instant) -> Deadline {
		Deadline {
			end,
			is_given_up: Arc::clone(&self.asked.0),
		}
	}

	/// Runs something long with the atlas on a thread where nobody else waits.
	async fn work<T: Send + 'static>(
		&mut self,
		work: impl FnOnce(&Atlas) -> T + Send + 'static,
	) -> Result<T> {
		let atlas = std::mem::replace(&mut self.atlas, Atlas::new(0, false));
		let task = tokio::task::spawn_blocking(move || {
			let done = work(&atlas);
			(atlas, done)
		});
		let (atlas, done) = task.await?;
		self.atlas = atlas;
		Ok(done)
	}

	/// Looks for the route of a leg. It has a share of the time to make a route better,
	/// and all that is left to find one.
	async fn plot(&mut self, leg: &Leg, share: Duration) -> Result<Plot> {
		let start = Instant::now();
		let (straight, fewest) = (leg.straight(), leg.fewest(self.rules));
		let mut plot = Plot::direct(leg, self.rules);
		plot.searched.systems = self.atlas.read;
		if plot.path.is_some() {
			return Ok(plot);
		}
		// Beyond this the space between two places is not a way from one to the other.
		let widest = straight.max(4.0 * self.rules.longest()).min(1_000.0);
		let mut reach = FIRST_REACH;
		let mut depth = None;
		let mut is_deeper = false;
		loop {
			let radius = (reach - PADDING).min(widest);
			let corridor = leg.corridor(radius);
			let has_route = plot.path.is_some();
			let mut cells = Cells::default();
			if !cells.add(&corridor, MOST_CELLS) {
				if !has_route {
					plot.status = RouteStatus::ReadLimit;
				}
				break;
			}
			let mut cells = cells.list;
			// If not all of it can be read, then what is near the start.
			cells.sort_by_cached_key(|cell| leg.far_from_start(cell));
			let least = if self.rules.has_boosts() {
				DEPTH_WITH_BOOSTS
			} else {
				DEPTH
			};
			let now =
				*depth.get_or_insert_with(|| self.rules.depth(least, MOST_SYSTEMS, cells.len()));
			// A route is there already, so finding a better one gets less of the time.
			let end = if has_route {
				start + share / 2
			} else {
				self.end
			};
			let left = end.saturating_duration_since(Instant::now());
			// The rest is for looking at it.
			let end_of_read = Instant::now() + left.mul_f64(0.8);
			let read = self
				.atlas
				.read(self.db, &cells, now, has_route, end_of_read)
				.await?;
			if has_route && read != Read::Done {
				break;
			}
			let crowded = self.atlas.crowded(&cells);
			let is_whole = read == Read::Done && crowded == 0;
			let most_jumps = plot.path.as_ref().map(|path| path.jumps() - 1);
			let seen = Seen {
				corridor,
				cells,
				is_whole,
			};
			let (look, cells) = self.look(leg, seen, most_jumps, end).await?;
			if read == Read::Done {
				plot.searched.corridor_ly = radius;
			}
			plot.searched.crowded_cells = crowded;
			let (is_better, is_late) = (look.path.is_some(), look.is_late);
			plot.take(look, read);
			if let Some(path) = &plot.path {
				// A better route would have been in what was read, and was looked for.
				let is_all = is_whole
					&& (is_better || !is_late)
					&& radius >= leg.widest(self.rules, path.jumps() - 1);
				plot.is_fewest = path.jumps() <= fewest || is_all;
				// More width seldom helps a route that is nearly straight, or one that
				// the last step did not make better. After more of the crowded cells did
				// not help, more width still can.
				let is_good = (!is_better && !is_deeper)
					|| (!self.rules.has_boosts() && path.jumps() * 20 <= fewest * 21);
				let took = start.elapsed();
				let is_costly = self.atlas.read > FEW_SYSTEMS || took > share / 4;
				if plot.is_fewest || (is_good && is_costly) || took > share / 2 {
					break;
				}
			}
			if is_late || read != Read::Done || plot.cut_off.is_some() {
				break;
			}
			// First the rest of the crowded cells, because they are on the way.
			let is_in_vain = is_deeper && !is_better && plot.path.is_some();
			let deeper = self.atlas.deeper(&cells, now).filter(|_| !is_in_vain);
			is_deeper = deeper.is_some();
			if is_deeper {
				depth = deeper;
			} else if radius < widest {
				reach *= GROWTH;
			} else {
				break;
			}
		}
		plot.searched.systems = self.atlas.read;
		Ok(plot)
	}

	/// Looks for a route through the systems of a corridor that were read.
	async fn look(
		&mut self,
		leg: &Leg,
		seen: Seen,
		most_jumps: Option<usize>,
		end: Instant,
	) -> Result<(Look, Vec<Cell>)> {
		let rules = self.rules.clone();
		let task = Task {
			from: 0,
			wanted: 1..2,
			tank: rules.tank(),
			used: leg.used,
			goes_on: leg.goes_on,
			first_range: leg.first_range,
			most_jumps: most_jumps
				.and_then(|jumps| u16::try_from(jumps).ok())
				.unwrap_or(u16::MAX),
			deadline: self.deadline(end),
		};
		let stops = [leg.from, leg.to];
		self.work(move |atlas| {
			let corridor = seen.corridor;
			let axis = std::array::from_fn(|axis| corridor.to[axis] - corridor.from[axis]);
			// Cells reach out of the corridor. What is in them can help as well.
			let graph = Graph::new(&stops, atlas.stars_in(&seen.cells), &rules, axis);
			let is_first = most_jumps.is_none();
			let look = look(&graph, &rules, &task, corridor, seen.is_whole, is_first);
			(look, seen.cells)
		})
		.await
	}

	async fn count(&mut self, stops: &[Star]) -> Result<JumpTable> {
		let start = Instant::now();
		let time = self.left();
		let mut pairs = Pair::all(stops, self.rules);
		let farthest = pairs.last().map_or(0.0, |pair| pair.straight);
		refuse_unless!(
			farthest <= MOST_LEG_LY,
			"two stops are {farthest:.0} light-years apart, and a route can go {MOST_LEG_LY:.0}"
		);
		let mut table = JumpTable {
			jumps: vec![vec![None; stops.len()]; stops.len()],
			status: RouteStatus::NotFoundInCorridor,
			searched: Searched::default(),
		};
		for (from, row) in table.jumps.iter_mut().enumerate() {
			for (to, jumps) in row.iter_mut().enumerate() {
				if stops[from].address == stops[to].address {
					*jumps = Some(0);
				} else if stops[from].distance(&stops[to])
					<= self.rules.jump_range_ly * stops[from].boost(self.rules)
				{
					// Every tank lasts for one jump.
					*jumps = Some(1);
				}
			}
		}
		let (mut reach, mut depth) = (FIRST_REACH, None);
		let mut is_first_step = true;
		// The width at which the last system was found.
		let mut last_found = 0.0;
		loop {
			let is_first = reach <= FIRST_REACH;
			pairs.retain(|pair| pair.is_missing(&table) || (is_first && pair.is_poor(&table)));
			if pairs.is_empty() {
				break;
			}
			// Counting takes the rest.
			let end = start + time.mul_f64(0.6);
			let radius = reach - PADDING;
			let most = if is_first_step {
				FIRST_CELLS_OF_TABLE
			} else {
				MOST_CELLS
			};
			let (cells, is_all) = self.cells_between(&pairs, radius, most, end).await?;
			let now = *depth.get_or_insert_with(|| {
				let depth = (DEPTH_OF_TABLE, MOST_SYSTEMS_OF_TABLE);
				self.rules.depth(depth.0, depth.1, cells.len())
			});
			let before = self.atlas.read;
			let read = self.atlas.read(self.db, &cells, now, false, end).await?;
			table.searched.crowded_cells = self.atlas.crowded(&cells);
			let is_whole = is_all && read == Read::Done;
			let is_late_to_read = read == Read::OutOfTime || Instant::now() >= end;
			if is_whole {
				table.searched.corridor_ly = radius;
			}
			let mut is_same = self.atlas.read == before;
			let mut is_late = false;
			if !is_same {
				last_found = radius;
				(is_same, is_late) = self.fill(stops, &pairs, &mut table).await?;
			}
			let has_all = !pairs.iter().any(|pair| pair.is_missing(&table));
			table.status = if has_all {
				RouteStatus::Found
			} else if is_late || is_late_to_read {
				RouteStatus::OutOfTime
			} else if is_whole {
				RouteStatus::NotFoundInCorridor
			} else {
				RouteStatus::ReadLimit
			};
			if is_late
				|| is_late_to_read
				|| (!is_whole && !is_first_step)
				|| (has_all && (is_same || start.elapsed() > time / 4))
			{
				break;
			}
			if !is_whole {
				is_first_step = false;
				self.atlas.most_systems = MOST_SYSTEMS_OF_TABLE;
			} else if let Some(deeper) = self.atlas.deeper(&cells, now) {
				depth = Some(deeper);
			} else if has_all
				|| pairs.iter().all(|pair| radius >= pair.widest)
				// Nothing is around what was looked at, farther than any jump goes.
				|| radius - last_found >= self.rules.longest()
			{
				break;
			} else {
				reach *= GROWTH;
			}
		}
		if table.jumps.iter().flatten().all(Option::is_some) {
			table.status = RouteStatus::Found;
		}
		table.searched.systems = self.atlas.read;
		Ok(table)
	}

	/// The cells between some pairs, the nearest first, as many as `most` allows. Also
	/// answers whether these are all.
	async fn cells_between(
		&mut self,
		pairs: &[Pair],
		radius: f64,
		most: usize,
		end: Instant,
	) -> Result<(Vec<Cell>, bool)> {
		let corridors: Vec<Corridor> = pairs.iter().map(|pair| pair.corridor(radius)).collect();
		let deadline = self.deadline(end);
		self.work(move |_| {
			let mut cells = Cells::default();
			let mut corridors = corridors.iter();
			let is_all = corridors.all(|corridor| !deadline.is_over() && cells.add(corridor, most));
			(cells.list, is_all)
		})
		.await
	}

	/// Counts jumps through everything that was read. Answers whether no number got
	/// better, and whether the time was up.
	async fn fill(
		&mut self,
		stops: &[Star],
		pairs: &[Pair],
		table: &mut JumpTable,
	) -> Result<(bool, bool)> {
		let mut is_wanted = vec![false; stops.len()];
		for pair in pairs {
			is_wanted[pair.from] = true;
			is_wanted[pair.to] |= !self.rules.is_same_back();
		}
		let (rules, stops) = (self.rules.clone(), stops.to_vec());
		let deadline = self.deadline(self.end);
		let (rows, is_late) = self
			.work(move |atlas| {
				let graph = Graph::new(&stops, atlas.stars(), &rules, [0.0; 3]);
				count(&graph, &rules, &is_wanted, &deadline)
			})
			.await?;
		let mut is_same = true;
		for (row, counted) in table.jumps.iter_mut().zip(rows) {
			for (jumps, counted) in row.iter_mut().zip(counted) {
				if let Some(counted) = counted
					&& jumps.is_none_or(|jumps| counted < jumps)
				{
					*jumps = Some(counted);
					is_same = false;
				}
			}
		}
		Ok((is_same, is_late))
	}
}

/// Two stops of a table, the first of which is before the other.
struct Pair {
	from: usize,
	to: usize,
	line: [Star; 2],
	straight: f64,
	/// The fewest jumps that the straight line allows in the better direction.
	fewest: usize,
	/// Beyond this the space between them is not a way from one to the other.
	widest: f64,
}

impl Pair {
	/// All pairs of some stops, the nearest first.
	fn all(stops: &[Star], rules: &RouteRules) -> Vec<Self> {
		let mut pairs: Vec<Self> = (0..stops.len())
			.flat_map(|from| (from + 1..stops.len()).map(move |to| (from, to)))
			.map(|(from, to)| {
				let line = [stops[from], stops[to]];
				let straight = line[0].distance(&line[1]);
				let fewest = |from: Star, to: Star| {
					let leg = Leg {
						from,
						to,
						used: 0,
						first_range: rules.jump_range_ly,
						goes_on: false,
					};
					leg.fewest(rules)
				};
				Self {
					from,
					to,
					line,
					straight,
					fewest: fewest(line[0], line[1]).min(fewest(line[1], line[0])),
					widest: straight.max(4.0 * rules.longest()).min(1_000.0),
				}
			})
			.collect();
		pairs.sort_by(|a, b| a.straight.total_cmp(&b.straight));
		pairs
	}

	fn is_missing(&self, table: &JumpTable) -> bool {
		table.jumps[self.from][self.to].is_none() || table.jumps[self.to][self.from].is_none()
	}

	/// Whether a number is far above what the straight line allows.
	fn is_poor(&self, table: &JumpTable) -> bool {
		let most = u16::try_from(self.fewest + self.fewest / 10 + 1).unwrap_or(u16::MAX);
		let jumps = [
			table.jumps[self.from][self.to],
			table.jumps[self.to][self.from],
		];
		jumps.into_iter().flatten().any(|jumps| jumps > most)
	}

	fn corridor(&self, radius: f64) -> Corridor {
		Corridor {
			from: self.line[0].at.map(f64::from),
			to: self.line[1].at.map(f64::from),
			radius: radius.min(self.widest),
		}
	}
}

/// Looks for a route in a graph of the two stops and what is between them.
fn look(
	graph: &Graph,
	rules: &RouteRules,
	task: &Task,
	corridor: Corridor,
	is_whole: bool,
	is_first: bool,
) -> Look {
	let reached = graph.search(task);
	let path = graph.path(task, &reached);
	let mut look = Look {
		is_late: reached.is_late,
		path,
		cut_off: None,
		nearest: None,
	};
	if look.path.is_some() || !is_first {
		return look;
	}
	look.nearest = graph.nearest(&reached, 1);
	if look.is_late || !is_whole {
		return look;
	}
	let distance = |at: [f32; 3]| corridor.distance(at.map(f64::from));
	if graph.farthest(task, &reached, distance) <= corridor.radius {
		look.cut_off = Some(RouteEnd::Start);
	} else if !rules.has_boosts() {
		// Without boosts a jump can be made in both directions, so this finds all that
		// the end can be reached from, and more if fuel matters.
		let back = Task {
			from: 1,
			wanted: 0..1,
			tank: ENDLESS,
			used: 0,
			goes_on: false,
			first_range: rules.jump_range_ly,
			most_jumps: u16::MAX,
			deadline: task.deadline.clone(),
		};
		let reached = graph.search(&back);
		if !reached.is_late
			&& reached.jumps[0].is_none()
			&& !graph.came_near(&reached, 0, task.first_range)
			&& graph.farthest(&back, &reached, distance) <= corridor.radius
		{
			look.cut_off = Some(RouteEnd::End);
		}
	}
	look
}

/// The jumps from some stops of a graph to each other one, and whether the time was up.
fn count(
	graph: &Graph,
	rules: &RouteRules,
	is_wanted: &[bool],
	deadline: &Deadline,
) -> (Vec<Vec<Option<u16>>>, bool) {
	let stops = graph.stops();
	let mut table = vec![vec![None; stops]; stops];
	// Then the way back has as many jumps.
	let is_same_back = rules.is_same_back();
	for from in 0..stops {
		table[from][from] = Some(0);
		if !is_wanted[from] {
			continue;
		}
		let first = if is_same_back { from + 1 } else { 0 };
		if first == stops {
			break;
		}
		let reached = graph.search(&Task {
			from,
			wanted: first..stops,
			tank: rules.tank(),
			used: 0,
			goes_on: false,
			first_range: rules.jump_range_ly,
			most_jumps: u16::MAX,
			deadline: deadline.clone(),
		});
		for (to, jumps) in (first..stops).zip(reached.jumps) {
			if to != from {
				table[from][to] = jumps;
				if is_same_back {
					table[to][from] = jumps;
				}
			}
		}
		if reached.is_late {
			return (table, true);
		}
	}
	(table, false)
}

impl Plot {
	/// What can be said about a leg before anything is read.
	fn direct(leg: &Leg, rules: &RouteRules) -> Self {
		let path = leg.direct(rules);
		Self {
			status: if path.is_some() {
				RouteStatus::Found
			} else {
				RouteStatus::NotFoundInCorridor
			},
			is_fewest: path.is_some(),
			path,
			cut_off: None,
			nearest: None,
			searched: Searched::default(),
		}
	}

	/// Adds what a look gave after some reading.
	fn take(&mut self, look: Look, read: Read) {
		if look.path.is_some() {
			self.path = look.path;
			self.status = RouteStatus::Found;
			(self.nearest, self.cut_off) = (None, None);
		} else if self.path.is_none() {
			self.nearest = look.nearest;
			self.cut_off = look.cut_off;
			self.status = match read {
				_ if look.is_late => RouteStatus::OutOfTime,
				Read::Done => RouteStatus::NotFoundInCorridor,
				Read::OutOfTime => RouteStatus::OutOfTime,
				Read::TooMuch => RouteStatus::ReadLimit,
			};
		}
	}

	fn answer(self, leg: &Leg, rules: &RouteRules, facts: &HashMap<i64, Facts>) -> Result<Route> {
		let evidence = RouteEvidence {
			straight_line_ly: leg.straight(),
			fewest_possible_jumps: leg.fewest(rules),
			searched: self.searched,
		};
		if let Some(path) = self.path {
			let jumps_since_fuel = rules.scoopable_every.map(|_| path.used);
			return Ok(Route::Found(FoundRoute {
				itinerary: Itinerary::from_path(path, leg, rules, facts)?,
				is_fewest: self.is_fewest,
				jumps_since_fuel,
				evidence,
			}));
		}
		let failed = FailedRoute {
			cut_off: self.cut_off,
			nearest_reached: self.nearest.map(|(star, jumps)| NearestReached {
				system: stop(&star, facts),
				jumps,
				left_ly: star.distance(&leg.to),
			}),
			evidence,
		};
		Ok(match self.status {
			RouteStatus::Found => bail!("route search reported success without a path"),
			RouteStatus::NotFoundInCorridor => Route::NotFoundInCorridor(failed),
			RouteStatus::OutOfTime => Route::OutOfTime(failed),
			RouteStatus::ReadLimit => Route::ReadLimit(failed),
		})
	}
}

impl Itinerary {
	/// Enrich the graph path with stop observations and preserve its accumulated
	/// distance. A missing origin is an internal search error, not a no-path outcome.
	fn from_path(
		path: Path,
		leg: &Leg,
		rules: &RouteRules,
		facts: &HashMap<i64, Facts>,
	) -> Result<Self> {
		ensure!(
			!path.stars.is_empty(),
			"route path must contain at least one stop"
		);
		let stars = path.stars;
		let mut stops = Vec::with_capacity(stars.len());
		for (number, star) in stars.iter().enumerate() {
			let mut stop = stop(star, facts);
			if let Some(before) = number.checked_sub(1).map(|before| &stars[before]) {
				let jump = before.distance(star);
				let range = if number == 1 {
					leg.first_range
				} else {
					rules.jump_range_ly
				};
				stop.jump_ly = Some(jump);
				stop.boost = (jump > range).then(|| before.boost(rules));
			}
			stops.push(stop);
		}
		Ok(Self {
			stops,
			distance_ly: path.distance,
		})
	}
}

fn stop(star: &Star, facts: &HashMap<i64, Facts>) -> RouteStop {
	let facts = facts.get(&star.address);
	RouteStop {
		address: star.address.to_string(),
		name: facts.and_then(|facts| facts.name.clone()),
		position_ly: star.at.map(f64::from),
		star_class: facts.and_then(|facts| facts.star_class.clone()),
		scoopable: graph::is_scoopable(star.class),
		jump_ly: None,
		boost: None,
		updated_at: facts.and_then(|facts| facts.updated_at),
	}
}
