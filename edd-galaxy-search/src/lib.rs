//! Searches in the typed `galaxy` schema. They only read.
//!
//! A search near a point reads shells of map cells around it, from the inside
//! out, so it can stop as soon as it has enough rows or runs out of time. What it
//! has found by then is complete up to the distance that it reports.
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
#[derive(Clone, Debug, Serialize)]
pub struct Found {
	pub rows: Vec<Value>,
	/// Whether the rows are all or the best of those within the radius.
	pub search_complete: bool,
	/// Nothing is missing that is nearer than this.
	pub searched_radius_ly: f64,
}

/// A request that cannot be answered as it is.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.0.fmt(f)
	}
}

impl std::error::Error for Refused {}

/// A failed search, distinct from a successful but incomplete answer.
///
/// A caller may show a refusal's safe explanation to the requester. An
/// execution failure instead retains diagnostic context and the underlying
/// source (for example a `SQLx` error); the application should choose its own
/// public error code rather than reveal those diagnostics.
///
/// Every search that can refuse a request returns this error. A function that
/// returns another one never refuses.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
	/// The request cannot be respected; changing its parameters may help.
	#[error(transparent)]
	Refused(#[from] Refused),
	/// The search could not execute. Inspect the source for diagnosis or retry.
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
	/// 0 to 100000. If left out it is 100, and for systems with a `name_prefix` there
	/// is no limit.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub radius_ly: Option<f64>,
	/// Most rows to answer with, 1 to 100, 20 if left out.
	#[serde(default = "default_limit")]
	pub limit: usize,
	/// What to look for.
	#[serde(default)]
	pub filter: T,
}

/// A single requested origin. Resolving a named system or a commander position
/// still requires the caller's authorization and data source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SearchOrigin<'a> {
	/// Explicit galactic coordinates in light-years.
	Coordinates([f64; 3]),
	/// A system name or decimal address to resolve.
	NamedSystem(&'a str),
	/// The commander's last confirmed position.
	Commander,
}

impl<T> Around<T> {
	/// Select the requested origin before it is resolved.
	///
	/// # Errors
	/// Returns [`Refused`] for conflicting origins.
	pub fn origin(&self) -> Result<SearchOrigin<'_>, Refused> {
		let origin = match (&self.center, &self.near_system) {
			(Some(_), Some(_)) => return Err(refuse("give either center or near_system")),
			(Some(center), None) => SearchOrigin::Coordinates(*center),
			(None, Some(name)) => SearchOrigin::NamedSystem(name),
			(None, None) => SearchOrigin::Commander,
		};
		Ok(origin)
	}

	/// Check numeric bounds before resolving the origin or acquiring a database.
	///
	/// # Errors
	/// Returns [`Refused`] for conflicting origins or if the coordinates, the radius or
	/// the limit are invalid.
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

/// What a search near a place looks for.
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

/// Whether the schema is there with its indexes. Without them every search would
/// read whole tables.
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

/// The radius in light-years of most searches that have none, see [`SearchFilter`].
pub const DEFAULT_RADIUS: f64 = 100.0;
/// A radius that has the whole galaxy in it.
pub const WHOLE_GALAXY: f64 = 100_000.0;

/// How long a search may take. It then answers with what it has.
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
