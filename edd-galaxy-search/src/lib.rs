//! Searches in the public catalog of the galaxy: systems, bodies, stations, markets and
//! routes.
//!
//! The **catalog** is the PostgreSQL schema `galaxy`. It has what players reported about
//! the galaxy of the game. `edd-galaxy-store` creates and fills it, and this crate only
//! reads it. A caller passes a request and a connection, and gets rows that can go to a
//! client as JSON. Who may ask, HTTP and MCP are not part of this crate. The *material
//! catalog* of `edd-catalog` is another store, and the documentation of the program
//! `eddington` explains both.
//!
//! Before the first search, check with [`is_ready`] that the schema is there.
//!
//! # Which search answers which question
//!
//! These searches look around a point. Each has its own filter type, and [`SearchKind`]
//! names them.
//!
//! | Question | Function |
//! |---|---|
//! | Which systems are like this? | [`find_systems`] |
//! | Which stars, planets and moons are like this? | [`find_bodies`] |
//! | Which stations have this service, module or ship? | [`find_stations`] |
//! | Where can I buy or sell a commodity? | [`find_markets`] |
//! | What should I trade between two stations? | [`find_trades`] |
//! | Where are hotspots to mine, and who buys the mineral? | [`search_hotspots`] |
//! | Where can I collect raw materials? | [`search_materials`] |
//! | Which fleet carriers trade what is collected on foot? | [`find_carrier_materials`] |
//! | What changed in population, influence and prices? | [`find_changes`] |
//! | Which systems would make a good colony? | [`find_colonies`] |
//! | Where can I help a power or a minor faction? | [`find_opportunities`] |
//!
//! The *opportunities* of this crate are about politics. Those of `edd-exploration` are
//! bodies that are worth a visit.
//!
//! Others do not take a point and a filter:
//!
//! - **One known thing:** [`read_systems`] and [`read_system`] read a system with its
//!   bodies and stations, [`read_station`] and [`read_station_facts`] a station, and
//!   [`read_history`] how one of them changed.
//! - **Many systems at once:** [`read_batch`] reads a few facts about each, and
//!   [`read_catalog`] how completely each is surveyed.
//! - **Names:** [`locate`] finds the system that a name or address means.
//!   [`find_by_name`] and [`find_names`] suggest names while somebody types.
//!   [`find_in_area`] lists the systems on a part of the map. [`list_terms`] lists the
//!   words that filters know.
//! - **Ways:** [`plot_route`] and [`plot_legs`] look for a route, [`count_jumps`] for the
//!   jumps between several systems. [`plan_tour`] plans what to do in the time that a
//!   player has.
//! - **What is missing:** [`find_gaps`] lists systems that probably exist and that nobody
//!   reported. [`boxel_estimate::estimate_missing`] estimates how many there are. A
//!   *boxel* is one of the cubes into which the game divides the galaxy, a
//!   [`Cube`](edd_galaxy_model::address::Cube) in the code.
//!
//! # How to run a search near a point
//!
//! 1. Read the request. [`Around`] is the form in which clients send it: a place, a
//!    radius, a limit and the filter.
//! 2. Check it with [`Around::validated_origin`], before anything uses the database.
//! 3. Get the position. [`SearchOrigin`] says how the request names it. For a system use
//!    [`locate`]. Where the commander is, the caller has to know.
//! 4. Make a [`Near`] with [`Around::near`].
//! 5. Call the function with the filter, the [`Near`] and a time limit such as
//!    [`DEFAULT_TIME`].
//!
//! ```
//! use edd_galaxy_search::{
//!     Around, BodySearch, DEFAULT_TIME, Found, ResolvedBodySearch, SearchError, SearchOrigin,
//!     find_bodies, locate,
//! };
//!
//! async fn answer(
//!     db: &mut sqlx::PgConnection,
//!     request: &Around<BodySearch>,
//!     commander_at: [f64; 3],
//! ) -> Result<Option<Found>, SearchError> {
//!     let center = match request.validated_origin()? {
//!         SearchOrigin::Coordinates(center) => center,
//!         SearchOrigin::NamedSystem(name) => match locate(db, name).await? {
//!             Some(place) => place.position_ly,
//!             None => return Ok(None),
//!         },
//!         SearchOrigin::Commander => commander_at,
//!     };
//!     let near = request.near(center)?;
//!     // Only the search for bodies needs this step.
//!     let filter = ResolvedBodySearch::include_all(&request.filter)?;
//!     find_bodies(db, &filter, &near, DEFAULT_TIME).await.map(Some)
//! }
//!
//! let request: Around<BodySearch> = serde_json::from_str(
//!     r#"{"near_system": "Sol", "radius_ly": 50, "filter": {"classes": ["water_world"]}}"#,
//! )?;
//! assert_eq!(request.validated_origin()?, SearchOrigin::NamedSystem("Sol"));
//! // Without a limit in the request it is 20.
//! assert_eq!(request.limit, 20);
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! # Limits, time and complete answers
//!
//! A search near a point answers with as many rows as the request allows, which is 1 to
//! 100, from a radius of 0 to 100,000 light-years. Without a radius in the request it is
//! [`DEFAULT_RADIUS`], and [`WHOLE_GALAXY`] for systems with a
//! [`name_prefix`](SystemSearch::name_prefix).
//!
//! It usually reads the space around the center in shells, the nearest first. It ends when
//! it has read the whole radius, when it has as many of the nearest rows as were asked for,
//! or when its time is up. Time that is up is no error. The answer then has what was found
//! so far:
//!
//! - `search_complete` says whether the rows are all, or the best, within the radius.
//! - `searched_radius_ly` says how far from the center everything was looked at. Up to
//!   there, only rows beyond the limit are missing. In an order other than by distance,
//!   the rows are the best up to there. A better one can be farther away.
//!
//! An answer with several lists says both for each. If a list is empty, nobody reported
//! anything like it up to that radius. It can still be farther away if the list is not
//! complete.
//!
//! The time is a target and no hard limit. A search ends its long statements when the
//! time is up, but not the short lookups of names in a filter. A caller that needs a hard
//! limit has to put its own around the call, such as `tokio::time::timeout`. The
//! functions without a parameter for the time set no limit themselves.
//!
//! # What a search does to the connection
//!
//! A search sends several statements, one after the other. It runs each long one in a
//! short transaction of its own. There it sets `statement_timeout` to the time that is
//! left, and turns off some kinds of query plans. These settings end with the
//! transaction, so the connection is afterwards as it was. No search writes to the
//! catalog.
//!
//! - **In a transaction of the caller** the searches work too, also in a read-only one.
//!   But the settings of the last long statement then stay until that transaction ends.
//!   Set your own `statement_timeout` again before you use the transaction for something
//!   else.
//! - **While the catalog changes**, one answer can mix facts from before and after a
//!   change. A transaction with `REPEATABLE READ` around the search prevents that.
//! - **A caller may drop a search** before it answers, for example because the client is
//!   gone. The connection can be used again. Its next statement first waits until the
//!   interrupted one has ended, for a long one at most until its time is up.
//!
//! # Rows
//!
//! Most searches answer with JSON objects. The function says which fields a row has. The
//! same things look the same in nearly all of them:
//!
//! - The address of a system and the ID of a station are strings with a decimal number,
//!   because many JSON readers cannot keep such large numbers. The ID of a body is a
//!   number, except in a tour, where [`TaskBody::body_id`] is a string too.
//! - `position_ly` is `[x, y, z]` in light-years from Sol. `distance_ly` is the distance
//!   from the center of the search unless the function says otherwise.
//! - A class or type of the game, for example of a body or a station, has the name that
//!   [`list_terms`] lists. Commodities, modules and factions have the name that players
//!   see, as far as it is known.
//!
//! # How to get more
//!
//! - Raise the radius, the limit or the time.
//! - A search that ran out of time can go on later instead of starting over.
//!   [`Checkpoint`] explains how, and [`obstacle`] says which searches cannot.
//! - [`read_systems`] gives long lists of bodies and stations in pages, with
//!   [`SystemRead::offset`].
//! - [`find_gaps`] answers in pages, with [`Gaps::continue_at`].
//!
//! A search near a point has no pages beyond its limit of 100 rows.
//!
//! # Ages and unknown values
//!
//! Most values are what somebody last reported. Groups of facts are reported at different
//! times, so a row has a time for each group, for example `market_at` for prices and
//! `scanned_at` for the scan of a body. `updated_at` is when anybody last reported
//! anything about the system or station. A new `updated_at` does not make the other facts
//! new. Filters such as [`StationSearch::max_age_hours`] leave out old reports.
//!
//! Null means that nobody reported the value. It does not mean zero or no. A filter does
//! not match an unknown value unless its description says so. So a search for landable
//! bodies and one for bodies that are not landable both leave out a body of which nobody
//! knows.
//!
//! Letter case does not matter in the names of a filter. A name of a fixed kind, for
//! example of a commodity, a service or a minor faction, is refused if the catalog does
//! not know it.
//!
//! # What the catalog does not have
//!
//! - What nobody reported. A system or station that is missing in an answer can still
//!   exist.
//! - Where a carrier is now. It is listed where it was last seen.
//! - Which kind of technology broker a station has. A caller can add reports from a
//!   commander's journal, see [`BrokerReports`].
//! - Anything about one commander, such as their position, or what they scanned. Searches
//!   that need it take it as an argument, see [`AnalyzedGenera`] and [`Traveler`].
//!
//! # Errors
//!
//! [`SearchError::Refused`] means that another request can help, and its text may be
//! shown to whoever asked. [`SearchError::Execution`] means that the search failed. Its
//! text is for a log.
//!
//! # Modules
//!
//! Most items are here at the top. The modules have the parts that fewer callers need:
//!
//! - [`boxel_estimate`]: how many systems of a region are missing
//! - [`farming`]: what is known about collecting raw materials
//! - [`measure`]: for operators: what a search did, how long it took and why it ended
//! - [`qualify`]: whether a request is known to be quick, before it runs
//! - [`governor`]: an experiment with a budget for each account, not in use
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use std::{fmt, time::Duration};

