//! A tour for the time that a player has: what to do, where, in which order and how to
//! get there.
//!
//! It looks for things to do near the start or along the way, estimates what each takes
//! at the commander's own pace, and puts the best of them into the time. Then it plots
//! the jumps between them and corrects the plan with what they really take. The answer is
//! a good tour, not proof of the best one. docs/GRAND-TOUR.md
use crate::{Near, Pad, Place, RouteRules, RouteStop, StationSearch, find_stations, refuse};
use anyhow::{Result, ensure};
use plan::{MOST_VISITS, Problem, Solver, Tour, Visit};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use spots::{Look, Spot, Spots};
use sqlx::PgConnection;
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};
use ways::{Leg, Way};

mod pace;
mod plan;
mod spots;
#[cfg(test)]
mod tests;
mod ways;

pub use pace::{Pace, PaceSamples, Rate, Seconds};
pub use spots::{Task, TaskBody};

/// The time that one plan may take.
pub const TOUR_TIME: Duration = Duration::from_secs(14);
/// What a request may name to leave out.
const MOST_DROPPED: usize = 60;
/// Of the time for a payday, what is kept for what goes wrong.
const RESERVE: f64 = 0.1;
/// How far to look around a point, in light-years.
const NEAREST: f64 = 40.0;
const FARTHEST: f64 = 480.0;
/// So many places are enough to choose from.
const ENOUGH: usize = 60;
/// Points along a way to look around.
const POINTS: usize = 6;
/// Places between which real jumps are counted, and fewer if they are far apart.
const SHORTLIST: usize = 40;
const SHORTLIST_FAR: usize = 20;
const FAR: f64 = 800.0;
/// Stations to choose the end from.
const MOST_ENDS: usize = 8;
/// How much of the range a jump uses before the real ones are known.
const USED_RANGE: f64 = 0.85;
/// How often routes are plotted before a plan is good enough.
const PLOTS: usize = 4;
/// Comparisons of the first plan and of each that corrects it.
const WORK: u32 = 400_000;

/// What a tour is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TourAim {
	/// The most credits for the time, from planets that are worth a map.
	Payday,
	/// Chances to be the first.
	FirstLight,
	/// A way to somewhere, with detours that are worth it.
	ScenicRoute,
}

/// What counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Find {
	/// Estimated credits for planets to scan and map.
	Credits,
	/// Bodies that are missing in the public reports.
	NewBodies,
	/// Planets of which a report said that nobody had walked there.
	Footfalls,
	/// Both of these.
	Firsts,
}

impl Find {
	const fn has_systems(self) -> bool {
		matches!(self, Self::NewBodies | Self::Firsts)
	}

	const fn has_bodies(self) -> bool {
		!matches!(self, Self::NewBodies)
	}
}

/// A stop of an earlier plan.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AskedStop {
	/// The address of the system, as a decimal string.
	pub address: String,
	/// It has to be in the tour. If not, it can go when the time is too short.
	#[serde(default)]
	pub pinned: bool,
}

/// A request for a tour, as clients send it.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TourSearch {
	pub aim: TourAim,
	/// The name or address of the system to start from. Without it, the last confirmed
	/// place of the commander.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub from_system: Option<String>,
	/// The name or address of the system to end in. `scenic_route` needs it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub to_system: Option<String>,
	/// The time to play, 10 to 1440. `payday` and `first_light` need it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub minutes: Option<u16>,
	/// For `scenic_route`: how many jumps the detours may add, 0 to 200, 10 if left out.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub extra_jumps: Option<u16>,
	/// The range is needed, as for a route.
	pub rules: RouteRules,
	/// What counts. If left out, credits for `payday` and `scenic_route`, and firsts for
	/// `first_light`. A `payday` is for credits only.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub look_for: Option<Find>,
	/// Whether to end where the data can be sold. If left out, only a `payday` does. Not
	/// with `to_system`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub sell: Option<bool>,
	/// The smallest pad that the ship can use, for the end.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_pad: Option<Pad>,
	/// Nothing to do that is farther from the arrival star, in light-seconds, 10000 if
	/// left out.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_arrival_ls: Option<f32>,
	/// Stops of an earlier plan in the order to keep, at most 24. Others can come between
	/// them.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub stops: Vec<AskedStop>,
	/// Addresses of systems to leave out, at most 60.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub dropped: Vec<String>,
}

