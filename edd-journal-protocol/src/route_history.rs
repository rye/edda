//! The routes that a commander plotted, and what the catalog knew about their systems.
//!
//! The game keeps only the current route, in the companion file `NavRoute.json`. The
//! server keeps the earlier ones too, in two files beside the latest companion files:
//!
//! - [`ROUTE_HISTORY_FILE`] holds the captured versions of `NavRoute.json`: a
//!   [`RouteSnapshotHistory`].
//! - [`ROUTE_BASELINES_FILE`] holds what the [galaxy catalog](crate#files-that-the-server-keeps)
//!   had about each system of those routes: a [`RouteBaselines`].
//!
//! # Why the second file exists
//!
//! Players who share their data publish the route they plot. That report adds its systems
//! to the public catalog. So whoever looks up a system later finds it there, and
//! can't tell whether anybody had reported it before this route. The server therefore
//! looks up each system of a new route once, as soon as it can, and never changes the
//! answer. Later it can say which systems were not in the catalog before the commander
//! set course for them. A server without a galaxy catalog writes no such file.
//!
//! # Was a system new?
//!
//! The lookup happens after the plot, so an answer needs care:
//!
//! - The system is *missing* ([`CheckedSystem::known`] is `None`). It was missing before
//!   the plot too, because the catalog never drops a system. But without a dump, the
//!   catalog may hold only a part of the known galaxy. So the system counts as new only
//!   if one had been loaded before the plot ([`RouteCheck::dump_loaded_at`]). Even then,
//!   a report that had not reached this catalog yet stays unnoticed.
//! - The system is *there*, and [`KnownSystem::stored_before_plot`] is true. It was not new.
//! - The system is there, and `stored_before_plot` is false. Nobody can tell: this very
//!   route may have added it. If [`CheckedSystem::absent_at`] is set, an earlier lookup
//!   still found it missing, so it is new since then.
//! - The system has no entry in [`RouteBaseline::systems`]. It was not looked up.
//!
//! # Reading the files
//!
//! Both files are JSON and belong to one commander. A missing file means that nothing
//! was kept yet. Limit the size before you parse, and call `valid` afterwards, because
//! deserializing checks only the shape:
//!
//! ```
//! use edd_journal_protocol::route_history::{MAX_ROUTE_BASELINES_BYTES, RouteBaselines};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let file = br#"{"routes": [{
//!     "route_id": "synthetic-route",
//!     "plotted_at": 1000,
//!     "checks": [{"at": 1005, "dump_loaded_at": 900, "merged_at": 990}],
//!     "systems": {"42": {"check": 0}}
//! }]}"#;
//! assert!(file.len() <= MAX_ROUTE_BASELINES_BYTES);
//! let baselines: RouteBaselines = serde_json::from_slice(file)?;
//! assert!(baselines.valid());
//!
//! // The whole galaxy was loaded before the plot, and system 42 was not in it.
//! let route = &baselines.routes[0];
//! let system = &route.systems[&42];
//! let check = route.checks[system.check];
//! assert!(check.dump_loaded_at.is_some_and(|loaded| loaded <= route.plotted_at));
//! assert!(system.known.is_none());
//! # Ok(())
//! # }
//! ```
//!
//! The types refuse a field that they do not know, so an older program can't read a file
//! that a newer one has extended. Their `Debug` output leaves out the routes and
//! systems, because they show where the commander is going. The types without such
//! a list, like [`RouteCheck`], print everything.
//!
//! All times are in Unix seconds.
use crate::CompanionSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// The name of the file with the [`RouteSnapshotHistory`].
///
/// The dot keeps it apart from the companion files in the same folder, whose names
/// can't begin with one.
pub const ROUTE_HISTORY_FILE: &str = ".route-history";
/// The most routes that are kept, in either file.
pub const MAX_ROUTE_SNAPSHOTS: usize = 128;
/// The largest [`ROUTE_HISTORY_FILE`]: 8 MiB. The oldest routes are dropped to stay
/// within this and [`MAX_ROUTE_SNAPSHOTS`].
pub const MAX_ROUTE_HISTORY_BYTES: usize = 8 * 1024 * 1024;

/// The plotted routes of one commander, as the game wrote them.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSnapshotHistory {
	/// Whether older routes were dropped to make room. Once true, it stays true.
	pub truncated: bool,
	/// The captured routes, in the order in which they arrived. When the commander
	/// clears the route, the game writes a file with no systems, which is an entry too.
	pub observations: Vec<RouteSnapshotObservation>,
}

impl std::fmt::Debug for RouteSnapshotHistory {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("RouteSnapshotHistory")
			.field("truncated", &self.truncated)
			.field("observations", &self.observations.len())
			.finish_non_exhaustive()
	}
}

/// One captured version of `NavRoute.json`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSnapshotObservation {
	/// The file as the collector sent it.
	pub snapshot: CompanionSnapshot,
	/// When it arrived, by the clock of the server. If this is earlier than
	/// [`CompanionSnapshot::captured_at_unix`], the clock of the gaming PC is fast.
	pub received_at_unix: u64,
}

impl std::fmt::Debug for RouteSnapshotObservation {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("RouteSnapshotObservation")
			.field("received_at_unix", &self.received_at_unix)
			.finish_non_exhaustive()
	}
}

impl RouteSnapshotHistory {
	/// Whether this can be the history of the collector with this ID.
	///
	/// There may be at most [`MAX_ROUTE_SNAPSHOTS`]. Each has to be a
	/// [valid](CompanionSnapshot::valid) `NavRoute.json` from this collector, and no
	/// two may have both the same content and the same capture time.
	#[must_use]
	pub fn valid(&self, collector: &str) -> bool {
		let mut digests = HashSet::new();
		self.observations.len() <= MAX_ROUTE_SNAPSHOTS
			&& self.observations.iter().all(|observation| {
				let snapshot = &observation.snapshot;
				snapshot.name == "NavRoute.json"
					&& snapshot.collector_id == collector
					&& digests.insert((&snapshot.sha256, snapshot.captured_at_unix))
					&& snapshot.valid()
			})
	}
}

