//! A tour for the time that a player has: what to do, where, in which order and how to
//! get there.
//!
//! It looks for things to do near the start or along the way, estimates what each takes
//! at the commander's own pace, and puts the best of them into the time. Then it plots
//! the jumps between them and corrects the plan with what they really take. The answer is
//! a good tour, not proof of the best one. See `docs/GRAND-TOUR.md`.
use crate::{
	Measurement, Near, ObservationTime, Pad, Place, Refused, RouteRules, RouteStop, SearchError,
	StationFacts, StationId, StationSearch, find_stations, refuse, refuse_unless,
};
use anyhow::Result;
use edd_galaxy_model::address::SystemAddress;
use plan::{MOST_VISITS, Problem, Solver, Tour, Visit};
use serde::{Deserialize, Serialize};
use sights::Section;
use spots::{Look, Spot, Spots};
use sqlx::PgConnection;
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};
use ways::{Leg, Way};

mod firsts;
mod pace;
mod plan;
mod sights;
mod spots;
#[cfg(test)]
mod tests;
mod ways;

pub use pace::{MapSample, Pace, PaceSamples, Rate, Seconds};
pub use sights::Sight;
pub use spots::{Gap, Task, TaskBody};

/// The usual time for [`plan_tour`], 14 seconds.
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
/// How far to look for stars that nobody has scanned, in light-years from the start. They
/// are far from where most players are, and more of them are in some directions.
const RINGS: [f64; 4] = [300.0, 500.0, 700.0, 900.0];
/// How far around a point to look for them, and how many times as much space that is as
/// what a sample has.
const CLUSTER: f64 = 50.0;
const CLUSTER_OF_SAMPLE: usize = 4;
/// So many of the best samples are looked at.
const CLUSTERS: usize = 3;
/// About how long it takes to jump to the next one and scan it.
const NEXT_UNSCANNED: f64 = 150.0;
/// The longest part of the way in which one search looks for sights, in light-years.
const SECTION: f64 = 150.0;
/// How far off the way a place can be, for each jump that the player allows.
const DETOUR: f64 = 0.7;
/// The kinds of sights come before the parts of the way in the groups of a plan.
const KINDS_OF_SIGHTS: usize = 16;
/// Places between which real jumps are counted, with the start and the ends, and stops to
/// choose from if they are far apart.
const MOST_PLACES: usize = 64;
const SHORTLIST_FAR: usize = 32;
const FAR: f64 = 1000.0;
/// One more sight has to be worth so much beside the others, or it is only more of the same.
const LEAST_SIGHT: f64 = 1.5;
/// A plan that has so much of what the first look promised needs no other try.
const NEARLY_ALL: f64 = 0.95;
/// If a tour is full and so much of the time is left, the player should know.
const MUCH_LEFT: f64 = 0.15;
/// Stations to choose the end from.
const MOST_ENDS: usize = 8;
/// How much of the range a jump uses before the real ones are known.
const USED_RANGE: f64 = 0.85;
/// How often routes are plotted before a plan is good enough.
const PLOTS: usize = 4;
/// Comparisons of the first plan and of each that corrects it.
const WORK: u32 = 1_000_000;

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

/// What a tour looks for.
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
	/// New bodies and footfalls together.
	Firsts,
	/// Rare stars, living worlds, rings, close pairs and life. Of each some, and not all
	/// in one place.
	Sights,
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
	/// What the tour is for. It decides what counts and where the tour ends, if the
	/// request does not say it.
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
	/// What counts. If left out, credits for a `payday`, firsts for `first_light`, and
	/// sights for a `scenic_route`. A `payday` is for credits only, and only a
	/// `scenic_route` can be for sights.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub look_for: Option<Find>,
	/// Whether to end where the data can be sold. If left out, a `payday` without
	/// `to_system` does, and other tours do not. It cannot be true together with
	/// `to_system`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub sell: Option<bool>,
	/// The smallest pad that the ship can use, for the end.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_pad: Option<Pad>,
	/// Nothing to do that is farther from the arrival star, in light-seconds, 10000 if
	/// left out.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_arrival_ls: Option<f32>,
	/// Stops of an earlier plan in the order to keep, at most 60. Others can come between
	/// them.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub stops: Vec<AskedStop>,
	/// Addresses of systems to leave out, at most 60.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub dropped: Vec<String>,
}

