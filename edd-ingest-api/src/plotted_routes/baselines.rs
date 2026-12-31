//! What the public catalog had about the systems of a route when it was captured.
//!
//! A public report of the same route can add its systems to the catalog at any time,
//! and then a lookup finds what was missing before. So each captured route is looked
//! up once, at once, and the answer is kept beside it. Nothing is written to the
//! catalog.
use super::FileRoute;
use crate::database::GalaxyReader;
use chrono::{DateTime, Utc};
use edd_galaxy_search::CatalogRead;
use edd_journal_protocol::route_history::{
	CheckedSystem, KnownSystem, MAX_ROUTE_BASELINES_BYTES, ROUTE_BASELINES_FILE, RouteBaseline,
	RouteBaselines, RouteCheck,
};
use std::{
	collections::BTreeSet,
	path::Path,
	sync::{Arc, Mutex, OnceLock},
	time::Duration,
};

/// Systems in one lookup.
const SYSTEMS: usize = 256;
const ANSWER_BYTES: usize = 1024 * 1024;
/// How much older than the plot something must be to count as older, in seconds. The
/// clocks of the game, the API and the database differ a little.
const MARGIN: i64 = 60;
/// How long to wait before each try. A lookup is worth having late, because what is
/// missing then was missing before too.
const TRIES: [Duration; 5] = [
	Duration::ZERO,
	Duration::from_secs(5),
	Duration::from_secs(30),
	Duration::from_mins(2),
	Duration::from_mins(10),
];

/// Looks up the routes of one commander.
#[derive(Clone)]
pub(crate) struct Baselines {
	worker: Worker,
	requests: Arc<OnceLock<tokio::sync::mpsc::Sender<()>>>,
}

#[derive(Clone)]
struct Worker {
	root: Arc<Path>,
	collector: Arc<str>,
	/// Of all writers of the companion files.
	files: Arc<Mutex<()>>,
	galaxy: GalaxyReader,
}

/// Prints that the kept answers can't be read. The routes are still known without them.
pub(crate) fn warn_unreadable(error: &anyhow::Error) {
	eprintln!(
		"warning: cannot read which systems of the plotted routes were known before, so this is uncertain for all of them: {}",
		edd_pg_session::safe_cause(error)
	);
}

/// Systems of one route that were never looked up.
struct Pending {
	route_id: String,
	plotted_at: i64,
	addresses: Vec<i64>,
}

impl Baselines {
	pub(crate) fn new(
		root: &Arc<Path>,
		collector: &Arc<str>,
		files: &Arc<Mutex<()>>,
		galaxy: GalaxyReader,
	) -> Self {
		Self {
			worker: Worker {
				root: Arc::clone(root),
				collector: Arc::clone(collector),
				files: Arc::clone(files),
				galaxy,
			},
			requests: Arc::default(),
		}
	}

	/// Looks up every retained route that still needs it, in the background.
	pub(crate) fn fill(&self) {
		let Ok(runtime) = tokio::runtime::Handle::try_current() else {
			return;
		};
		// A pass covers all retained routes. During a database outage keep at
		// most one more pass queued, even if the same upload is retried.
		let requests = self.requests.get_or_init(|| {
			let (tx, rx) = tokio::sync::mpsc::channel(1);
			runtime.spawn(self.worker.clone().run(rx));
			tx
		});
		let _ = requests.try_send(());
	}
}

impl Worker {
	async fn run(self, mut requests: tokio::sync::mpsc::Receiver<()>) {
		while requests.recv().await.is_some() {
			for wait in TRIES {
				if !wait.is_zero() {
					tokio::select! {
						() = tokio::time::sleep(wait) => (),
						request = requests.recv() => if request.is_none() { return },
					}
				}
				match self.fill_now().await {
					Ok(()) => break,
					Err(error) => crate::failure::warn(
						"cannot check which systems of a plotted route were known before",
						error,
					),
				}
			}
		}
	}