mod analyzed;
mod batch;
mod body;
mod boxel;
pub mod boxel_estimate;
mod broker;
mod carrier;
mod colony;
mod directory;
pub mod farming;
pub mod governor;
mod history;
mod kind;
mod market;
pub mod measure;
mod mining;
mod names;
mod near;
mod opportunity;
mod place;
pub mod qualify;
mod resume;
mod rings;
mod route;
mod station;
mod system;
mod terms;
mod tour;

pub use analyzed::{AnalyzedGenera, MAX_ANALYZED_BODIES};
pub use batch::{
	BatchRead, CatalogBody, CatalogEntry, CatalogMark, CatalogRead, mark_catalog, read_batch,
	read_catalog, read_catalog_bodies,
};
pub use body::{
	BodySearch, MaterialFilter, Order as BodyOrder, ResolvedBodySearch, SignalFilter, find_bodies,
	find_bodies_with_execution, footfall_reports,
};
pub use boxel::{
	Bounds, Boxel, Candidate, Evidence, Finished, GapSearch, Gaps, NameBasis, SizeClass, Stop,
	Unread, find_gaps,
};
pub use broker::{
	BrokerDetails, BrokerEvidence, BrokerReports, BrokerSource, BrokerStatus, BrokerSummary,
	BrokerType, BrokerVerdict, MAX_BROKER_STATIONS, ObservedUnlock, StationBroker,
};
pub use carrier::{
	CarrierMaterialFound, CarrierMaterialRow, CarrierMaterialSearch, find_carrier_materials,
	find_carrier_materials_with_execution,
};
pub use colony::{
	ColonySearch, ColonyWeights, MustHave, find_colonies, find_colonies_with_execution,
};
pub use directory::{DIRECTORY_TIME, Listed, find_by_name, find_in_area};
pub use history::{ChangeSearch, HistorySearch, find_changes, read_history};
pub use kind::{SearchKind, UnknownSearchKind};
pub use market::{
	MarketFound, MarketRow, MarketSearch, Order as MarketOrder, Side, TradeSearch, find_markets,
	find_markets_with_execution, find_trades,
};
pub use mining::{
	DocumentedFarm, FarmingOrder, Farms, HotspotAnswer, HotspotRings, HotspotSearch, Hotspots,
	MaterialSearch, Materials, find_hotspot_rings, find_hotspots, find_material_farms,
	find_materials, search_hotspots, search_materials,
};
pub use names::{Named, find_names};
pub use near::Near;
pub use opportunity::{
	Causes, LookedAt, Opportunities, OpportunityKind, OpportunitySearch, PowerplayCycle,
	find_opportunities, find_opportunities_at,
};
pub use place::{
	Place, StationRead, SystemRead, locate, positions, read_station, read_station_facts,
	read_system, read_systems,
};
pub use resume::{Checkpoint, DataVersion, Execution, Obstacle, Ranked, data_version, obstacle};
pub use rings::SellCoverage;
pub use route::{
	FailedRoute, FoundRoute, Itinerary, JumpTable, MOST_LEG_LY, MOST_ROUTE_STOPS, NearestReached,
	Route, RouteEnd, RouteEvidence, RouteLegs, RouteRules, RouteSearch, RouteStatus, RouteStop,
	Searched, count_jumps, plot_legs, plot_route,
};
pub use station::{
	Measurement, ModuleFilter, ObservationTime, Pad, StationFacts, StationFound, StationId,
	StationPads, StationRow, StationSearch, StationSystem, Trader, find_stations,
	find_stations_with_execution,
};
pub use system::{
	BodyCount, CatalogState, Survey, SystemSearch, find_systems, find_systems_with_execution,
};
pub use terms::list_terms;
pub use tour::{
	AskedStop, Done, Find, Gap, GrandTour, MapSample, Market, Pace, PaceSamples, Rate, Seconds,
	Sight, StopRole, TOUR_TIME, Task, TaskBody, TourAim, TourEnd, TourSearch, TourStart, TourStop,
	Traveler, Worth, plan_tour,
};

