//! Bounded companion retention format shared by the server and archive backup.
use crate::CompanionSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const ROUTE_HISTORY_FILE: &str = ".route-history";
pub const MAX_ROUTE_SNAPSHOTS: usize = 128;
pub const MAX_ROUTE_HISTORY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSnapshotHistory {
	pub truncated: bool,
	pub observations: Vec<RouteSnapshotObservation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSnapshotObservation {
	pub snapshot: CompanionSnapshot,
	pub received_at_unix: u64,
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
