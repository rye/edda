//! The private read of a trip.
use super::attribution::{self, Changes};
use crate::read_models::Position;
use chrono::{DateTime, SecondsFormat, Utc};
use edd_commander::body_scans::{BodyScans, Span, SystemTrip, Trip};
use edd_journal_protocol::expeditions::{
	CatalogCheck, Expedition, ExpeditionStop, Expeditions, StopKind, SystemEvidence,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const CAVEAT: &str = "Your journal says what you observed. A public addition is confirmed only if the catalog lacked it shortly before and the public report that brought it has the time of your own event; whether you mapped a body is never published. Plotting a route is no visit. A system or body that was missing from the catalog, or that the game called undiscovered when you scanned it, is no award of a first discovery.";

/// How far the commander is with a stop.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
	/// It has no address, so nothing can be matched.
	Untracked,
	Planned,
	/// A captured route leads there. That is no visit.
	Plotted,
	Visited,
	Honked,
	Surveyed,
}

/// What the commander observed, for one system or for several.
#[derive(Default, Serialize)]
struct Observed {
	arrivals: u64,
	systems_visited: u64,
	systems_honked: u64,
	systems_surveyed: u64,
	bodies_found: u64,
	stars: u64,
	planets: u64,
	planets_mapped: u64,
	rings_mapped: u64,
	belt_clusters: u64,
	unclassified: u64,
	/// `WasDiscovered` was false when the commander first scanned the body in the
	/// trip. It counts stars and planets.
	game_undiscovered: u64,
	/// `WasMapped` was false, and the commander mapped the planet.
	game_unmapped: u64,
}

impl Observed {
	fn add(&mut self, trip: &SystemTrip) {
		let survey = &trip.survey;
		self.arrivals += trip.arrivals;
		self.systems_visited += u64::from(trip.visited());
		self.systems_honked += u64::from(survey.discovery_scan.is_some());
		self.systems_surveyed += u64::from(survey.complete == Some(true));
		self.bodies_found += survey.bodies_found;
		self.stars += survey.stars;
		self.planets += survey.planets;
		self.planets_mapped += survey.planets_mapped;
		self.rings_mapped += survey.rings_mapped;
		self.belt_clusters += survey.belt_clusters;
		self.unclassified += survey.unclassified;
		let bodies = trip.bodies.values().filter(|body| body.counted);
		for body in bodies {
			self.game_undiscovered += u64::from(body.was_discovered == Some(false));
			self.game_unmapped += u64::from(body.mapped && body.was_mapped == Some(false));
		}
	}
}