/// The answer to a search near a point.
///
/// If the answer is not complete, something that matches can be farther away than
/// [`Found::searched_radius_ly`], also if there are no rows.
#[derive(Clone, Debug, Serialize)]
pub struct Found {
	/// One JSON object for each match, the best first. The search says what is in them.
	pub rows: Vec<Value>,
	/// Whether the rows are all or the best of those within the radius.
	///
	/// [`find_trades`] compares only the nearest stations. For it, this can be true
	/// although it did not look in the whole radius.
	pub search_complete: bool,
	/// How far from the center everything was looked at, in light-years.
	///
	/// Up to there, only rows beyond the limit are missing.
	pub searched_radius_ly: f64,
}

/// A request that cannot be answered as it is.
///
/// It holds the reason as a sentence for whoever sent the request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.0.fmt(f)
	}
}

impl std::error::Error for Refused {}

/// Why a search has no answer.
///
/// Running out of the time that a search was given is no error. The search then answers
/// with what it has.
///
/// A caller may show the text of a refusal to whoever sent the request. The other variant
/// keeps the details of a failure, so show a message of your own for that.
///
/// Most functions that can refuse a request return this error. Checks that read no
/// database return [`Refused`] itself. A function that returns another error does not
/// refuse requests.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
	/// The request makes no sense or names something unknown. Another request can help.
	#[error(transparent)]
	Refused(#[from] Refused),
	/// The search could not run or read its rows, for example because the database
	/// failed. The sources of the error say more.
	#[error("galaxy search failed")]
	Execution(#[source] anyhow::Error),
}

/// Sorts an error of the code inside a search, so that a refusal stays one however
/// deep in a search it was found. A failure keeps its context and sources.
impl From<anyhow::Error> for SearchError {
	fn from(error: anyhow::Error) -> Self {
		error
			.downcast::<Self>()
			.or_else(|error| error.downcast::<Refused>().map(Self::Refused))
			.unwrap_or_else(Self::Execution)
	}
}

impl From<sqlx::Error> for SearchError {
	fn from(error: sqlx::Error) -> Self {
		Self::Execution(error.into())
	}
}

/// A search with the place to start from, as clients send it.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(
	feature = "schemars",
	schemars(bound = "T: schemars::JsonSchema + Default + Serialize")
)]
#[serde(deny_unknown_fields)]
pub struct Around<T> {
	/// Where to start, in light-years from Sol as `[x, y, z]`. Without it and
	/// `near_system`, the last confirmed place of the commander.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub center: Option<[f64; 3]>,
	/// The name or address of a system to start from, in place of `center`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub near_system: Option<String>,
	/// 0 to 100000 light-years. If left out it is 100, and for systems with a
	/// `name_prefix` the whole galaxy.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub radius_ly: Option<f64>,
	/// Most rows to answer with, 1 to 100, 20 if left out.
	#[serde(default = "default_limit")]
	pub limit: usize,
	/// What to look for.
	#[serde(default)]
	pub filter: T,
}