/// What the server knows of the commander from their own journal.
#[derive(Clone, Debug, Default)]
pub struct Traveler {
	pub pace: PaceSamples,
	pub done: Done,
}

/// What is not new to the commander, by system address and body ID.
#[derive(Clone, Debug, Default)]
pub struct Done {
	/// Bodies that they scanned or mapped, sold or not.
	pub bodies: HashSet<(i64, i64)>,
	/// Systems that they looked at with a discovery scan.
	pub systems: HashSet<i64>,
	/// Planets that they walked on.
	pub walked: HashSet<(i64, i64)>,
}

/// Where a tour ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TourEnd {
	/// At its last stop.
	Anywhere,
	/// Where the data can be sold.
	Sells,
	/// It should, but no such place was found within the time.
	NowhereToSell,
	/// In the system that was asked for.
	Destination,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopRole {
	Visit,
	Sell,
	Destination,
}

/// A place to sell data.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Market {
	pub id: Option<String>,
	pub name: Option<String>,
	#[serde(rename = "type")]
	pub kind: Option<String>,
	pub arrival_ls: Option<f64>,
	pub largest_pad: Option<String>,
	pub updated_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TourStop {
	pub role: StopRole,
	pub address: String,
	pub name: Option<String>,
	pub position_ly: [f64; 3],
	pub pinned: bool,
	/// In the order in which to do them.
	pub tasks: Vec<Task>,
	pub sell_at: Option<Market>,
	/// From the stop before. An estimate if `route` is null.
	pub jumps: usize,
	/// The stops of the plotted route to here, this one included.
	pub route: Option<Vec<RouteStop>>,
	/// The time of the jumps to here, and of what to do here.
	pub travel: Seconds,
	pub stay: Seconds,
}

/// What a tour could bring. Everything about being the first is a chance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Worth {
	/// The estimate for planets to scan and map, if others already did both.
	pub credits: i64,
	pub planets_to_map: usize,
	/// Of which a report said that nobody had mapped them.
	pub maybe_first_maps: usize,
	/// Systems that lack bodies in the public reports, and how many are known to lack.
	pub systems_to_scan: usize,
	pub missing_bodies: u32,
	pub maybe_first_footfalls: usize,
}

#[derive(Clone, Debug, Serialize)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "they are independent answers about one plan"
)]
pub struct GrandTour {
	pub aim: TourAim,
	pub look_for: Find,
	pub start: TourStart,
	pub stops: Vec<TourStop>,
	pub end: TourEnd,
	/// Whether every leg has a plotted route. If not, some jumps are estimates.
	pub is_plotted: bool,
	/// The time was up, or there was more to look at than one plan can. Another try can
	/// be better.
	pub is_best_so_far: bool,
	/// No route within the range leads to the destination, to a pinned stop, or to
	/// anything that there is to do. Then there are no stops.
	pub is_out_of_range: bool,
	/// Whether the pinned stops, or the way to the destination, take longer or more jumps
	/// than asked for. Then there is nothing else in the tour.
	pub is_over: bool,
	pub jumps: usize,
	/// The jumps without any detour. Only with a destination.
	pub direct_jumps: Option<usize>,
	pub time: Seconds,
	/// The time that was asked for, and what of it is kept in reserve.
	pub budget_seconds: Option<f64>,
	pub reserve_seconds: f64,
	pub worth: Worth,
	pub pace: Pace,
	/// How many systems with something to do there were to choose from.
	pub choices: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct TourStart {
	pub address: String,
	pub position_ly: [f64; 3],
}

impl TourSearch {
	/// Refuses what makes no sense, before anything is read.
	///
	/// # Errors
	/// Returns [`crate::Refused`].
	pub fn check(&self) -> Result<()> {
		let is_scenic = self.aim == TourAim::ScenicRoute;
		ensure!(
			self.to_system.is_some() || !is_scenic,
			refuse("a scenic_route needs to_system")
		);
		ensure!(
			self.minutes.is_some() || is_scenic,
			refuse("give the minutes to play")
		);
		ensure!(
			self.minutes.is_none_or(|time| (10..=1440).contains(&time)),
			refuse("minutes must be 10 to 1440")
		);
		ensure!(
			self.extra_jumps.is_none() || is_scenic,
			refuse("extra_jumps is only for a scenic_route")
		);
		ensure!(
			self.extra_jumps.is_none_or(|jumps| jumps <= 200),
			refuse("extra_jumps must be 0 to 200")
		);
		ensure!(
			self.aim != TourAim::Payday || self.find() == Find::Credits,
			refuse("a payday looks for credits only")
		);
		ensure!(
			self.to_system.is_none() || self.sell != Some(true),
			refuse("give either to_system or sell")
		);
		ensure!(
			self.max_arrival_ls
				.is_none_or(|most| (1.0..=10_000_000.0).contains(&most)),
			refuse("max_arrival_ls must be 1 to 10000000")
		);
		ensure!(
			self.stops.len() <= MOST_VISITS && self.dropped.len() <= MOST_DROPPED,
			refuse(format!(
				"give at most {MOST_VISITS} stops and {MOST_DROPPED} dropped systems"
			))
		);
		let mut seen = HashSet::new();
		for stop in &self.stops {
			ensure!(
				seen.insert(address(&stop.address)?),
				refuse("a system can be one stop only")
			);
		}
		for dropped in &self.dropped {
			address(dropped)?;
		}
		self.rules.check()
	}