	async fn fill_now(&self) -> anyhow::Result<()> {
		while let Some(pending) = self.stored(Self::next).await? {
			let before = DateTime::<Utc>::from_timestamp(pending.plotted_at - MARGIN, 0)
				.ok_or_else(|| anyhow::anyhow!("a route has an impossible time"))?;
			let read = self
				.galaxy
				.catalog(&pending.addresses, before, ANSWER_BYTES)
				.await?;
			self.stored(move |own| own.save(&pending, &read)).await?;
		}
		Ok(())
	}

	/// Works on the files without blocking the runtime, while nobody else does.
	async fn stored<T: Send + 'static>(
		&self,
		work: impl FnOnce(&Self) -> anyhow::Result<T> + Send + 'static,
	) -> anyhow::Result<T> {
		let own = self.clone();
		tokio::task::spawn_blocking(move || {
			let _lock = own
				.files
				.lock()
				.map_err(|_poisoned| anyhow::anyhow!("the companion files are unavailable"))?;
			work(&own)
		})
		.await?
	}

	/// The first systems that the newest incomplete baseline lacks.
	fn next(&self) -> anyhow::Result<Option<Pending>> {
		let history = super::load(&self.root, &self.collector)?;
		let baselines = load(&self.root)?;
		let mut routes: Vec<_> = history
			.observations
			.iter()
			.filter_map(FileRoute::parse)
			.filter(|route| !route.waypoints.is_empty())
			.collect();
		routes.sort_by_key(|route| std::cmp::Reverse(route.time));
		Ok(routes.into_iter().find_map(|route| {
			let plotted_at = plotted_at(&route);
			if baselines
				.evicted_through
				.is_some_and(|until| plotted_at <= until)
			{
				return None;
			}
			let route_id = route.id();
			let baseline = find(&baselines, &route_id);
			let addresses: BTreeSet<_> = route
				.waypoints
				.iter()
				.filter_map(|waypoint| storable(&waypoint.system_address))
				.filter(|address| {
					baseline.is_none_or(|baseline| {
						!baseline.systems.contains_key(&address.unsigned_abs())
					})
				})
				.collect();
			(!addresses.is_empty()).then(|| Pending {
				route_id,
				plotted_at,
				addresses: addresses.into_iter().take(SYSTEMS).collect(),
			})
		}))
	}

	fn save(&self, pending: &Pending, read: &CatalogRead) -> anyhow::Result<()> {
		let history = super::load(&self.root, &self.collector)?;
		let retained: BTreeSet<_> = history
			.observations
			.iter()
			.filter_map(FileRoute::parse)
			.map(|route| route.id())
			.collect();
		let mut baselines = load(&self.root)?;
		baselines
			.routes
			.retain(|route| retained.contains(&route.route_id));
		if retained.contains(&pending.route_id) {
			add(&mut baselines, pending, read);
		}
		loop {
			let bytes = serde_json::to_vec(&baselines)?;
			if bytes.len() <= MAX_ROUTE_BASELINES_BYTES {
				crate::companion::publish(
					&self.root,
					&self.root.join(ROUTE_BASELINES_FILE),
					&bytes,
				)?;
				return Ok(());
			}
			evict(&mut baselines);
		}
	}
}

pub(crate) fn load(root: &Path) -> anyhow::Result<RouteBaselines> {
	let path = root.join(ROUTE_BASELINES_FILE);
	if edd_files::entry_absent(&path)? {
		return Ok(RouteBaselines::default());
	}
	let baselines: RouteBaselines = serde_json::from_value(crate::companion::load_bounded(
		&path,
		MAX_ROUTE_BASELINES_BYTES,
	)?)?;
	anyhow::ensure!(baselines.valid(), "invalid route baselines");
	Ok(baselines)
}

pub(super) fn find<'a>(baselines: &'a RouteBaselines, route_id: &str) -> Option<&'a RouteBaseline> {
	baselines
		.routes
		.iter()
		.find(|route| route.route_id == route_id)
}