/// What the caller knows of the commander from their own journal.
///
/// The default is a commander of whom nothing is known. The plan then goes by guesses for
/// the time, and treats nothing as done.
#[derive(Clone, Debug, Default)]
pub struct Traveler {
	/// How long things took them.
	pub pace: PaceSamples,
	/// What is not new to them.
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

/// What a stop of a tour is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopRole {
	/// To do something there.
	Visit,
	/// To sell the data, at the end.
	Sell,
	/// The system in which the request wants to end.
	Destination,
}

/// A place to sell data.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Market {
	/// The market ID of the station.
	pub id: StationId,
	/// The name of the station. Null if nobody reported it.
	pub name: Option<String>,
	/// The type of the station, for example `coriolis`. Null if nobody reported it.
	#[serde(rename = "type")]
	pub kind: Option<String>,
	/// Light-seconds from the arrival star. Null if nobody reported it.
	pub arrival_ls: Option<f64>,
	/// The largest pad there. Null if nobody knows.
	pub largest_pad: Option<Pad>,
	/// The most recent report from the station.
	pub updated_at: ObservationTime,
}

/// One system of a tour, how to get there and what to do.
#[derive(Clone, Debug, Serialize)]
pub struct TourStop {
	/// What the stop is for.
	pub role: StopRole,
	/// The address of the system, as a decimal string.
	pub address: String,
	/// The name of the system. Null if it is not known.
	pub name: Option<String>,
	/// Light-years from Sol as `[x, y, z]`.
	pub position_ly: [f64; 3],
	/// Whether the request said that the stop has to be in the tour.
	pub pinned: bool,
	/// What to do there, in the order in which to do it.
	pub tasks: Vec<Task>,
	/// The station at which to sell. Only a [`StopRole::Sell`] has one.
	pub sell_at: Option<Market>,
	/// Jumps from the stop before. An estimate if `route` is null.
	pub jumps: usize,
	/// The stops of the plotted route to here, this one included.
	pub route: Option<Vec<RouteStop>>,
	/// The time of the jumps to here.
	pub travel: Seconds,
	/// The time for the tasks, or to fly to the station and sell.
	pub stay: Seconds,
}

/// What a tour could bring. Everything about being the first is a chance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Worth {
	/// The estimate for planets to scan and map, if others already did both.
	pub credits: i64,
	/// Planets to map in the tour.
	pub planets_to_map: usize,
	/// Those of which a report said that nobody had mapped them.
	pub maybe_first_maps: usize,
	/// Systems that lack bodies in the public reports. Of some of them nobody has
	/// reported any body, and of others it is known how many are missing.
	pub systems_to_scan: usize,
	/// Those of which nobody has reported any body.
	pub unscanned_systems: usize,
	/// Bodies that are known to be missing in the others, added up.
	pub missing_bodies: u32,
	/// Planets to land on of which a report said that nobody had walked there.
	pub maybe_first_footfalls: usize,
	/// Sights to look at.
	pub sights: usize,
}