/// Where a request wants to start.
///
/// The searches take a position. For a name, look it up with [`locate`]. For the
/// commander, the caller has to know the position itself, because the catalog has no
/// commanders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SearchOrigin<'a> {
	/// This position, in light-years from Sol as `[x, y, z]`.
	Coordinates([f64; 3]),
	/// The system with this name or decimal address.
	NamedSystem(&'a str),
	/// The last confirmed position of the commander.
	Commander,
}

impl<T> Around<T> {
	/// Where the request wants to start.
	///
	/// # Errors
	/// Returns [`Refused`] if it gives both `center` and `near_system`.
	pub fn origin(&self) -> Result<SearchOrigin<'_>, Refused> {
		let origin = match (&self.center, &self.near_system) {
			(Some(_), Some(_)) => return Err(refuse("give either center or near_system")),
			(Some(center), None) => SearchOrigin::Coordinates(*center),
			(None, Some(name)) => SearchOrigin::NamedSystem(name),
			(None, None) => SearchOrigin::Commander,
		};
		Ok(origin)
	}

	/// Where the request wants to start, after a check of its numbers.
	///
	/// Call it before anything is looked up, so that a request with impossible numbers
	/// does not use the database.
	///
	/// # Errors
	/// Returns [`Refused`] if the request gives both `center` and `near_system`, or if
	/// the coordinates, the radius or the limit are outside their bounds.
	pub fn validated_origin(&self) -> Result<SearchOrigin<'_>, Refused> {
		let origin = self.origin()?;
		let center = match origin {
			SearchOrigin::Coordinates(center) => center,
			_ => [0.0; 3],
		};
		Near::new(center, self.radius_ly.unwrap_or(DEFAULT_RADIUS), self.limit)?;
		Ok(origin)
	}
}