	fn find(&self) -> Find {
		self.look_for.unwrap_or(match self.aim {
			TourAim::Payday | TourAim::ScenicRoute => Find::Credits,
			TourAim::FirstLight => Find::Firsts,
		})
	}

	fn sells(&self) -> bool {
		self.sell
			.unwrap_or(self.aim == TourAim::Payday && self.to_system.is_none())
	}

	fn max_arrival(&self) -> f32 {
		self.max_arrival_ls.unwrap_or(10_000.0)
	}

	fn budget(&self) -> Option<f64> {
		self.minutes.map(|minutes| f64::from(minutes) * 60.0)
	}

	fn reserve(&self) -> f64 {
		let is_kept = self.aim == TourAim::Payday;
		self.budget().filter(|_| is_kept).unwrap_or(0.0) * RESERVE
	}

	/// How far a tour can take the player from the straight way, or from the start.
	fn reach_ly(&self) -> f64 {
		let jumps = match (self.aim, self.budget()) {
			(TourAim::ScenicRoute, _) => f64::from(self.extra()) / 2.0,
			// A third of the time to get out, a third to get back, a third for the rest.
			(_, time) => time.unwrap_or(3600.0) / 60.0 / 3.0,
		};
		(jumps * self.rules.jump_range_ly).clamp(NEAREST, FARTHEST)
	}

	fn extra(&self) -> u16 {
		self.extra_jumps.unwrap_or(10)
	}
}

fn address(text: &str) -> Result<i64> {
	let address = text.parse().ok().filter(|address| *address >= 0);
	address.ok_or_else(|| refuse(format!("{text:?} is not the address of a system")))
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
	let squares = a.iter().zip(b).map(|(a, b)| (a - b).powi(2));
	squares.sum::<f64>().sqrt()
}

/// Plans a tour from a place, and to a place if the request has a `to_system`.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if the
/// database fails.
pub async fn plan_tour(
	db: &mut PgConnection,
	search: &TourSearch,
	from: Place,
	to: Option<Place>,
	traveler: Traveler,
	time: Duration,
) -> Result<GrandTour> {
	search.check()?;
	let mut planner = Planner {
		db,
		search,
		from,
		to,
		pace: Pace::new(traveler.pace),
		done: traveler.done,
		clock: Clock {
			start: Instant::now(),
			time,
		},
		spots: Vec::new(),
		asked: HashMap::new(),
		ends: Vec::new(),
		choices: 0,
		is_cut_short: false,
		is_out_of_range: false,
	};
	planner.look().await?;
	planner.run().await
}

struct Clock {
	start: Instant,
	time: Duration,
}

impl Clock {
	/// What is left until this share of the time has passed.
	fn until(&self, share: f64) -> Duration {
		self.time
			.mul_f64(share)
			.saturating_sub(self.start.elapsed())
	}
}

/// A place where the tour may end.
#[derive(Clone)]
struct End {
	place: Place,
	name: Option<String>,
	market: Option<Market>,
	stay: Seconds,
}

struct Planner<'a> {
	db: &'a mut PgConnection,
	search: &'a TourSearch,
	from: Place,
	to: Option<Place>,
	pace: Pace,
	done: Done,
	clock: Clock,
	spots: Vec<Spot>,
	/// The place of a stop in the request, and whether it is pinned.
	asked: HashMap<i64, (usize, bool)>,
	ends: Vec<End>,
	/// The spots before the shortlist.
	choices: usize,
	is_cut_short: bool,
	is_out_of_range: bool,
}