/// A tour that was planned: where to go, what to do there, and how long it may take.
#[derive(Clone, Debug, Serialize)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "they are independent answers about one plan"
)]
pub struct GrandTour {
	/// What the tour is for, as asked.
	pub aim: TourAim,
	/// What counted, as asked or as the aim decides.
	pub look_for: Find,
	/// Where it begins.
	pub start: TourStart,
	/// The stops in their order. Can be empty, for example if there is nothing to do
	/// within the range.
	pub stops: Vec<TourStop>,
	/// Where it ends.
	pub end: TourEnd,
	/// Whether every leg has a plotted route. If not, some jumps are estimates.
	pub is_plotted: bool,
	/// Whether planning ended early, so that another try can give a better tour. If false,
	/// the planner did all its work, but nothing proves that the tour is the best.
	pub is_best_so_far: bool,
	/// Whether the time was up before everything around was looked at. Then there can be
	/// more to do.
	pub is_search_cut_short: bool,
	/// Whether the tour has as many stops as it can, at most 60, and more than 15 percent of
	/// the time is left. Then the next one can begin where it ends.
	pub is_full: bool,
	/// Whether no route within the range leads to the destination, to a pinned stop, or to
	/// anything that there is to do. Then there are no stops.
	pub is_out_of_range: bool,
	/// Whether the tour takes longer than the time without the reserve, or more jumps than
	/// asked for. Mostly that is because of the pinned stops or the way to the destination.
	pub is_over: bool,
	/// All jumps of the tour.
	pub jumps: usize,
	/// The jumps of the plotted way to the destination without any stop. None without a
	/// destination, and if that way could not be plotted. Then nobody knows how many jumps
	/// the stops add.
	pub direct_jumps: Option<usize>,
	/// The time for the whole tour, jumps and stops.
	pub time: Seconds,
	/// The time that was asked for, in seconds. Null if the request gave none.
	pub budget_seconds: Option<f64>,
	/// How much of that time is kept for what goes wrong, in seconds. A `payday` keeps a
	/// tenth, and the others nothing.
	pub reserve_seconds: f64,
	/// What the tour could bring.
	pub worth: Worth,
	/// How fast the plan takes the commander to be.
	pub pace: Pace,
	/// How many systems with something to do there were to choose from.
	pub choices: usize,
}

/// Where a tour begins.
#[derive(Clone, Debug, Serialize)]
pub struct TourStart {
	/// The address of the system, as a decimal string.
	pub address: String,
	/// Light-years from Sol as `[x, y, z]`.
	pub position_ly: [f64; 3],
}

impl TourSearch {
	/// Checks what can be checked without the database. [`plan_tour`] does it too.
	///
	/// # Errors
	/// Returns [`crate::Refused`] if the request makes no sense, for example if it needs
	/// a time or a destination and has none.
	pub fn check(&self) -> Result<(), Refused> {
		let is_scenic = self.aim == TourAim::ScenicRoute;
		refuse_unless!(
			self.to_system.is_some() || !is_scenic,
			"a scenic_route needs to_system"
		);
		refuse_unless!(
			self.minutes.is_some() || is_scenic,
			"give the minutes to play"
		);
		refuse_unless!(
			self.minutes.is_none_or(|time| (10..=1440).contains(&time)),
			"minutes must be 10 to 1440"
		);
		refuse_unless!(
			self.extra_jumps.is_none() || is_scenic,
			"extra_jumps is only for a scenic_route"
		);
		refuse_unless!(
			self.extra_jumps.is_none_or(|jumps| jumps <= 200),
			"extra_jumps must be 0 to 200"
		);
		refuse_unless!(
			self.aim != TourAim::Payday || self.find() == Find::Credits,
			"a payday looks for credits only"
		);
		refuse_unless!(
			is_scenic || self.find() != Find::Sights,
			"only a scenic_route looks for sights"
		);
		refuse_unless!(
			self.to_system.is_none() || self.sell != Some(true),
			"give either to_system or sell"
		);
		refuse_unless!(
			self.max_arrival_ls
				.is_none_or(|most| (1.0..=10_000_000.0).contains(&most)),
			"max_arrival_ls must be 1 to 10000000"
		);
		refuse_unless!(
			self.stops.len() <= MOST_VISITS && self.dropped.len() <= MOST_DROPPED,
			"give at most {MOST_VISITS} stops and {MOST_DROPPED} dropped systems"
		);
		let mut seen = HashSet::new();
		for stop in &self.stops {
			refuse_unless!(
				seen.insert(address(&stop.address)?),
				"a system can be one stop only"
			);
		}
		for dropped in &self.dropped {
			address(dropped)?;
		}
		self.rules.check()
	}