impl<T: SearchFilter> Around<T> {
	/// How far to look in light-years, also if the request does not say it.
	#[must_use]
	pub fn effective_radius_ly(&self) -> f64 {
		self.radius_ly
			.unwrap_or_else(|| self.filter.default_radius_ly())
	}

	/// Where to search once the origin is resolved to a position.
	///
	/// ```
	/// use edd_galaxy_search::{Around, SystemSearch, WHOLE_GALAXY};
	/// let request: Around<SystemSearch> =
	///     serde_json::from_str(r#"{"near_system": "Sol", "filter": {"name_prefix": "wreg"}}"#)?;
	/// let near = request.near([0.0; 3])?;
	/// assert_eq!((near.radius_ly(), near.limit()), (WHOLE_GALAXY, 20));
	/// # Ok::<(), anyhow::Error>(())
	/// ```
	///
	/// # Errors
	/// Returns [`Refused`] if the position, the radius or the limit are invalid.
	pub fn near(&self, center: [f64; 3]) -> Result<Near, Refused> {
		Near::new(center, self.effective_radius_ly(), self.limit)
	}
}

/// A filter that can be in a request for a search near a point.
pub trait SearchFilter {
	/// How far to look in light-years if a request does not say it.
	fn default_radius_ly(&self) -> f64 {
		DEFAULT_RADIUS
	}
}

