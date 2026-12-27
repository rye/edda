//! Routes for a ship through the systems of the catalog, with the fewest jumps that
//! the search finds.
//!
//! The catalog has only systems that somebody reported. So a route that is found can
//! be flown as far as positions go, but one that is not found says nothing about the
//! galaxy.
//!
//! A search reads the map cells near the straight line and looks for a route in them.
//! It reads more cells around those only while that can help.
use crate::{Place, measure, refuse};
use anyhow::{Result, ensure};
use atlas::{Atlas, Corridor, Read};
use graph::{ENDLESS, Graph, Path, Star, Task};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use std::{
	collections::{HashMap, HashSet},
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
/// The most systems to read from one map cell, which is 32 light-years wide. More of
/// them hardly ever save a jump, except with boosts, because those need rare stars.
const PER_CELL: usize = 96;
const PER_CELL_WITH_BOOSTS: usize = 256;
/// For a table, which looks at the same systems once for every stop.
const PER_CELL_OF_TABLE: usize = 48;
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
	/// Never stop at a neutron star or white dwarf, except for a boost that is allowed
	/// and used, and at the start and the end.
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

	pub(crate) fn check(&self) -> Result<()> {
		ensure!(
			(1.0..=500.0).contains(&self.jump_range_ly),
			refuse("jump_range_ly must be 1 to 500 light-years")
		);
		ensure!(
			self.first_jump_range_ly
				.is_none_or(|range| (1.0..=500.0).contains(&range)),
			refuse("first_jump_range_ly must be 1 to 500 light-years")
		);
		ensure!(
			self.scoopable_every
				.is_none_or(|jumps| (1..=100).contains(&jumps)),
			refuse("scoopable_every must be 1 to 100 jumps")
		);
		Ok(())
	}

	fn tank(&self) -> u8 {
		self.scoopable_every.unwrap_or(ENDLESS)
	}

	fn has_boosts(&self) -> bool {
		self.neutron_boost || self.white_dwarf_boost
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
	pub rules: RouteRules,
}

/// How a search for a route ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteStatus {
	/// There is a route.
	Found,
	/// None goes through the systems that were read, which are those within
	/// `corridor_ly` of the straight line. Others can still connect the two.
	NotFoundInCorridor,
	/// The time was up before there was one.
	OutOfTime,
	/// There were too many systems to read before there was one.
	ReadLimit,
}

/// An end of a route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteEnd {
	Start,
	End,
}

/// A route, or why there is none.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Route {
	pub status: RouteStatus,
	/// From the start to the end, both included. Empty if there is no route.
	pub stops: Vec<RouteStop>,
	pub jumps: Option<usize>,
	/// The length of all jumps together.
	pub distance_ly: Option<f64>,
	pub straight_line_ly: f64,
	/// No route can have fewer jumps than this, because of the straight line alone.
	pub fewest_possible_jumps: usize,
	/// Whether it is certain that no route through reported systems has fewer jumps.
	/// If not, there may be one.
	pub is_fewest: bool,
	/// Jumps since the last star that gives fuel at the end of the route. Nothing
	/// without `scoopable_every`.
	pub jumps_since_fuel: Option<u8>,
	/// If there is no route: the reported systems that this end can be reached from, or
	/// that can be reached from it, end before the other one, however wide the corridor.
	pub cut_off: Option<RouteEnd>,
	/// If there is no route, the system nearest to the end that the ship can get to.
	pub nearest_reached: Option<NearestReached>,
	pub searched: Searched,
}

/// A stop of a route. What nobody reported is null.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RouteStop {
	pub address: String,
	pub name: Option<String>,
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

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NearestReached {
	pub system: RouteStop,
	pub jumps: usize,
	/// From there to the end in a straight line.
	pub left_ly: f64,
}

/// How much of the catalog a search has seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Searched {
	/// Every map cell within so many light-years of the straight line was read.
	pub corridor_ly: f64,
	/// Systems that were read for the whole request so far.
	pub systems: usize,
	/// Map cells with so many systems that only a part of them was read.
	pub crowded_cells: usize,
}

/// Several legs, one after the other.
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
	/// jumps, and perhaps one with fewer. Null means that none was found.
	pub jumps: Vec<Vec<Option<u16>>>,
	/// [`RouteStatus::Found`] if no number is missing.
	pub status: RouteStatus,
	pub searched: Searched,
}

/// Looks for the route with the fewest jumps between two systems, and of several the
/// shortest.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense or goes too far, and other
/// errors if the database fails.
pub async fn plot_route(
	db: &mut PgConnection,
	from: Place,
	to: Place,
	rules: &RouteRules,
	time: Duration,
) -> Result<Route> {
	let mut found = plot_legs(db, &[from, to], rules, time).await?;
	Ok(found.legs.remove(0))
}