fn time(at: i64) -> Option<String> {
	Some(DateTime::<Utc>::from_timestamp(at, 0)?.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn short(own: &Expedition) -> Value {
	json!({
		"id": own.id,
		"is_active": own.is_active(),
		"started_at": own.parts.first().and_then(|part| time(part.started_at)),
		"ended_at": own.ended_at().and_then(time),
		"stops": own.stops.len(),
		"first_stop": own.stops.first().map(|stop| &stop.name),
		"last_stop": own.stops.last().map(|stop| &stop.name),
	})
}

fn check(check: &CatalogCheck) -> Value {
	json!({
		"checked_at": time(check.at),
		"is_complete": check.is_complete(),
		"catalog": check.known.as_ref().map(|known| json!({
			"state": known.state,
			"route_only": known.route_only,
			"last_reported_at": known.updated_at.and_then(time),
			"reported_total": known.reported_total,
			"cataloged": known.cataloged,
			"lacking_detail": known.lacking_detail,
		})),
	})
}

fn comparison(evidence: Option<&SystemEvidence>) -> Value {
	json!({
		"start": evidence.and_then(|system| system.baseline.as_ref()).map(check),
		"latest": evidence.and_then(|system| system.latest.as_ref()).map(check),
		"before_plot": evidence.and_then(|system| system.before_plot.as_ref()).map(|before| json!({
			"plotted_at": time(before.plotted_at),
			"class": before.class,
			"uncertain_because": before.uncertain_because,
		})),
	})
}

fn rows(changes: &Changes) -> Vec<Value> {
	changes
		.iter()
		.map(|(change, count)| {
			json!({"what": change.what, "outcome": change.outcome, "reason": change.reason, "count": count})
		})
		.collect()
}

struct Context<'a> {
	own: &'a Expedition,
	trip: Trip,
	/// A record of the trip may be missing from what was read.
	may_lack: bool,
}

impl Context<'_> {
	fn changes(&self, address: u64) -> Changes {
		let trip = self.trip.systems.get(&address);
		attribution::changes(
			self.own.systems.get(&address),
			&attribution::Own {
				trip,
				may_lack: self.may_lack,
			},
		)
	}

	fn status(&self, stop: &ExpeditionStop) -> Status {
		let Some(address) = stop.address else {
			return Status::Untracked;
		};
		let trip = self.trip.systems.get(&address);
		// The trip can begin where it ends.
		let is_back = |trip: &&SystemTrip| stop.kind != StopKind::Return || trip.arrivals > 0;
		match trip.filter(|trip| trip.visited()).filter(is_back) {
			Some(trip) if trip.survey.complete == Some(true) => Status::Surveyed,
			Some(trip) if trip.survey.discovery_scan.is_some() => Status::Honked,
			Some(_) => Status::Visited,
			None => {
				let evidence = self.own.systems.get(&address);
				if evidence.is_some_and(|system| system.plotted_at.is_some()) {
					Status::Plotted
				} else {
					Status::Planned
				}
			}
		}
	}

	fn stop(&self, index: usize, status: Status, is_passed: bool) -> Value {
		let stop = &self.own.stops[index];
		let trip = stop
			.address
			.and_then(|address| self.trip.systems.get(&address));
		let evidence = stop
			.address
			.and_then(|address| self.own.systems.get(&address));
		json!({
			"kind": stop.kind,
			"address": stop.address.map(|address| address.to_string()),
			"name": stop.name,
			"position_ly": stop.position_ly,
			"note": stop.note,
			"status": status,
			"is_done": is_done(stop, status),
			"is_skipped": stop.skipped,
			"is_passed": is_passed,
			"plotted_at": evidence.and_then(|system| system.plotted_at).and_then(time),
			"observed": trip.map(observed),
			"comparison": comparison(evidence),
			"changes": stop.address.map_or_default(|address| rows(&self.changes(address))),
		})
	}
}

/// A fuel stop needs no survey.
fn is_done(stop: &ExpeditionStop, status: Status) -> bool {
	match stop.kind {
		StopKind::Lead => status == Status::Surveyed,
		StopKind::Fuel | StopKind::Return => status >= Status::Visited,
	}
}

fn observed(trip: &SystemTrip) -> Value {
	let mut sum = Observed::default();
	sum.add(trip);
	let survey = &trip.survey;
	let mut value = json!(sum);
	value["began_here"] = json!(trip.began_here);
	value["first_arrived_at"] = json!(trip.first_arrived_at.and_then(time));
	value["last_arrived_at"] = json!(trip.last_arrived_at.and_then(time));
	value["body_count"] = json!(survey.body_count);
	value["bodies_not_found"] = json!(survey.bodies_not_found);
	value["complete"] = json!(survey.complete);
	value["may_be_outdated"] = json!(survey.may_be_outdated || survey.mapped_may_be_outdated);
	value
}