	fn find(&self) -> Find {
		self.look_for.unwrap_or(match self.aim {
			TourAim::Payday => Find::Credits,
			TourAim::FirstLight => Find::Firsts,
			TourAim::ScenicRoute => Find::Sights,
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

	/// How many stops there can be. A look at every second star is enough on a way.
	fn most_visits(&self, direct: f64) -> usize {
		if self.find() == Find::Sights {
			whole((direct / 2.0).clamp(4.0, 24.0))
		} else {
			MOST_VISITS
		}
	}

	fn extra(&self) -> u16 {
		self.extra_jumps.unwrap_or(10)
	}
}

fn address(text: &str) -> Result<i64, Refused> {
	let address = text
		.parse()
		.ok()
		.and_then(SystemAddress::from_i64)
		.map(SystemAddress::to_i64);
	address.ok_or_else(|| refuse(format!("{text:?} is not the address of a system")))
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
	let squares = a.iter().zip(b).map(|(a, b)| (a - b).powi(2));
	squares.sum::<f64>().sqrt()
}

/// Plans a tour for the time that a player has: what to do, where, in which order and how
/// to get there.
///
/// It looks for things to do near the start, or along the way to `to`. It estimates what
/// each takes at the pace of the commander and puts the best of them into the time. Then
/// it plots the jumps between them and corrects the plan. The answer is a good tour, not
/// proof of the best one.
///
/// `from` and `to` are the systems of the request, which the caller looks up with
/// [`locate`](crate::locate). `traveler` is what the caller knows of the commander. A
/// good value for `time` is [`TOUR_TIME`]. When the time is up, the plan says what it
/// lacks, for example with [`GrandTour::is_best_so_far`].
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the database fails.
pub async fn plan_tour(
	db: &mut PgConnection,
	search: &TourSearch,
	from: Place,
	to: Option<Place>,
	traveler: Traveler,
	time: Duration,
) -> Result<GrandTour, SearchError> {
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
		direct: None,
		is_cut_short: false,
		is_search_cut_short: false,
		is_out_of_range: false,
	};
	planner.plot_direct().await?;
	if !planner.is_out_of_range {
		planner.look().await?;
	}
	Ok(planner.run().await?)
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
	/// The plotted way to the destination without any stop.
	direct: Option<Leg>,
	/// A leg or the plan was not worked out to its end.
	is_cut_short: bool,
	/// Not everything around was looked at.
	is_search_cut_short: bool,
	is_out_of_range: bool,
}

/// A tour and what was plotted of it.
#[derive(Default)]
struct Plotted {
	tour: Tour,
	legs: Vec<Leg>,
}

impl Plotted {
	/// Legs whose jumps are only an estimate.
	fn unknown_legs(&self) -> usize {
		let known = self.legs.iter().filter(|leg| leg.way != Way::Unknown);
		let all = self.tour.visits.len() + usize::from(self.tour.end.is_some());
		all.saturating_sub(known.count())
	}
}

impl Planner<'_> {
	/// Plots the way to the destination, because the detours are measured by it.
	async fn plot_direct(&mut self) -> Result<()> {
		let Some(to) = self.to else {
			return Ok(());
		};
		let time = self.clock.until(0.25);
		if time < Duration::from_millis(100) {
			return Ok(());
		}
		let legs = ways::plot(self.db, &[self.from, to], &self.search.rules, time).await?;
		self.direct = legs.into_iter().next();
		self.is_out_of_range = self.direct.as_ref().map(|leg| leg.way) == Some(Way::None);
		Ok(())
	}

	fn direct_jumps(&self) -> Option<f64> {
		match self.direct.as_ref()?.way {
			Way::Jumps(jumps) => Some(jumps),
			Way::None | Way::Unknown => None,
		}
	}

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
		match look.find {
			Find::Credits | Find::Footfalls => self.look_for_bodies(&mut spots, &look).await?,
			Find::NewBodies | Find::Firsts => self.look_for_firsts(&mut spots, &look).await?,
			Find::Sights => {
				self.look_for_sights(&mut spots, &look).await?;
				// The player sees these two anyway.
				for place in [Some(self.from), self.to].into_iter().flatten() {
					spots.found.remove(&place.address.to_i64());
				}
			}
		}
		self.look_at_asked(&mut spots, &look).await?;
		for dropped in &self.search.dropped {
			spots.found.remove(&address(dropped)?);
		}
		self.is_search_cut_short |= spots.is_cut_short;
		self.spots = spots
			.found
			.into_values()
			.filter(|spot| !spot.tasks.is_empty() || self.is_pinned(spot))
			.collect();
		self.choices = self.spots.len();
		Ok(())
	}