impl SearchFilter for SystemSearch {
	/// A name is found wherever it is.
	fn default_radius_ly(&self) -> f64 {
		if self.name_prefix.is_some() {
			WHOLE_GALAXY
		} else {
			DEFAULT_RADIUS
		}
	}
}

impl SearchFilter for BodySearch {}
impl SearchFilter for StationSearch {}
impl SearchFilter for MarketSearch {}
impl SearchFilter for TradeSearch {}
impl SearchFilter for HotspotSearch {}
impl SearchFilter for MaterialSearch {}
impl SearchFilter for CarrierMaterialSearch {}
impl SearchFilter for ChangeSearch {}
impl SearchFilter for ColonySearch {}
impl SearchFilter for OpportunitySearch {}

fn default_limit() -> usize {
	20
}

/// Versions of the schema that the searches need: its indexes and the changes that
/// they read.
const NEEDED: [i32; 5] = [70, 71, 74, 76, 78];

/// Whether the database has the schema `galaxy` with the indexes that the searches need.
///
/// Check it before the first search. Without the indexes, a search would read whole
/// tables.
///
/// # Errors
/// Returns an error if the database cannot be read.
pub async fn is_ready(db: &mut PgConnection) -> Result<bool> {
	let measured = measure::statement();
	let exists: bool = sqlx::query_scalar("SELECT to_regclass('galaxy.migration') IS NOT NULL")
		.fetch_one(&mut *db)
		.await?;
	drop(measured);
	let _measured = exists.then(measure::statement);
	Ok(exists
		&& sqlx::query_scalar("SELECT $1 <@ ARRAY(SELECT version FROM galaxy.migration)")
			.bind(NEEDED.as_slice())
			.fetch_one(db)
			.await?)
}

pub(crate) fn refuse(text: impl Into<String>) -> Refused {
	Refused(text.into())
}

/// Refuses a request that does not meet a condition, with a text as for `format!`.
macro_rules! refuse_unless {
	($condition:expr, $($text:tt)+) => {
		if $condition {
		} else {
			return Err($crate::refuse(format!($($text)+)).into());
		}
	};
}
pub(crate) use refuse_unless;

/// The radius in light-years if a request has none. Only systems with a
/// [`name_prefix`](SystemSearch::name_prefix) have another, [`WHOLE_GALAXY`].
pub const DEFAULT_RADIUS: f64 = 100.0;
/// A radius in light-years that has the whole galaxy in it, and the largest one allowed.
pub const WHOLE_GALAXY: f64 = 100_000.0;

/// A good time to give a search near a point, 4 seconds. When it is up, the search
/// answers with what it has.
pub const DEFAULT_TIME: Duration = Duration::from_secs(4);

#[cfg(test)]
mod search_error_tests {
	use super::*;
	use anyhow::Context;

	fn refused(rows: usize) -> Result<(), Refused> {
		refuse_unless!(rows > 2, "{rows} rows are {}", "too few");
		Ok(())
	}

	/// A search inside another one, whose code between the two returns `anyhow` errors.
	fn inner() -> Result<(), SearchError> {
		refused(2)?;
		Ok(())
	}

	#[test]
	fn a_refusal_stays_one_through_the_code_of_a_search() {
		let plain = || -> Result<()> { Ok(refused(2)?) };
		let nested = || -> Result<()> { Ok(inner()?) };
		let described = || -> Result<()> { inner().context("read the filter") };
		for error in [plain(), nested(), described()] {
			let error = SearchError::from(error.unwrap_err());
			assert!(
				matches!(&error, SearchError::Refused(Refused(text)) if text == "2 rows are too few"),
				"{error:?}"
			);
		}
	}