fn full(own: &Expedition, scans: &BodyScans, position: Position, is_checked: bool) -> Value {
	let trip: Vec<_> = own
		.parts
		.iter()
		.map(|part| Span {
			started_at: part.started_at,
			after_sequence: part.after_sequence,
			ended: part.ended.map(|end| (end.at, end.sequence)),
		})
		.collect();
	let trip = scans.trip(&trip);
	let context = Context {
		own,
		may_lack: position.is_behind()
			|| trip.lost_records > 0
			|| trip.truncated
			|| trip.commander_reset,
		trip,
	};
	let statuses: Vec<_> = own.stops.iter().map(|stop| context.status(stop)).collect();
	let reached = statuses
		.iter()
		.rposition(|status| *status >= Status::Visited);
	let is_passed = |index: usize| {
		reached.is_some_and(|reached| index < reached) && statuses[index] < Status::Visited
	};
	let stops: Vec<_> = (0..own.stops.len())
		.map(|index| context.stop(index, statuses[index], is_passed(index)))
		.collect();
	// A system can be two stops, and counts once.
	let planned: BTreeSet<_> = own.stops.iter().filter_map(|stop| stop.address).collect();
	let (mut on_plan, mut elsewhere) = (Observed::default(), Observed::default());
	for (address, trip) in &context.trip.systems {
		if planned.contains(address) {
			on_plan.add(trip);
		} else {
			elsewhere.add(trip);
		}
	}
	let mut changes = [Changes::new(), Changes::new()];
	let all: BTreeSet<_> = own
		.systems
		.keys()
		.chain(context.trip.systems.keys())
		.chain(&planned)
		.collect();
	for address in all {
		let sum = &mut changes[usize::from(!planned.contains(address))];
		for (change, count) in context.changes(*address) {
			*sum.entry(change).or_default() += count;
		}
	}
	let count = |test: &dyn Fn(usize) -> bool| (0..own.stops.len()).filter(|i| test(*i)).count();
	let mut answer = short(own);
	answer["parts"] = json!(
		own.parts
			.iter()
			.map(|part| json!({
				"started_at": time(part.started_at),
				"ended_at": part.ended.and_then(|end| time(end.at)),
			}))
			.collect::<Vec<_>>()
	);
	answer["progress"] = json!({
		"stops": own.stops.len(),
		"done": count(&|i| is_done(&own.stops[i], statuses[i])),
		"skipped": count(&|i| own.stops[i].skipped && !is_done(&own.stops[i], statuses[i])),
		"passed": count(&is_passed),
		"remaining": count(&|i| !own.stops[i].skipped && !is_done(&own.stops[i], statuses[i])),
	});
	answer["baseline"] = baseline(own, &planned, is_checked);
	answer["jumps"] = json!(context.trip.jumps);
	answer["on_plan"] = json!({"observed": on_plan, "changes": rows(&changes[0])});
	answer["elsewhere"] = json!({"observed": elsewhere, "changes": rows(&changes[1])});
	answer["journal"] = json!({
		"may_be_incomplete": context.may_lack,
		"is_behind": position.is_behind(),
		"lost_records": context.trip.lost_records,
		"is_truncated": context.trip.truncated,
		"commander_reset": context.trip.commander_reset,
	});
	answer["stops"] = json!(stops);
	answer
}

/// How the start was compared with the catalog.
fn baseline(own: &Expedition, planned: &BTreeSet<u64>, is_checked: bool) -> Value {
	let checks = |pick: fn(&SystemEvidence) -> Option<&CatalogCheck>| {
		planned
			.iter()
			.filter_map(|address| own.systems.get(address))
			.filter_map(pick)
			.collect::<Vec<_>>()
	};
	let first = checks(|system| system.baseline.as_ref());
	let latest = checks(|system| system.latest.as_ref());
	// The catalog can't be asked for an address that its column can't hold.
	let possible = planned
		.iter()
		.filter(|address| i64::try_from(**address).is_ok())
		.count();
	json!({
		"status": if first.len() >= possible {
			"complete"
		} else if !first.is_empty() {
			"partial"
		} else if is_checked {
			"pending"
		} else {
			"not_configured"
		},
		"systems": planned.len(),
		"checked": first.len(),
		"is_whole_catalog": !first.is_empty() && first.iter().all(|check| check.is_complete()),
		"first_checked_at": first.iter().map(|check| check.at).min().and_then(time),
		"last_checked_at": latest.iter().map(|check| check.at).max().and_then(time),
	})
}

pub(super) fn view(
	kept: &Expeditions,
	chosen: Option<usize>,
	scans: &BodyScans,
	position: Position,
	is_checked: bool,
) -> Value {
	json!({
		"schema_version": 1,
		// The newest first.
		"expeditions": kept.expeditions.iter().rev().map(short).collect::<Vec<_>>(),
		"selected": chosen
			.and_then(|index| kept.expeditions.get(index))
			.map(|own| full(own, scans, position, is_checked)),
		"caveat": CAVEAT,
	})
}