	/// The time for one of so many searches that are left. The first one can be the most
	/// work, and later ones are for what it lacks. None if it is up.
	fn share(&self, searches: usize) -> Option<Duration> {
		let left = self.clock.until(0.45);
		let share = u32::try_from(searches.clamp(1, 3)).unwrap_or(1);
		(left >= Duration::from_millis(100)).then(|| left / share)
	}

	async fn look_for_bodies(&mut self, spots: &mut Spots, look: &Look<'_>) -> Result<()> {
		let areas = self.areas();
		let count = areas.len();
		for (number, (near, is_needed)) in areas.into_iter().enumerate() {
			if !is_needed && spots.found.len() >= ENOUGH {
				break;
			}
			let Some(time) = self.share(count - number) else {
				spots.is_cut_short = true;
				break;
			};
			spots.look_for_bodies(self.db, look, &near, time).await?;
		}
		Ok(())
	}

	/// Looks for stars that nobody has scanned: near the start or along the way, and if that
	/// is too few for the time, where samples in all directions promise the most.
	async fn look_for_firsts(&mut self, spots: &mut Spots, look: &Look<'_>) -> Result<()> {
		let budget = self.search.budget().unwrap_or(3600.0);
		let wanted = whole(budget / NEXT_UNSCANNED).clamp(4, MOST_VISITS);
		let mut areas: Vec<_> = self.areas().into_iter().map(|(near, _)| near).collect();
		if self.to.is_none() {
			areas.truncate(1);
		}
		let mut best = (0, self.from.position_ly);
		for (number, near) in areas.iter().enumerate() {
			let near = around(near.center, near.radius_ly.min(2.0 * CLUSTER));
			let Some(time) = self.share(areas.len() - number + 1) else {
				break;
			};
			let count = spots.look_for_unscanned(self.db, look, &near, time).await?;
			if count > best.0 {
				best = (count, near.center);
			}
		}
		if self.to.is_none()
			&& best.0 < wanted
			&& let Some(time) = self.share(2)
		{
			for center in self.promising(budget, time).await? {
				let Some(time) = self.share(2).filter(|_| best.0 < wanted) else {
					break;
				};
				let near = around(center, CLUSTER);
				let count = spots.look_for_unscanned(self.db, look, &near, time).await?;
				if count > best.0 {
					best = (count, center);
				}
			}
		}
		if look.find == Find::Firsts {
			let mut centers: Vec<_> = areas.iter().map(|near| near.center).collect();
			if !centers.contains(&best.1) {
				centers.push(best.1);
			}
			for (number, center) in centers.iter().enumerate() {
				let near = around(*center, 2.0 * CLUSTER);
				let Some(time) = self.share(centers.len() - number + 1) else {
					break;
				};
				spots.look_for_bodies(self.db, look, &near, time).await?;
			}
		}
		// Counting the bodies of every system around takes long, so it is for when little
		// else was found.
		if spots.found.len() < wanted
			&& let Some(time) = self.share(1)
		{
			let near = around(self.from.position_ly, CLUSTER);
			spots.look_for_missing(self.db, look, &near, time).await?;
		}
		spots.is_cut_short |= self.share(1).is_none();
		Ok(())
	}

	/// Where samples have the most unscanned stars for the time that is left after the way
	/// there, the best first.
	async fn promising(&mut self, budget: f64, time: Duration) -> Result<Vec<[f64; 3]>> {
		let jump = self.pace.jump.value.likely / self.search.rules.jump_range_ly / USED_RANGE;
		// A third of the time to get there, at most.
		let rings = RINGS.iter().filter(|ring| **ring * jump <= budget / 3.0);
		let points: Vec<_> = rings
			.flat_map(|ring| directions(self.from.position_ly, *ring))
			.collect();
		let Some(counts) = firsts::sample(self.db, &points, time).await? else {
			self.is_search_cut_short = true;
			return Ok(Vec::new());
		};
		let stops = |point: &[f64; 3], count: usize| {
			let left = budget - distance(self.from.position_ly, *point) * jump;
			(count * CLUSTER_OF_SAMPLE).min(whole(left / NEXT_UNSCANNED))
		};
		let mut best: Vec<_> = points.into_iter().zip(counts).collect();
		best.retain(|(_, count)| *count > 0);
		// The nearest ones are first, and stay so if others are only as good.
		best.sort_by_key(|(point, count)| std::cmp::Reverse(stops(point, *count)));
		best.truncate(CLUSTERS);
		Ok(best.into_iter().map(|(point, _)| point).collect())
	}