/// A tour and what was plotted of it.
#[derive(Default)]
struct Plotted {
	tour: Tour,
	legs: Vec<Leg>,
}

impl Planner<'_> {
	/// Finds things to do.
	async fn look(&mut self) -> Result<()> {
		let mut spots = Spots::default();
		for (number, stop) in self.search.stops.iter().enumerate() {
			self.asked
				.insert(address(&stop.address)?, (number, stop.pinned));
		}
		let done = std::mem::take(&mut self.done);
		let pace = self.pace;
		let look = Look {
			find: self.search.find(),
			max_arrival_ls: self.search.max_arrival(),
			done: &done,
			pace: &pace,
		};
		let areas = self.areas();
		let count = areas.len();
		for (number, (near, is_needed)) in areas.into_iter().enumerate() {
			if !is_needed && spots.found.len() >= ENOUGH {
				break;
			}
			let left = self.clock.until(0.4);
			if left < Duration::from_millis(100) {
				spots.is_cut_short = true;
				break;
			}
			// The first one can be the most work, and later ones are for what it lacks.
			let share = u32::try_from((count - number).min(3))?;
			let time = left / share;
			spots.look(self.db, &look, &near, time).await?;
		}
		self.look_at_asked(&mut spots, &look).await?;
		for dropped in &self.search.dropped {
			spots.found.remove(&address(dropped)?);
		}
		self.is_cut_short = spots.is_cut_short;
		self.spots = spots
			.found
			.into_values()
			.filter(|spot| !spot.tasks.is_empty() || self.is_pinned(spot))
			.collect();
		self.choices = self.spots.len();
		Ok(())
	}

	fn is_pinned(&self, spot: &Spot) -> bool {
		let asked = self.asked.get(&spot.place.address);
		asked.is_some_and(|(_, pinned)| *pinned)
	}

	/// Where to look around, and whether that is needed even if there is enough already.
	fn areas(&self) -> Vec<(Near, bool)> {
		let reach = self.search.reach_ly();
		let near = |center, radius_ly| Near {
			center,
			radius_ly,
			limit: 100,
		};
		let from = self.from.position_ly;
		if let Some(to) = self.to {
			let length = distance(from, to.position_ly);
			#[expect(
				clippy::cast_possible_truncation,
				clippy::cast_sign_loss,
				reason = "a few points"
			)]
			let gaps = ((length / reach / 1.5).ceil() as usize).clamp(1, POINTS - 1);
			return (0..=gaps)
				.map(|point| {
					#[expect(clippy::cast_precision_loss, reason = "a few points")]
					let share = point as f64 / gaps as f64;
					let at = [0, 1, 2]
						.map(|axis| from[axis] + share * (to.position_ly[axis] - from[axis]));
					(near(at, reach), true)
				})
				.collect();
		}
		// A search answers with 100 bodies at most, and the commander may know most of the
		// best ones. Then the best of smaller regions help.
		let mut areas = vec![(near(from, reach), true)];
		for axis in 0..3 {
			for side in [-1.0, 1.0] {
				let mut at = from;
				at[axis] += side * reach * 0.6;
				areas.push((near(at, reach / 2.0), false));
			}
		}
		areas
	}

	/// Stops of an earlier plan that the search did not come across this time.
	async fn look_at_asked(&mut self, spots: &mut Spots, look: &Look<'_>) -> Result<()> {
		let missing: Vec<_> = self
			.asked
			.keys()
			.filter(|address| !spots.found.contains_key(address))
			.copied()
			.collect();
		if missing.is_empty() {
			return Ok(());
		}
		for (place, name) in places(self.db, missing).await? {
			let near = Near {
				center: place.position_ly,
				radius_ly: 0.5,
				limit: 100,
			};
			let time = self.clock.until(0.5).min(Duration::from_millis(500));
			if time >= Duration::from_millis(50) {
				spots.look(self.db, look, &near, time).await?;
			}
			let bare = || Spot::bare(place, name);
			spots.found.entry(place.address).or_insert_with(bare);
		}
		Ok(())
	}

	async fn run(mut self) -> Result<GrandTour> {
		let mut end = TourEnd::Anywhere;
		if let Some(to) = self.to {
			end = TourEnd::Destination;
			self.ends = vec![End {
				place: to,
				name: None,
				market: None,
				stay: Seconds::default(),
			}];
		} else if self.search.sells() {
			end = self.find_ends().await?;
		}
		self.shortlist();
		let (plotted, direct) = self.plot().await?;
		// Real routes can be longer than they looked.
		let has_stops = |plotted: &Plotted| !plotted.tour.visits.is_empty();
		let is_empty = plotted.as_ref().is_none_or(|plotted| !has_stops(plotted));
		let (plotted, direct) = match plotted {
			_ if is_empty && end == TourEnd::Sells => {
				self.ends.clear();
				end = TourEnd::NowhereToSell;
				let (plotted, direct) = self.plot().await?;
				(plotted.unwrap_or_default(), direct)
			}
			Some(plotted) => (plotted, direct),
			None => (Plotted::default(), direct),
		};
		Ok(self.answer(&plotted, end, direct))
	}

	/// Stations near the start and near where a tour would lead.
	async fn find_ends(&mut self) -> Result<TourEnd> {
		self.add_ends(self.from.position_ly).await?;
		let far = estimate(&self.problem_of_estimates(false));
		if let Some(last) = far.visits.last() {
			let at = self.spots[last.spot].place.position_ly;
			self.add_ends(at).await?;
		}
		let problem = self.problem_of_estimates(true);
		let solver = Solver::new(&problem, 0);
		let is_possible = !self.ends.is_empty() && {
			let tour = estimate(&problem);
			!tour.visits.is_empty() && (solver.fits(&tour) || problem.has_pins())
		};
		if is_possible {
			return Ok(TourEnd::Sells);
		}
		self.ends.clear();
		Ok(TourEnd::NowhereToSell)
	}

	async fn add_ends(&mut self, center: [f64; 3]) -> Result<()> {
		let time = self
			.clock
			.until(0.6)
			.min(self.clock.time.mul_f64(0.12))
			.max(Duration::from_millis(200));
		let search = StationSearch {
			services: vec!["cartographics".to_owned()],
			min_pad: self.search.min_pad,
			max_arrival_ls: Some(self.search.max_arrival()),
			..StationSearch::default()
		};
		let near = Near {
			center,
			radius_ly: self.search.reach_ly(),
			limit: 40,
		};
		let found = find_stations(self.db, &search, &near, time).await?;
		self.is_cut_short |= !found.search_complete && found.rows.is_empty();
		let before = self.ends.len();
		for row in &found.rows {
			let Some(place) = spots::place(&row["system"]) else {
				continue;
			};
			let own = End::new(place, row, &self.pace);
			let same = |end: &&mut End| end.place.address == place.address;
			if let Some(other) = self.ends.iter_mut().find(same) {
				if own.stay.likely < other.stay.likely {
					*other = own;
				}
			} else if self.ends.len() < before + MOST_ENDS / 2 {
				self.ends.push(own);
			}
		}
		Ok(())
	}

	/// How many jumps it probably is, from the straight line alone.
	fn guess(&self, from: Place, to: Place) -> f64 {
		if from.address == to.address {
			return 0.0;
		}
		let boost = if self.search.rules.neutron_boost {
			1.5
		} else {
			1.0
		};
		let range = self.search.rules.jump_range_ly * USED_RANGE * boost;
		(distance(from.position_ly, to.position_ly) / range)
			.ceil()
			.max(1.0)
	}

	fn places(&self, has_ends: bool) -> Vec<Place> {
		let ends = self.ends.iter().filter(|_| has_ends).map(|end| end.place);
		let spots = self.spots.iter().map(|spot| spot.place);
		std::iter::once(self.from)
			.chain(spots)
			.chain(ends)
			.collect()
	}

	fn problem_of_estimates(&self, has_ends: bool) -> Problem {
		let places = self.places(has_ends);
		let row =
			|from: &Place| -> Vec<f64> { places.iter().map(|to| self.guess(*from, *to)).collect() };
		self.problem(places.iter().map(row).collect(), has_ends)
	}

	fn problem(&self, jumps: Vec<Vec<f64>>, has_ends: bool) -> Problem {
		let spots = self.spots.iter().map(|spot| {
			let asked = self.asked.get(&spot.place.address);
			plan::Spot {
				steps: spot.steps(),
				pinned: asked.is_some_and(|(_, pinned)| *pinned),
				order: asked.map(|(place, _)| *place),
				banned: false,
				groups: Vec::new(),
			}
		});
		let direct = jumps[0].last().copied().unwrap_or_default();
		let is_scenic = self.search.aim == TourAim::ScenicRoute;
		let budget = self.search.budget();
		Problem {
			spots: spots.collect(),
			ends: self
				.ends
				.iter()
				.filter(|_| has_ends)
				.map(|end| end.stay.likely)
				.collect(),
			jump_seconds: self.pace.jump.value.likely,
			most_seconds: budget.map(|time| time - self.search.reserve()),
			most_jumps: is_scenic.then(|| direct + f64::from(self.search.extra())),
			most_visits: MOST_VISITS,
			jumps,
		}
	}

	/// Keeps the stops of the first plan, and those of the plans without them. So there
	/// are few enough places to count the jumps between them, and all are near a good way.
	fn shortlist(&mut self) {
		let mut problem = self.problem_of_estimates(true);
		let mut chosen = HashSet::new();
		for (spot, own) in problem.spots.iter().enumerate() {
			if own.order.is_some() {
				chosen.insert(spot);
			}
		}
		let most = if self.extent() > FAR {
			SHORTLIST_FAR
		} else {
			SHORTLIST
		};
		while chosen.len() < most {
			let tour = estimate(&problem);
			if tour.visits.is_empty() {
				break;
			}
			for Visit { spot, .. } in tour.visits {
				if chosen.len() < most {
					chosen.insert(spot);
				}
				problem.spots[spot].banned = true;
			}
			// Only the first plan has to have them.
			for spot in &mut problem.spots {
				spot.pinned = false;
			}
		}
		let mut index = 0;
		self.spots.retain(|_| {
			index += 1;
			chosen.contains(&(index - 1))
		});
	}

	/// The farthest that the start or the end is from anything.
	fn extent(&self) -> f64 {
		let places = self.places(true);
		let from = |place: &Place| distance(self.from.position_ly, place.position_ly);
		places.iter().map(from).fold(0.0, f64::max)
	}

	/// Plans with counted jumps, plots the routes, and plans again if they take longer.
	/// None if there is no tour within the limits.
	async fn plot(&mut self) -> Result<(Option<Plotted>, Option<usize>)> {
		let places = self.places(true);
		if places.len() < 2 {
			return Ok((Some(Plotted::default()), None));
		}
		let rules = &self.search.rules;
		let table = ways::count(self.db, &places, rules, self.clock.until(0.75)).await?;
		self.is_cut_short |= table.iter().flatten().any(|way| *way == Way::Unknown);
		// The first one is no way at all.
		let mut goals = table[0][1..].iter();
		self.is_out_of_range = if self.to.is_some() {
			goals.next_back() == Some(&Way::None)
		} else {
			goals.take(self.spots.len()).all(|way| *way == Way::None) && !self.spots.is_empty()
		};
		let row = |(from, row): (usize, &Vec<Way>)| -> Vec<f64> {
			let jumps = |(to, way): (usize, &Way)| match *way {
				Way::Jumps(jumps) => jumps,
				Way::None => f64::INFINITY,
				// A guess is better than nothing.
				Way::Unknown => self.guess(places[from], places[to]) * 1.3,
			};
			row.iter().enumerate().map(jumps).collect()
		};
		let mut problem = self.problem(table.iter().enumerate().map(row).collect(), true);
		let direct = self.to.map(|_| problem.jumps[0][places.len() - 1]);
		let direct = direct.filter(|jumps| jumps.is_finite()).map(whole);
		let mut best: Option<Plotted> = None;
		for _ in 0..PLOTS {
			let mut solver = Solver::new(&problem, WORK);
			let tour = solver.solve();
			self.is_cut_short |= solver.is_exhausted();
			if !tour.jumps.is_finite() {
				self.is_out_of_range |= best.is_none();
				return Ok((best, direct));
			}
			// What the player insists on is worth a plan, even if it takes too long.
			let is_a_must = problem.has_pins() || self.to.is_some();
			if !solver.fits(&tour) && !is_a_must {
				return Ok((best, direct));
			}
			let stops = self.way(&tour);
			let time = self.clock.until(0.97);
			if stops.len() < 2 || time < Duration::from_millis(200) {
				self.is_cut_short |= stops.len() > 1;
				let legs = Vec::new();
				return Ok((best.or(Some(Plotted { tour, legs })), direct));
			}
			let legs = ways::plot(self.db, &stops, rules, time).await?;
			self.is_cut_short |= legs.iter().any(|leg| leg.way == Way::Unknown);
			let is_as_expected = correct(&mut problem, &tour, &legs);
			// It can take longer than the table said. Then another one may be better.
			let solver = Solver::new(&problem, 0);
			let tour = solver.measure(tour.visits);
			let is_better = best.as_ref().is_none_or(|best| {
				let (new, old) = (solver.fits(&tour), solver.fits(&best.tour));
				new && (!old || tour.worth > best.tour.worth)
			});
			if tour.jumps.is_finite() && is_better {
				best = Some(Plotted { tour, legs });
			}
			if is_as_expected {
				return Ok((best, direct));
			}
		}
		self.is_cut_short |= best.is_none();
		Ok((best, direct))
	}

	/// The start, the stops and the end.
	fn way(&self, tour: &Tour) -> Vec<Place> {
		let visits = tour.visits.iter().map(|visit| self.spots[visit.spot].place);
		let end = tour.end.map(|end| self.ends[end].place);
		std::iter::once(self.from)
			.chain(visits)
			.chain(end)
			.collect()
	}

	fn answer(self, plotted: &Plotted, end: TourEnd, direct: Option<usize>) -> GrandTour {
		let Plotted { tour, legs } = plotted;
		let mut stops = Vec::new();
		let mut from = self.from;
		let mut leg = 0;
		let mut stop = |own: &End, role, visit: Option<&Visit>| {
			let plotted = legs.get(leg).and_then(|leg| match leg.way {
				Way::Jumps(jumps) => Some((whole(jumps), &leg.stops)),
				Way::None | Way::Unknown => None,
			});
			leg += 1;
			let jumps = plotted.map(|(jumps, _)| jumps);
			let jumps = jumps.unwrap_or_else(|| whole(self.guess(from, own.place)));
			from = own.place;
			#[expect(clippy::cast_precision_loss, reason = "a few hundred jumps")]
			let travel = self.pace.jump.value * jumps as f64;
			let spot = visit.map(|visit| (&self.spots[visit.spot], visit.tasks));
			let last = plotted.and_then(|(_, stops)| stops.last());
			TourStop {
				role,
				address: own.place.address.to_string(),
				name: own
					.name
					.clone()
					.or_else(|| last.and_then(|stop| stop.name.clone())),
				position_ly: own.place.position_ly,
				pinned: spot.is_some_and(|(spot, _)| self.is_pinned(spot)),
				tasks: spot.map_or_else(Vec::new, |(spot, tasks)| spot.tasks(tasks, &self.pace)),
				sell_at: own.market.clone(),
				jumps,
				route: plotted.map(|(_, stops)| stops.clone()),
				travel,
				stay: own.stay,
			}
		};
		let nothing = tour.visits.is_empty() && end != TourEnd::Destination || self.is_out_of_range;
		for visit in &tour.visits {
			let spot = &self.spots[visit.spot];
			let own = End {
				place: spot.place,
				name: spot.name.clone(),
				market: None,
				stay: spot.times[visit.tasks],
			};
			stops.push(stop(&own, StopRole::Visit, Some(visit)));
		}
		if let Some(at) = tour.end.filter(|_| !nothing) {
			let role = if end == TourEnd::Destination {
				StopRole::Destination
			} else {
				StopRole::Sell
			};
			stops.push(stop(&self.ends[at], role, None));
		}
		let mut time = Seconds::default();
		for stop in &stops {
			time += stop.travel + stop.stay;
		}
		let jumps = stops.iter().map(|stop| stop.jumps).sum();
		let budget = self.search.budget();
		let is_late = budget.is_some_and(|most| time.likely > most - self.search.reserve() + 1.0);
		let is_far = self.search.aim == TourAim::ScenicRoute
			&& direct.is_some_and(|direct| jumps > direct + usize::from(self.search.extra()));
		GrandTour {
			aim: self.search.aim,
			look_for: self.search.find(),
			start: TourStart {
				address: self.from.address.to_string(),
				position_ly: self.from.position_ly,
			},
			end,
			is_plotted: stops.iter().all(|stop| stop.route.is_some()),
			is_best_so_far: self.is_cut_short,
			is_out_of_range: self.is_out_of_range,
			is_over: is_late || is_far,
			jumps,
			direct_jumps: direct,
			time,
			budget_seconds: budget,
			reserve_seconds: self.search.reserve(),
			worth: Worth::of(&stops),
			pace: self.pace,
			choices: self.choices,
			stops,
		}
	}
}

