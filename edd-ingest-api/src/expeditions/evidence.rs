//! What a check of the public catalog, or a captured route, adds to what is kept of
//! a trip. The start is written once: no later check changes it.
use super::during;
use crate::plotted_routes::reconnaissance::Plot;
use chrono::{DateTime, Utc};
use edd_galaxy_search::{CatalogBody, CatalogRead};
use edd_journal_protocol::expeditions::{
	BeforePlot, BodyEvidence, CatalogCheck, CatalogedSystem, Expedition, ExpeditionStop,
	MAX_EXPEDITION_BODIES, MAX_EXPEDITION_SYSTEMS, SystemEvidence,
};
use serde_json::json;
use std::collections::{BTreeSet, HashMap};

const NOT_IN_CATALOG: &str = "not_in_catalog";

/// Takes over what the captured routes say about the trip. Returns whether anything
/// is new.
pub(super) fn plotted(own: &mut Expedition, plots: &[Plot]) -> bool {
	let mut others = own.others().len();
	let mut systems = std::mem::take(&mut own.systems);
	let old = systems.clone();
	for address in own.stops.iter().filter_map(|stop| stop.address) {
		let system = systems.entry(address).or_default();
		if system.before_plot.is_none() {
			system.before_plot = comparison(plots, address);
		}
	}
	// A system on the way that nobody had reported is a find too.
	for plot in plots.iter().filter(|plot| during(own, plot.plotted_at)) {
		for (index, (address, before)) in plot.systems.iter().enumerate() {
			let is_new = before
				.as_ref()
				.is_some_and(|before| before.class == NOT_IN_CATALOG);
			if is_new && !systems.contains_key(address) && others < MAX_EXPEDITION_SYSTEMS {
				others += 1;
				systems.insert(
					*address,
					SystemEvidence {
						before_plot: before.clone(),
						..SystemEvidence::default()
					},
				);
			}
			// A route starts where the commander is.
			if index > 0
				&& let Some(system) = systems.get_mut(address)
			{
				system.plotted_at = system.plotted_at.max(Some(plot.plotted_at));
			}
		}
	}
	let changed = systems != old;
	own.systems = systems;
	changed
}

/// The newest route that proves the system was missing, or else one that proves
/// anything, or else the newest one.
fn comparison(plots: &[Plot], address: u64) -> Option<BeforePlot> {
	let all: Vec<_> = plots
		.iter()
		.rev()
		.flat_map(|plot| &plot.systems)
		.filter(|(system, _)| *system == address)
		.filter_map(|(_, before)| before.as_ref())
		.collect();
	let found = all
		.iter()
		.find(|before| before.class == NOT_IN_CATALOG)
		.or_else(|| all.iter().find(|before| before.uncertain_because.is_none()))
		.or_else(|| all.first())?;
	Some((*found).clone())
}

/// The systems to look up: the stops, and what was found on the way.
pub(super) fn addresses(own: &Expedition) -> BTreeSet<i64> {
	own.stops
		.iter()
		.filter_map(|stop| stop.address)
		.chain(own.systems.keys().copied())
		// No system has an address that the catalog's column can't hold.
		.filter_map(|address| i64::try_from(address).ok())
		.collect()
}

/// Adds the answer of one check.
pub(super) fn observe(
	own: &mut Expedition,
	asked: &[i64],
	read: &CatalogRead,
	bodies: &HashMap<i64, Vec<CatalogBody>>,
) {
	for address in asked {
		let check = CatalogCheck {
			at: read.checked_at.timestamp(),
			dump_loaded_at: read.dump_loaded_at.map(seconds),
			known: read.systems.get(address).map(|known| CatalogedSystem {
				state: json!(known.state).as_str().unwrap_or_default().to_owned(),
				route_only: known.route_only,
				updated_at: known.updated_at.map(|at| at.timestamp()),
				reported_total: known.reported_total,
				cataloged: known.cataloged,
				lacking_detail: known.lacking_detail,
			}),
		};
		let bodies = bodies.get(address).map_or(&[][..], Vec::as_slice);
		let address = address.unsigned_abs();
		// One that made room meanwhile is forgotten.
		let is_stop = |stop: &ExpeditionStop| stop.address == Some(address);
		if own.systems.contains_key(&address) || own.stops.iter().any(is_stop) {
			add(own.systems.entry(address).or_default(), check, bodies);
		}
	}
}

fn add(system: &mut SystemEvidence, check: CatalogCheck, bodies: &[CatalogBody]) {
	let before = system.latest.as_ref();
	if before.is_some_and(|before| before.at > check.at) {
		return;
	}
	let had = before.and_then(|before| before.known.as_ref());
	match &check.known {
		None if check.is_complete() => {
			system.absent_at = Some(check.at);
			system.no_total_at = Some(check.at);
		}
		None => {}
		Some(known) => {
			if had.is_none() {
				system.found_route_only = known.route_only;
				system.first_report_at = known.updated_at;
			}
			if known.reported_total.is_none() {
				if check.is_complete() {
					system.no_total_at = Some(check.at);
				}
			} else if had.is_none_or(|had| had.reported_total.is_none()) {
				system.total_report_at = known.updated_at;
			}
		}
	}
	// What the check before did not find was not there then.
	let absent_at = before
		.filter(|before| before.is_complete())
		.map(|before| before.at);
	for body in bodies {
		let id = body.body_id.unsigned_abs();
		if !system.bodies.contains_key(&id) {
			if system.bodies.len() >= MAX_EXPEDITION_BODIES {
				system.bodies_truncated = true;
				continue;
			}
			system.bodies.insert(
				id,
				BodyEvidence {
					absent_at,
					..BodyEvidence::default()
				},
			);
		}
		let Some(kept) = system.bodies.get_mut(&id) else {
			continue;
		};
		if body.lacks_detail {
			if check.is_complete() {
				kept.lacking_at = Some(check.at);
			}
		} else if kept.scanned_at.is_none() {
			kept.scanned_at = body.scanned_at.map(|at| at.timestamp());
		}
	}
	if system.baseline.is_none() {
		system.baseline = Some(check.clone());
	}
	system.latest = Some(check);
}

/// Rounded up, so that the dump never seems older than it is.
fn seconds(at: DateTime<Utc>) -> i64 {
	at.timestamp() + i64::from(at.timestamp_subsec_nanos() > 0)
}