/// The name of the file with the [`RouteBaselines`].
pub const ROUTE_BASELINES_FILE: &str = ".route-baselines";
/// The largest [`ROUTE_BASELINES_FILE`]: 8 MiB. The baselines of the routes that were
/// plotted first are dropped to stay within it.
pub const MAX_ROUTE_BASELINES_BYTES: usize = 8 * 1024 * 1024;

/// What the public catalog had about the systems of each kept route when the route
/// was captured.
///
/// Nothing of this is published, and no later report changes it. The
/// [module](self) explains what it is for.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteBaselines {
	/// The latest [`RouteBaseline::plotted_at`] among the baselines that were dropped to
	/// save space. `None` if none was. A route that was plotted at this time or earlier is
	/// not looked up again.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub evicted_through: Option<i64>,
	/// One for each route that was looked up, in no particular order. When a route
	/// leaves the [`RouteSnapshotHistory`], its baseline goes with the next lookup.
	pub routes: Vec<RouteBaseline>,
}

/// What the catalog had about the systems of one route.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteBaseline {
	/// Identifies the route: the `timestamp` that the game wrote into the file, a
	/// colon, and [`CompanionSnapshot::sha256`]. At most 160 bytes.
	pub route_id: String,
	/// When the route was plotted, as the game wrote it. If the clock of the gaming PC
	/// turned out to be fast, the difference is subtracted.
	pub plotted_at: i64,
	/// The lookups that this took, in order. One covers a limited number of systems, so
	/// a long route needs several.
	pub checks: Vec<RouteCheck>,
	/// The answers, by system address. A system that is not here was not looked
	/// up yet, or never could be. Once here, an answer does not change.
	pub systems: BTreeMap<u64, CheckedSystem>,
}

/// One lookup in the catalog, and how current the catalog was.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteCheck {
	/// When the catalog was read.
	pub at: i64,
	/// When a dump of the whole galaxy had been loaded. `None` if it is not proved that one
	/// was, and then a system that the catalog lacks may well be known.
	pub dump_loaded_at: Option<i64>,
	/// When the catalog last recorded progress in reading later reports, or `None` if it
	/// never did. If this is long before `at`, the catalog lacked the newest reports.
	pub merged_at: Option<i64>,
}

/// What the catalog had about one system of a route.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedSystem {
	/// The index in [`RouteBaseline::checks`] of the lookup that asked for it.
	pub check: usize,
	/// What it had. `None` if it did not have the system.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub known: Option<KnownSystem>,
	/// When an earlier lookup, for another route, last found the system missing from a
	/// catalog with the whole galaxy. `None` if none of the baselines that were kept then
	/// shows that.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub absent_at: Option<i64>,
}

/// A system that was in the catalog, and how well its bodies were known.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KnownSystem {
	/// Whether it is proved that the catalog had the system before the route was
	/// plotted. If false, the route itself may have added it.
	pub stored_before_plot: bool,
	/// When a player last reported from the system, by the time in the report.
	/// `None` if nothing in the catalog has such a time.
	pub updated_at: Option<i64>,
	/// Like `updated_at`, for the oldest report that the catalog remembers.
	pub oldest_report_at: Option<i64>,
	/// How the number of cataloged bodies compares with the number that was reported.
	///
	/// This is the name of a `CatalogState` in the crate `edd-galaxy-search`, at most 32
	/// bytes long:
	///
	/// - `undated`: no report from inside the system is known.
	/// - `no_total`: nobody reported how many bodies there are.
	/// - `zero_total`: the reported number is 0, and no body is cataloged.
	/// - `missing_bodies`: more were reported than are cataloged.
	/// - `count_matches`: as many are cataloged as were reported. Some can still lack
	///   details.
	/// - `inconsistent`: more are cataloged than were reported.
	pub state: String,
	/// How many stars, planets and moons the system has, according to a player's
	/// discovery scan. `None` if no scan was reported.
	pub reported_total: Option<i64>,
	/// How many stars, planets and moons the catalog had.
	pub cataloged: i64,
	/// How many of those had no class (such as "Icy body") or no complete scan.
	pub lacking_detail: i64,
	/// Whether the system was known only from routes that led through it. Nobody
	/// had reported from there.
	pub route_only: bool,
}

impl std::fmt::Debug for RouteBaselines {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("RouteBaselines")
			.field("evicted_through", &self.evicted_through)
			.field("routes", &self.routes.len())
			.finish_non_exhaustive()
	}
}

impl std::fmt::Debug for RouteBaseline {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("RouteBaseline")
			.field("systems", &self.systems.len())
			.finish_non_exhaustive()
	}
}

impl RouteBaselines {
	/// Whether the content keeps the rules of the file.
	///
	/// There may be at most [`MAX_ROUTE_SNAPSHOTS`] routes with different IDs, each
	/// [`CheckedSystem::check`] has to name a check that exists, and the texts may
	/// not be longer than their fields say. It is safe to index `checks` afterwards.
	#[must_use]
	pub fn valid(&self) -> bool {
		let mut ids = HashSet::new();
		self.routes.len() <= MAX_ROUTE_SNAPSHOTS
			&& self.routes.iter().all(|route| {
				route.route_id.len() <= 160
					&& ids.insert(&route.route_id)
					&& route.systems.values().all(|system| {
						system.check < route.checks.len()
							&& system
								.known
								.as_ref()
								.is_none_or(|known| known.state.len() <= 32)
					})
			})
	}
}