/// Puts what the plotted routes take into the table. False if one takes longer than the
/// table said, or if there is no route for a leg.
fn correct(problem: &mut Problem, tour: &Tour, legs: &[Leg]) -> bool {
	let spots = problem.spots.len();
	let visits = tour.visits.iter().map(|visit| visit.spot + 1);
	let end = tour.end.map(|end| spots + 1 + end);
	let way: Vec<usize> = std::iter::once(0).chain(visits).chain(end).collect();
	let mut is_right = true;
	for (pair, leg) in way.windows(2).zip(legs) {
		let jumps = match leg.way {
			Way::Jumps(jumps) => jumps,
			Way::None => f64::INFINITY,
			// Nothing speaks against the estimate.
			Way::Unknown => continue,
		};
		let known = &mut problem.jumps[pair[0]][pair[1]];
		is_right &= jumps <= *known;
		*known = jumps;
	}
	is_right
}

fn estimate(problem: &Problem) -> Tour {
	Solver::new(problem, WORK / 4).solve()
}

#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "a number of jumps"
)]
fn whole(jumps: f64) -> usize {
	jumps.round() as usize
}

impl End {
	fn new(at: Place, station: &Value, pace: &Pace) -> Self {
		let arrival_ls = station["arrival_ls"].as_f64();
		Self {
			place: at,
			name: spots::string(&station["system"]["name"]),
			stay: pace.cruise(arrival_ls.unwrap_or(1000.0)) + Pace::sell(),
			market: Some(Market {
				id: spots::string(&station["id"]),
				name: spots::string(&station["name"]),
				kind: spots::string(&station["type"]),
				arrival_ls,
				largest_pad: spots::string(&station["largest_pad"]),
				updated_at: spots::string(&station["updated_at"]),
			}),
		}
	}
}

