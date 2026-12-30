//! Bounded companion retention format shared by the server and archive backup.
use crate::CompanionSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const ROUTE_HISTORY_FILE: &str = ".route-history";
pub const MAX_ROUTE_SNAPSHOTS: usize = 128;
pub const MAX_ROUTE_HISTORY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSnapshotHistory {
	pub truncated: bool,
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSnapshotObservation {
	pub snapshot: CompanionSnapshot,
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

pub const ROUTE_BASELINES_FILE: &str = ".route-baselines";
pub const MAX_ROUTE_BASELINES_BYTES: usize = 8 * 1024 * 1024;

/// What the public catalog had about the systems of each retained route when the route
/// was captured.
///
/// It stays beside the routes: nothing of it is published, and no later report changes
/// it. Times are in Unix seconds.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteBaselines {
	/// Baselines of routes that were plotted until then were dropped to save space.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub evicted_through: Option<i64>,
	pub routes: Vec<RouteBaseline>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteBaseline {
	pub route_id: String,
	/// When the route was plotted. It is earlier than the game said if the computer
	/// that plays the game turned out to have a fast clock.
	pub plotted_at: i64,
	pub checks: Vec<RouteCheck>,
	/// By system address. A system that is not here was never checked.
	pub systems: BTreeMap<u64, CheckedSystem>,
}

/// One read of the catalog. A long route takes several.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteCheck {
	pub at: i64,
	/// When a whole dump of the galaxy was stored. Without one, a system that is
	/// missing from the catalog says nothing.
	pub dump_loaded_at: Option<i64>,
	/// When later reports were last merged.
	pub merged_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedSystem {
	/// Which of the checks looked it up.
	pub check: usize,
	/// None if the catalog did not have it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub known: Option<KnownSystem>,
	/// An earlier check, for another route, did not find it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub absent_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KnownSystem {
	/// Something proves that the catalog had it before the route was plotted.
	pub stored_before_plot: bool,
	/// The newest and the oldest time of a report from there.
	pub updated_at: Option<i64>,
	pub oldest_report_at: Option<i64>,
	/// The state of the public catalog of bodies, as the galaxy search names it.
	pub state: String,
	pub reported_total: Option<i64>,
	pub cataloged: i64,
	pub lacking_detail: i64,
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