	#[test]
	fn a_failure_of_an_inner_search_keeps_its_own_cause() {
		let inner = SearchError::from(anyhow::Error::new(sqlx::Error::PoolTimedOut));
		let SearchError::Execution(cause) = SearchError::from(anyhow::Error::new(inner)) else {
			panic!("a failure became a refusal");
		};
		assert!(matches!(
			cause.downcast_ref(),
			Some(sqlx::Error::PoolTimedOut)
		));
	}
}

#[cfg(test)]
mod search_bounds_tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn origin_choices_and_defaults_preserve_wire_shape() {
		let parse = |value| serde_json::from_value::<Around<SystemSearch>>(value).unwrap();
		let omitted = parse(json!({}));
		assert_eq!(omitted.validated_origin().unwrap(), SearchOrigin::Commander);
		assert_eq!(omitted.radius_ly, None);
		assert_eq!(omitted.limit, 20);
		let null = parse(json!({"center": null, "near_system": null, "radius_ly": null}));
		assert_eq!(null, omitted);
		let coordinates = parse(json!({"center":[1,2,3], "radius_ly":100}));
		assert_eq!(
			coordinates.validated_origin().unwrap(),
			SearchOrigin::Coordinates([1., 2., 3.])
		);
		assert_eq!(coordinates.radius_ly, Some(DEFAULT_RADIUS));
		let named = parse(json!({"near_system":"Sol"}));
		assert_eq!(
			named.validated_origin().unwrap(),
			SearchOrigin::NamedSystem("Sol")
		);
		let both = parse(json!({"center":[0,0,0], "near_system":"Sol"}));
		assert_eq!(
			both.validated_origin().unwrap_err().to_string(),
			"give either center or near_system"
		);
		parse(json!({"near_system":"Sol","limit":0}))
			.validated_origin()
			.unwrap_err();
	}

	#[test]
	fn resolved_bounds_validate_construction_updates_and_wire() {
		for (center, radius, limit) in [
			([-100_000., 100_000., 0.], 0., 1),
			([0.; 3], WHOLE_GALAXY, 100),
		] {
			let near = Near::new(center, radius, limit).unwrap();
			assert_eq!(near.center(), center);
			assert_eq!(near.radius_ly(), radius);
			assert_eq!(near.limit(), limit);
			assert_eq!(
				serde_json::from_value::<Near>(serde_json::to_value(near).unwrap()).unwrap(),
				near
			);
			near.with_radius(-1.).unwrap_err();
			near.with_limit(101).unwrap_err();
		}
		for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 100_001.] {
			Near::new([invalid, 0., 0.], 1., 1).unwrap_err();
			Near::new([0.; 3], invalid, 1).unwrap_err();
		}
		Near::new([0.; 3], -1., 1).unwrap_err();
		Near::new([0.; 3], 1., 0).unwrap_err();
		Near::new([0.; 3], 1., 101).unwrap_err();
		for invalid in [
			json!({"center": [100_001, 0, 0], "radius_ly": 5, "limit": 1}),
			json!({"center": [0, 0, 0], "radius_ly": -1, "limit": 1}),
			json!({"center": [0, 0, 0], "radius_ly": 5, "limit": 101}),
		] {
			serde_json::from_value::<Near>(invalid).unwrap_err();
		}
	}

	#[test]
	fn qualification_fills_radius_without_losing_explicit_value() {
		let named = qualify::Candidate::read(
			SearchKind::Systems,
			br#"{"center":[0,0,0],"filter":{"name_prefix":"Sol"}}"#,
		)
		.unwrap();
		assert_eq!(named.question.radius_ly, WHOLE_GALAXY);
		let bounded = qualify::Candidate::read(
			SearchKind::Systems,
			br#"{"center":[0,0,0],"radius_ly":100,"filter":{"name_prefix":"Sol"}}"#,
		)
		.unwrap();
		assert_eq!(bounded.question.radius_ly, DEFAULT_RADIUS);
	}
}