/// Looks for a route through some systems in the order in which they are given, 2 to
/// 64. The tank goes on from leg to leg, and the legs share what was read and the time.
/// Each leg has the fewest jumps that the search finds. With `scoopable_every`, another
/// way there could make a later leg shorter.
///
/// # Errors
/// As [`plot_route`].
pub async fn plot_legs(
	db: &mut PgConnection,
	stops: &[Place],
	rules: &RouteRules,
	time: Duration,
) -> Result<RouteLegs> {
	let per_cell = if rules.has_boosts() {
		PER_CELL_WITH_BOOSTS
	} else {
		PER_CELL
	};
	let (mut plotter, stops) = Plotter::new(db, stops, rules, per_cell, time).await?;
	let mut legs: Vec<Leg> = stops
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
	for (rest, mut leg) in (1..=u32::try_from(legs.len())?).rev().zip(legs.drain(..)) {
		leg.used = used;
		// Most legs need little, so one that needs more can have it.
		let share = plotter.left() / rest.min(4);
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
		.collect();
	Ok(RouteLegs {
		is_complete: legs.len() == stops.len() - 1
			&& legs.iter().all(|leg| leg.status == RouteStatus::Found),
		legs,
	})
}

/// Counts the jumps between each two of some systems, 2 to 64. Every count is for a
/// ship that begins with a full tank, and `first_jump_range_ly` is not used.
///
/// # Errors
/// As [`plot_route`].
pub async fn count_jumps(
	db: &mut PgConnection,
	stops: &[Place],
	rules: &RouteRules,
	time: Duration,
) -> Result<JumpTable> {
	let (mut plotter, stops) = Plotter::new(db, stops, rules, PER_CELL_OF_TABLE, time).await?;
	plotter.count(&stops).await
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

	fn check(&self, rules: &RouteRules) -> Result<()> {
		let straight = self.straight();
		ensure!(
			straight <= MOST_LEG_LY,
			refuse(format!(
				"the systems are {straight:.0} light-years apart, and a route can go \
				{MOST_LEG_LY:.0}: choose a system on the way and plot the route in parts"
			))
		);
		let fewest = self.fewest(rules);
		ensure!(
			fewest <= MOST_JUMPS,
			refuse(format!(
				"the route takes at least {fewest} jumps, and can have {MOST_JUMPS}: choose a \
				system on the way and plot the route in parts"
			))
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

/// What one look at the systems of a corridor gave.
struct Look {
	path: Option<Path>,
	is_late: bool,
	cut_off: Option<RouteEnd>,
	nearest: Option<(Star, usize)>,
}

struct Plotter<'a> {
	db: &'a mut PgConnection,
	rules: &'a RouteRules,
	atlas: Atlas,
	end: Instant,
}

impl<'a> Plotter<'a> {
	/// Checks the request, and reads what the catalog has about the stops.
	async fn new(
		db: &'a mut PgConnection,
		stops: &[Place],
		rules: &'a RouteRules,
		per_cell: usize,
		time: Duration,
	) -> Result<(Self, Vec<Star>)> {
		// The names of the stops are read after the search.
		let end = Instant::now() + time.mul_f64(0.9);
		rules.check()?;
		ensure!(
			(2..=MOST_ROUTE_STOPS).contains(&stops.len()),
			refuse(format!("give 2 to {MOST_ROUTE_STOPS} stops"))
		);
		let measured = measure::statement();
		let addresses: Vec<i64> = stops.iter().map(|stop| stop.address).collect();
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
				address: stop.address,
				at: stop.position_ly.map(|at| at as f32),
				class: classes.get(&stop.address).copied().unwrap_or_default(),
			})
			.collect();
		Ok((
			Self {
				db,
				rules,
				atlas: Atlas::new(per_cell),
				end,
			},
			stops,
		))
	}

	fn left(&self) -> Duration {
		self.end.saturating_duration_since(Instant::now())
	}

	fn searched(&self, corridor_ly: f64) -> Searched {
		Searched {
			corridor_ly,
			systems: self.atlas.stars.len(),
			crowded_cells: self.atlas.crowded,
		}
	}

	async fn plot(&mut self, leg: &Leg, time: Duration) -> Result<Plot> {
		let start = Instant::now();
		let (straight, fewest) = (leg.straight(), leg.fewest(self.rules));
		let mut plot = Plot {
			status: RouteStatus::NotFoundInCorridor,
			path: None,
			is_fewest: false,
			cut_off: None,
			nearest: None,
			searched: self.searched(0.0),
		};
		if fewest <= 1 {
			// Nothing is on the way.
			let ends = if fewest == 0 {
				vec![leg.from]
			} else {
				vec![leg.from, leg.to]
			};
			let tank = self.rules.tank();
			let path = Path::direct(ends, leg.used, tank);
			if path.used < tank || (path.used == tank && !leg.goes_on) {
				return Ok(Plot {
					status: RouteStatus::Found,
					path: Some(path),
					is_fewest: true,
					..plot
				});
			}
		}
		// Beyond this the space between two places is not a way from one to the other.
		let widest = straight.max(4.0 * self.rules.longest()).min(1_000.0);
		let mut reach = FIRST_REACH;
		loop {
			let radius = (reach - PADDING).min(widest);
			let corridor = leg.corridor(radius);
			// A route is there already, so finding a better one gets less of the time.
			let time = if plot.path.is_some() { time / 2 } else { time };
			let end = start + time;
			let extra = plot.path.is_some();
			let read = self
				.atlas
				.read(self.db, corridor.cells(), extra, end)
				.await?;
			if read != Read::Done {
				if plot.path.is_none() {
					plot.status = match read {
						Read::OutOfTime => RouteStatus::OutOfTime,
						Read::TooMany => RouteStatus::ReadLimit,
						Read::TooWide | Read::Done => RouteStatus::NotFoundInCorridor,
					};
				}
				break;
			}
			let most_jumps = plot.path.as_ref().map(|path| path.jumps() - 1);
			let look = self.look(leg, corridor, most_jumps, end).await?;
			plot.searched = self.searched(radius);
			let is_better = look.path.is_some();
			if is_better {
				plot.path = look.path;
				plot.status = RouteStatus::Found;
				(plot.nearest, plot.cut_off) = (None, None);
			} else if look.is_late {
				if plot.path.is_none() {
					plot.status = RouteStatus::OutOfTime;
					plot.nearest = look.nearest.or(plot.nearest);
				}
				break;
			} else if plot.path.is_none() {
				plot.nearest = look.nearest;
				plot.cut_off = look.cut_off;
			}
			if let Some(path) = &plot.path {
				// A better route would have been in what was read.
				let is_all =
					self.atlas.crowded == 0 && radius >= leg.widest(self.rules, path.jumps() - 1);
				plot.is_fewest = path.jumps() <= fewest || is_all;
				// More width seldom helps a route that is nearly straight, or one that
				// the last step did not make better.
				let is_good =
					!is_better || (!self.rules.has_boosts() && path.jumps() * 20 <= fewest * 21);
				let is_costly = self.atlas.stars.len() > FEW_SYSTEMS || start.elapsed() > time / 4;
				if plot.is_fewest || (is_good && is_costly) || start.elapsed() > time / 2 {
					break;
				}
			}
			if radius >= widest || plot.cut_off.is_some() {
				break;
			}
			reach *= GROWTH;
		}
		plot.searched.systems = self.atlas.stars.len();
		Ok(plot)
	}

	/// Looks for a route through the systems of a corridor that were read.
	async fn look(
		&mut self,
		leg: &Leg,
		corridor: Corridor,
		most_jumps: Option<usize>,
		end: Instant,
	) -> Result<Look> {
		let atlas = std::mem::take(&mut self.atlas);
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
			end,
		};
		let stops = [leg.from, leg.to];
		let work = tokio::task::spawn_blocking(move || {
			let axis = std::array::from_fn(|axis| corridor.to[axis] - corridor.from[axis]);
			// Cells reach out of the corridor. What is in them can help as well.
			let reach = corridor.radius + 2.0 * PADDING;
			let near = atlas.stars.iter().copied();
			let near = near.filter(|star| corridor.distance(star.at.map(f64::from)) <= reach);
			let graph = Graph::new(&stops, near, &rules, axis);
			let is_whole = atlas.crowded == 0;
			let look = look(
				&graph,
				&rules,
				&task,
				corridor,
				is_whole,
				most_jumps.is_none(),
			);
			(atlas, look)
		});
		let (atlas, look) = work.await?;
		self.atlas = atlas;
		Ok(look)
	}

	async fn count(&mut self, stops: &[Star]) -> Result<JumpTable> {
		let start = Instant::now();
		let time = self.left();
		let pairs: Vec<(usize, usize)> = (0..stops.len())
			.flat_map(|from| (from + 1..stops.len()).map(move |to| (from, to)))
			.collect();
		let farthest = pairs
			.iter()
			.map(|&(from, to)| stops[from].distance(&stops[to]))
			.fold(0.0, f64::max);
		ensure!(
			farthest <= MOST_LEG_LY,
			refuse(format!(
				"two stops are {farthest:.0} light-years apart, and a route can go {MOST_LEG_LY:.0}"
			))
		);
		let mut table = JumpTable {
			jumps: vec![vec![None; stops.len()]; stops.len()],
			status: RouteStatus::NotFoundInCorridor,
			searched: self.searched(0.0),
		};
		let widest = farthest.max(4.0 * self.rules.longest()).min(1_000.0);
		let mut reach = FIRST_REACH;
		loop {
			let radius = (reach - PADDING).min(widest);
			let cells = pairs
				.iter()
				.filter(|&&(from, to)| {
					let is_missing = |from: usize, to: usize| table.jumps[from][to].is_none();
					// Nothing is needed on the way of a single jump.
					stops[from].distance(&stops[to]) > self.rules.jump_range_ly
						&& (is_missing(from, to) || is_missing(to, from))
				})
				.flat_map(|&(from, to)| {
					Corridor {
						from: stops[from].at.map(f64::from),
						to: stops[to].at.map(f64::from),
						radius,
					}
					.cells()
				})
				.collect::<HashSet<_>>();
			// Counting takes the rest.
			let end = start + time.mul_f64(0.6);
			match self.atlas.read(self.db, cells, false, end).await? {
				Read::Done => {}
				// What was read may be enough for some of them.
				Read::OutOfTime => table.status = RouteStatus::OutOfTime,
				Read::TooMany => table.status = RouteStatus::ReadLimit,
				Read::TooWide => break,
			}
			let is_whole = table.status == RouteStatus::NotFoundInCorridor;
			if is_whole {
				table.searched.corridor_ly = radius;
			}
			let is_late = self.fill(stops, &mut table).await?;
			if table.jumps.iter().flatten().all(Option::is_some) {
				table.status = RouteStatus::Found;
				break;
			}
			if is_late {
				table.status = RouteStatus::OutOfTime;
				break;
			}
			if !is_whole || radius >= widest {
				break;
			}
			reach *= GROWTH;
		}
		table.searched = self.searched(table.searched.corridor_ly);
		Ok(table)
	}

	/// Counts jumps through everything that was read. Answers whether the time was up.
	async fn fill(&mut self, stops: &[Star], table: &mut JumpTable) -> Result<bool> {
		let atlas = std::mem::take(&mut self.atlas);
		let (rules, stops, end) = (self.rules.clone(), stops.to_vec(), self.end);
		// Somebody can name a system twice.
		let all = (0..stops.len()).flat_map(|from| (0..stops.len()).map(move |to| (from, to)));
		let same: Vec<_> = all
			.filter(|&(from, to)| stops[from].address == stops[to].address)
			.collect();
		let work = tokio::task::spawn_blocking(move || {
			let graph = Graph::new(&stops, atlas.stars.iter().copied(), &rules, [0.0; 3]);
			let counted = count(&graph, &rules, end);
			(atlas, counted)
		});
		let (atlas, (rows, is_late)) = work.await?;
		self.atlas = atlas;
		for (row, counted) in table.jumps.iter_mut().zip(rows) {
			for (jumps, counted) in row.iter_mut().zip(counted) {
				// More systems never make a route longer.
				*jumps = counted.or(*jumps);
			}
		}
		for (from, to) in same {
			table.jumps[from][to] = Some(0);
		}
		Ok(is_late)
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
			end: task.end,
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

/// The jumps from each stop of a graph to each other one, and whether the time was up.
fn count(graph: &Graph, rules: &RouteRules, end: Instant) -> (Vec<Vec<Option<u16>>>, bool) {
	let stops = graph.stops();
	let mut table = vec![vec![None; stops]; stops];
	// Then the way back has as many jumps.
	let is_same_back = rules.scoopable_every.is_none() && !rules.has_boosts();
	for from in 0..stops {
		table[from][from] = Some(0);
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
			end,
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
	fn answer(self, leg: &Leg, rules: &RouteRules, facts: &HashMap<i64, Facts>) -> Route {
		let mut stops = Vec::new();
		let stars = self.path.as_ref().map_or(&[][..], |path| &path.stars);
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
		Route {
			status: self.status,
			stops,
			jumps: self.path.as_ref().map(Path::jumps),
			distance_ly: self.path.as_ref().map(|path| path.distance),
			straight_line_ly: leg.straight(),
			fewest_possible_jumps: leg.fewest(rules),
			is_fewest: self.is_fewest,
			jumps_since_fuel: self
				.path
				.as_ref()
				.filter(|_| rules.scoopable_every.is_some())
				.map(|path| path.used),
			cut_off: self.cut_off,
			nearest_reached: self.nearest.map(|(star, jumps)| NearestReached {
				system: stop(&star, facts),
				jumps,
				left_ly: star.distance(&leg.to),
			}),
			searched: self.searched,
		}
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