/// The address as the catalog has it. No system has one that its column can't hold.
pub(super) fn storable(address: &str) -> Option<i64> {
	address.parse().ok()
}

/// When a route was plotted. The game writes the time of its own computer. A file
/// that arrives before it was captured shows by how much that clock is fast.
pub(super) fn plotted_at(route: &FileRoute<'_>) -> i64 {
	let received = i64::try_from(route.observation.received_at_unix);
	let captured = i64::try_from(route.observation.snapshot.captured_at_unix);
	let ahead = captured
		.ok()
		.zip(received.ok())
		.map_or(0, |(captured, received)| captured.saturating_sub(received));
	route.time.timestamp().saturating_sub(ahead.max(0))
}

/// Drops the baseline of the oldest route.
fn evict(baselines: &mut RouteBaselines) {
	let oldest = baselines
		.routes
		.iter()
		.enumerate()
		.min_by_key(|(_, route)| route.plotted_at)
		.map(|(index, _)| index);
	if let Some(index) = oldest {
		let route = baselines.routes.swap_remove(index);
		baselines.evicted_through = baselines.evicted_through.max(Some(route.plotted_at));
	}
}

/// Adds the answer to a lookup. A system that has one already keeps it.
fn add(baselines: &mut RouteBaselines, pending: &Pending, read: &CatalogRead) {
	let check = RouteCheck {
		at: read.checked_at.timestamp(),
		dump_loaded_at: read.dump_loaded_at.map(seconds),
		merged_at: read.merged_at.map(|at| at.timestamp()),
	};
	let earlier = |address: u64| {
		baselines
			.routes
			.iter()
			.filter(|route| route.route_id != pending.route_id)
			.filter_map(move |route| {
				let system = route.systems.get(&address)?;
				Some((route.checks.get(system.check)?, system))
			})
	};
	let systems: Vec<_> = pending
		.addresses
		.iter()
		.map(|address| {
			let known = read.systems.get(address);
			let address = address.unsigned_abs();
			let known = known.map(|known| KnownSystem {
				// The check for another route also proves what was there at its time.
				stored_before_plot: known.stored_before_mark
					|| earlier(address).any(|(check, system)| {
						system.known.is_some() && check.at <= pending.plotted_at - MARGIN
					}),
				updated_at: known.updated_at.map(seconds),
				oldest_report_at: known.oldest_report_at.map(seconds),
				state: known.state.as_str().to_owned(),
				reported_total: known.reported_total,
				cataloged: known.cataloged,
				lacking_detail: known.lacking_detail,
				route_only: known.route_only,
			});
			let absent_at = earlier(address)
				.filter(|(old, system)| {
					system.known.is_none() && old.dump_loaded_at.is_some() && old.at <= check.at
				})
				.map(|(old, _)| old.at)
				.max();
			(address, known, absent_at)
		})
		.collect();
	let route = if let Some(index) = baselines
		.routes
		.iter()
		.position(|route| route.route_id == pending.route_id)
	{
		&mut baselines.routes[index]
	} else {
		baselines.routes.push(RouteBaseline {
			route_id: pending.route_id.clone(),
			plotted_at: pending.plotted_at,
			checks: Vec::new(),
			systems: std::collections::BTreeMap::new(),
		});
		let last = baselines.routes.len() - 1;
		&mut baselines.routes[last]
	};
	let index = route.checks.len();
	route.checks.push(check);
	for (address, known, absent_at) in systems {
		route.systems.entry(address).or_insert(CheckedSystem {
			check: index,
			known,
			absent_at,
		});
	}
}

/// Rounded up, so that a report never seems older than it is.
fn seconds(at: DateTime<Utc>) -> i64 {
	at.timestamp() + i64::from(at.timestamp_subsec_nanos() > 0)
}

#[cfg(test)]
pub(crate) mod tests;