	/// Looks for sights along the way, one kind after the other, so that no part of the way
	/// is left out if the time is up.
	async fn look_for_sights(&mut self, spots: &mut Spots, look: &Look<'_>) -> Result<()> {
		let sections = self.sections();
		let widest = self.widest();
		let count = sections.len() * sights::KINDS.len();
		let mut number = 0;
		for kind in sights::KINDS {
			for section in &sections {
				let Some(time) = self.share(count - number) else {
					spots.is_cut_short = true;
					return Ok(());
				};
				let what = (kind, section, widest);
				spots.look_for_sights(self.db, look, what, time).await?;
				number += 1;
			}
		}
		Ok(())
	}

	/// How far off the way a sight can be.
	fn widest(&self) -> f64 {
		let jumps = f64::from(self.search.extra().max(1)) / 2.0;
		jumps * self.search.rules.jump_range_ly * DETOUR
	}

	/// The parts of the way, all of it if it is short.
	fn sections(&self) -> Vec<Section> {
		let from = self.from.position_ly;
		let to = self.to.map_or(from, |to| to.position_ly);
		let length = distance(from, to);
		let count = whole((length / SECTION).ceil()).clamp(1, POINTS);
		#[expect(clippy::cast_precision_loss, reason = "a few parts")]
		let part = |place: usize| {
			let middle = (place as f64 + 0.5) / count as f64;
			let half = (0.5 / count as f64).min(SECTION / 2.0 / length.max(1.0));
			let at = |share| [0, 1, 2].map(|axis| from[axis] + share * (to[axis] - from[axis]));
			Section {
				from: at(middle - half),
				to: at(middle + half),
			}
		};
		(0..count).map(part).collect()
	}