impl Worth {
	fn of(stops: &[TourStop]) -> Self {
		let mut sum = Self::default();
		for task in stops.iter().flat_map(|stop| &stop.tasks) {
			match task {
				Task::Map {
					credits,
					maybe_first,
					..
				} => {
					sum.credits += credits;
					sum.planets_to_map += 1;
					sum.maybe_first_maps += usize::from(*maybe_first);
				}
				Task::Land { .. } => sum.maybe_first_footfalls += 1,
				Task::Find { missing, .. } => {
					sum.systems_to_scan += 1;
					sum.missing_bodies += missing.unwrap_or(0);
				}
			}
		}
		sum
	}
}

/// Where systems are that a request names by address, with their names.
async fn places(
	db: &mut PgConnection,
	addresses: Vec<i64>,
) -> Result<Vec<(Place, Option<String>)>> {
	let rows: Vec<(i64, f32, f32, f32, Option<String>)> = sqlx::query_as(
		"SELECT s.address, s.x, s.y, s.z, galaxy.system_name(s.address, s.region, s.name)
		FROM galaxy.system AS s WHERE s.address = ANY($1)",
	)
	.bind(addresses)
	.fetch_all(db)
	.await?;
	Ok(rows
		.into_iter()
		.map(|(address, x, y, z, name)| {
			let place = Place {
				address,
				position_ly: [x, y, z].map(f64::from),
			};
			(place, name)
		})
		.collect())
}