	fn is_pinned(&self, spot: &Spot) -> bool {
		let asked = self.asked.get(&spot.place.address.to_i64());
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
			let time = self.clock.until(0.5).min(Duration::from_millis(500));
			if time >= Duration::from_millis(50) {
				self.look_here(spots, look, place.position_ly, time).await?;
			}
			let bare = || Spot::bare(place, name);
			spots
				.found
				.entry(place.address.to_i64())
				.or_insert_with(bare);
		}
		Ok(())
	}

	async fn look_here(
		&mut self,
		spots: &mut Spots,
		look: &Look<'_>,
		here: [f64; 3],
		time: Duration,
	) -> Result<()> {
		let near = around(here, 0.5);
		if matches!(look.find, Find::NewBodies | Find::Firsts) {
			spots.look_for_unscanned(self.db, look, &near, time).await?;
			spots.look_for_missing(self.db, look, &near, time).await?;
		}
		if look.find == Find::Sights {
			let here = Section {
				from: here,
				to: here,
			};
			for kind in sights::KINDS {
				let what = (kind, &here, 0.5);
				spots.look_for_sights(self.db, look, what, time).await?;
			}
		} else if look.find != Find::NewBodies {
			spots.look_for_bodies(self.db, look, &near, time).await?;
		}
		Ok(())
	}

	async fn run(mut self) -> Result<GrandTour> {
		if self.is_out_of_range {
			return Ok(self.answer(&Plotted::default(), TourEnd::Destination));
		}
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
		let mut plotted = self.plot().await?;
		// Real routes can be longer than they looked.
		let is_empty = plotted
			.as_ref()
			.is_none_or(|plotted| plotted.tour.visits.is_empty());
		if is_empty && end == TourEnd::Sells {
			self.ends.clear();
			end = TourEnd::NowhereToSell;
			plotted = self.plot().await?;
		}
		Ok(self.answer(&plotted.unwrap_or_default(), end))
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
		self.is_search_cut_short |= !found.search_complete && found.rows.is_empty();
		let before = self.ends.len();
		for row in &found.rows {
			let Some(own) = End::new(&row.station, &self.pace) else {
				continue;
			};
			let same = |end: &&mut End| end.place.address == own.place.address;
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
			let asked = self.asked.get(&spot.place.address.to_i64());
			plan::Spot {
				steps: spot.steps(),
				pinned: asked.is_some_and(|(_, pinned)| *pinned),
				order: asked.map(|(place, _)| *place),
				banned: false,
				groups: self.groups(spot),
			}
		});
		// If the way could not be plotted, this is no more than a guess.
		let direct = self
			.direct_jumps()
			.unwrap_or_else(|| jumps[0].last().copied().unwrap_or_default());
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
			most_visits: self.search.most_visits(direct),
			least_worth: if self.search.find() == Find::Sights {
				LEAST_SIGHT
			} else {
				0.0
			},
			jumps,
		}
	}

	/// What a stop has in common with others: the kind of sight, and the part of the way.
	fn groups(&self, spot: &Spot) -> Vec<usize> {
		let Some((sight, to)) = spot.sight().zip(self.to) else {
			return Vec::new();
		};
		let way = Section {
			from: self.from.position_ly,
			to: to.position_ly,
		};
		vec![
			sight as usize,
			KINDS_OF_SIGHTS + way.part(spot.place.position_ly, POINTS),
		]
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
		// More to choose from than three for each stop only takes time.
		let room = (MOST_PLACES - 1 - self.ends.len()).min(problem.most_visits * 3);
		let most = if self.extent() > FAR {
			SHORTLIST_FAR.max(self.asked.len()).min(room)
		} else {
			room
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
	async fn plot(&mut self) -> Result<Option<Plotted>> {
		let places = self.places(true);
		if places.len() < 2 {
			return Ok(Some(Plotted::default()));
		}
		let rules = &self.search.rules;
		let table = ways::count(self.db, &places, rules, self.clock.until(0.75)).await?;
		// The first one is no way at all.
		let mut goals = table[0][1..].iter().take(self.spots.len());
		self.is_out_of_range =
			self.to.is_none() && !self.spots.is_empty() && goals.all(|way| *way == Way::None);
		let row = |(from, row): (usize, &Vec<Way>)| -> Vec<f64> {
			let jumps = |(to, way): (usize, &Way)| match *way {
				Way::Jumps(jumps) => jumps,
				Way::None => f64::INFINITY,
				// A guess is better than nothing.
				Way::Unknown => self.guess(places[from], places[to]) * 1.3,
			};
			row.iter().enumerate().map(jumps).collect()
		};
		let mut jumps: Vec<Vec<f64>> = table.iter().enumerate().map(row).collect();
		if let Some(direct) = self.direct_jumps() {
			jumps[0][places.len() - 1] = direct;
		}
		let mut problem = self.problem(jumps, true);
		let mut best: Option<Plotted> = None;
		for _ in 0..PLOTS {
			let mut solver = Solver::new(&problem, WORK);
			let tour = solver.solve();
			self.is_cut_short |= solver.is_cut_short();
			if !tour.jumps.is_finite() {
				self.is_out_of_range |= best.is_none();
				return Ok(self.within_limits(&problem, best));
			}
			// What the player insists on is worth a plan, even if it takes too long.
			let is_a_must = problem.has_pins() || self.to.is_some();
			if !solver.fits(&tour) && !is_a_must {
				return Ok(best);
			}
			let hoped = tour.worth;
			let stops = self.way(&tour);
			let time = self.clock.until(0.97);
			if stops.len() < 2 || time < Duration::from_millis(200) {
				let legs = Vec::new();
				if best.is_none() {
					self.is_cut_short |= stops.len() > 1;
					best = Some(Plotted { tour, legs });
				}
				break;
			}
			let legs = ways::plot(self.db, &stops, rules, time).await?;
			let is_as_expected = correct(&mut problem, &tour, &legs);
			// It can take longer than the table said. Then another one may be better.
			let solver = Solver::new(&problem, 0);
			let tour = solver.measure(tour.visits);
			let new = self.cut(&solver, Plotted { tour, legs });
			let is_better = best.as_ref().is_none_or(|best| {
				let (fits, old) = (solver.fits(&new.tour), solver.fits(&best.tour));
				let is_as_sure = new.unknown_legs() <= best.unknown_legs();
				fits && (!old || is_as_sure && new.tour.worth > best.tour.worth)
			});
			if new.tour.jumps.is_finite() && is_better {
				best = Some(new);
			}
			let is_good = best.as_ref().is_some_and(|best| {
				solver.fits(&best.tour) && best.tour.worth >= NEARLY_ALL * hoped
			});
			if is_as_expected || is_good {
				break;
			}
		}
		let is_open = |best: &Plotted| best.unknown_legs() > 0;
		self.is_cut_short |= best.as_ref().is_none_or(is_open);
		Ok(self.within_limits(&problem, best))
	}

	/// Leaves out the last stops of a tour that takes too long, if it ends anywhere. The
	/// routes to the others stay as they are.
	fn cut(&self, solver: &Solver<'_>, mut plotted: Plotted) -> Plotted {
		let is_needed = |visit: &Visit| self.is_pinned(&self.spots[visit.spot]);
		while self.ends.is_empty()
			&& !solver.fits(&plotted.tour)
			&& !plotted.tour.visits.iter().any(is_needed)
			&& plotted.tour.visits.pop().is_some()
		{
			plotted.tour = solver.measure(plotted.tour.visits);
			plotted.legs.truncate(plotted.tour.visits.len());
		}
		plotted
	}

	/// The straight way, if every plan turned out longer than the player allows. What is
	/// pinned stays all the same.
	fn within_limits(&self, problem: &Problem, best: Option<Plotted>) -> Option<Plotted> {
		let solver = Solver::new(problem, 0);
		let is_fine = |plotted: &Plotted| solver.fits(&plotted.tour);
		if problem.has_pins() || best.as_ref().is_some_and(is_fine) {
			return best;
		}
		if self.direct_jumps().is_some() {
			return Some(Plotted {
				tour: solver.measure(Vec::new()),
				legs: self.direct.iter().cloned().collect(),
			});
		}
		best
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

	fn answer(self, plotted: &Plotted, end: TourEnd) -> GrandTour {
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
		let direct = self.direct_jumps().map(whole);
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
			is_search_cut_short: self.is_search_cut_short,
			is_full: self.is_full(tour, time.likely),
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

impl Planner<'_> {
	/// Whether the tour can't have more stops, although there is much time left and more
	/// to do.
	fn is_full(&self, tour: &Tour, seconds: f64) -> bool {
		let most = MOST_VISITS.min(self.spots.len());
		self.search.budget().is_some_and(|budget| {
			let limit = budget - self.search.reserve();
			limit - seconds > MUCH_LEFT * budget
		}) && self.search.find() != Find::Sights
			&& tour.visits.len() >= most
			&& self.choices > tour.visits.len()
	}
}

/// So much around a point. A search answers with 100 rows at most.
const fn around(center: [f64; 3], radius_ly: f64) -> Near {
	Near {
		center,
		radius_ly,
		limit: 100,
	}
}

/// The points so far from this one on both sides of each axis.
fn directions(from: [f64; 3], distance: f64) -> impl Iterator<Item = [f64; 3]> {
	(0..6).map(move |side| {
		let mut at = from;
		at[side / 2] += if side % 2 == 0 { distance } else { -distance };
		at
	})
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
	Solver::new(problem, WORK / 5).solve()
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
	/// `None` if the system of the station is unknown.
	fn new(station: &StationFacts, pace: &Pace) -> Option<Self> {
		let system = station.system.as_ref()?;
		let arrival_ls = station.arrival_ls.as_ref().map(Measurement::get);
		Some(Self {
			place: system.place(),
			name: system.name.clone(),
			stay: pace.cruise(arrival_ls.unwrap_or(1000.0)) + Pace::sell(),
			market: Some(Market {
				id: station.id,
				name: station.name.clone(),
				kind: station.station_type.clone(),
				arrival_ls,
				largest_pad: station.largest_pad,
				updated_at: station.updated_at.clone(),
			}),
		})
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
				Task::See { .. } => sum.sights += 1,
				Task::Find { state, missing, .. } => {
					sum.systems_to_scan += 1;
					sum.unscanned_systems += usize::from(*state == Gap::Unscanned);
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
	rows.into_iter()
		.map(|(address, x, y, z, name)| {
			crate::place::at(address, x, y, z).map(|place| (place, name))
		})
		.collect()
}
