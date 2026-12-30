//! The private read of a trip.
use super::{
	attribution::{self, Changes},
	trail,
};
use crate::read_models::Position;
use chrono::{DateTime, SecondsFormat, Utc};
use edd_commander_state::{
	body_scans::{BodyScans, LegStart, MARGIN_SECONDS, SystemTrip, Trail, Trip},
	unsold_data::UnsoldData,
};
use edd_journal_protocol::expeditions::{
	CatalogCheck, Expedition, ExpeditionStop, Expeditions, StopKind, SystemEvidence,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const CAVEAT: &str = "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.";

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

/// What the journal says, up to one moment.
#[derive(Clone, Copy)]
pub(super) struct Journal<'a> {
	pub(super) scans: &'a BodyScans,
	pub(super) unsold: &'a UnsoldData,
	pub(super) position: Position,
}

pub(super) fn time(at: i64) -> Option<String> {
	Some(DateTime::<Utc>::from_timestamp(at, 0)?.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn short(own: &Expedition) -> Value {
	json!({
		"id": own.id,
		"is_active": own.is_active(),
		"started_at": own.parts.first().and_then(|part| time(part.started_at)),
		"ended_at": own.ended_at().and_then(time),
		"aims": own.legs().iter().map(|leg| leg.aim).collect::<Vec<_>>(),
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

pub(super) struct Context<'a> {
	own: &'a Expedition,
	pub(super) trip: Trip,
	pub(super) trail: Trail,
	/// A record of the trip may be missing from what was read.
	may_lack: bool,
}

/// What became of a stop, for a change of the plan.
#[derive(Clone, Copy)]
pub(super) struct State {
	/// The commander reached it.
	pub(super) there: bool,
	pub(super) is_done: bool,
	/// It is still to be made.
	pub(super) is_left: bool,
}

#[derive(Clone, Copy)]
struct Reached {
	status: Status,
	/// They have been there since the stop was added.
	there: bool,
}

impl<'a> Context<'a> {
	pub(super) fn new(own: &'a Expedition, scans: &BodyScans, position: Position) -> Self {
		let parts: Vec<_> = own.parts.iter().map(super::span).collect();
		let legs = own.legs().into_iter().map(|leg| LegStart {
			started_at: leg.started_at,
			after_sequence: leg.after_sequence,
		});
		let trip = scans.trip(&parts);
		Self {
			own,
			trail: scans.trail(&parts, &legs.collect::<Vec<_>>()),
			may_lack: position.is_behind()
				|| trip.lost_records > 0
				|| trip.truncated
				|| trip.commander_reset,
			trip,
		}
	}

	/// Whether the commander was in the system at any time of the trip.
	pub(super) fn visited(&self, address: u64) -> bool {
		self.trip
			.systems
			.get(&address)
			.is_some_and(SystemTrip::visited)
	}

	pub(super) fn stops(&self) -> Vec<State> {
		let stops = self.own.stops.iter();
		stops
			.map(|stop| {
				let Reached { status, there } = self.reached(stop);
				let is_done = is_done(stop, status);
				State {
					there,
					is_done,
					is_left: !stop.skipped && !is_done && stop.leg == self.own.leg(),
				}
			})
			.collect()
	}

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

	fn reached(&self, stop: &ExpeditionStop) -> Reached {
		let Some(address) = stop.address else {
			return Reached {
				status: Status::Untracked,
				there: false,
			};
		};
		let trip = self.trip.systems.get(&address);
		let trip = trip.filter(|trip| trip.visited());
		// The trip can begin where it ends.
		let is_return = stop.kind == StopKind::Return;
		let there = match stop.added {
			None => trip.is_some_and(|trip| !is_return || trip.arrivals > 0),
			Some(added) => {
				self.trail.arrived_after(address, added.after_sequence)
					|| !is_return && self.trail.place_at(added.after_sequence) == Some(address)
			}
		};
		// What was found earlier in the trip need not be found again.
		let trip = trip.filter(|trip| {
			there || stop.kind == StopKind::Lead && trip.survey.complete == Some(true)
		});
		let status = match trip {
			Some(trip) if trip.survey.complete == Some(true) => Status::Surveyed,
			Some(trip) if trip.survey.discovery_scan.is_some() => Status::Honked,
			Some(_) => Status::Visited,
			None => {
				let evidence = self.own.systems.get(&address);
				let plotted_at = evidence.and_then(|system| system.plotted_at);
				let is_new = |at: i64| {
					stop.added
						.is_none_or(|added| at >= added.at - MARGIN_SECONDS)
				};
				if plotted_at.is_some_and(is_new) {
					Status::Plotted
				} else {
					Status::Planned
				}
			}
		};
		Reached { status, there }
	}

	fn stop(&self, index: usize, Reached { status, there }: Reached, is_passed: bool) -> Value {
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
			"leg": stop.leg,
			"is_left_out": stop.leg < self.own.leg() && !there && !is_done(stop, status),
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
		StopKind::Fuel | StopKind::Return | StopKind::Waypoint => status >= Status::Visited,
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

fn full(own: &Expedition, journal: Journal<'_>, is_checked: bool) -> Value {
	let Journal {
		scans,
		unsold,
		position,
	} = journal;
	let context = Context::new(own, scans, position);
	let reached: Vec<_> = own.stops.iter().map(|stop| context.reached(stop)).collect();
	// The stops of earlier legs are over, whatever became of them.
	let is_open = |index: usize| own.stops[index].leg == own.leg();
	let last = (0..own.stops.len()).rfind(|&index| is_open(index) && reached[index].there);
	let is_passed = |index: usize| {
		is_open(index)
			&& last.is_some_and(|last| index < last)
			&& !reached[index].there
			&& !is_done(&own.stops[index], reached[index].status)
	};
	let stops: Vec<_> = (0..own.stops.len())
		.map(|index| context.stop(index, reached[index], is_passed(index)))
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
	let done = |index: usize| is_done(&own.stops[index], reached[index].status);
	let count = |test: &dyn Fn(usize) -> bool| {
		let stops = (0..own.stops.len()).filter(|index| is_open(*index));
		stops.filter(|index| test(*index)).count()
	};
	let legs = own.legs();
	// Those that made room are still counted.
	let gone = legs[own.leg()];
	let gone_done = gone.forgotten_done;
	let gone_skipped = gone.forgotten_stops.saturating_sub(gone_done);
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
		"stops": count(&|_| true) + gone.forgotten_stops,
		"done": count(&done) + gone_done,
		"skipped": count(&|i| own.stops[i].skipped && !done(i)) + gone_skipped,
		"passed": count(&is_passed),
		"remaining": count(&|i| !own.stops[i].skipped && !done(i)),
	});
	let (mut brought, total) = trail::totals(own, &legs, &context.trail, unsold);
	for (index, (row, leg)) in brought.iter_mut().zip(&legs).enumerate() {
		let of_leg = |test: &dyn Fn(usize) -> bool| {
			let stops = (0..own.stops.len()).filter(|stop| own.stops[*stop].leg == index);
			stops.filter(|stop| test(*stop)).count()
		};
		let is_over = index < own.leg();
		let forgotten = if is_over { leg.forgotten_left_out } else { 0 };
		row["stops"] = json!({
			"all": of_leg(&|_| true) + leg.forgotten_stops,
			"done": of_leg(&done) + leg.forgotten_done,
			"left_out": of_leg(&|i| is_over && !reached[i].there && !done(i)) + forgotten,
		});
	}
	answer["legs"] = json!(brought);
	answer["total"] = total;
	answer["unsold"] = trail::at_risk(unsold);
	answer["place"] = json!(context.trail.steps.last().map(trail::place));
	answer["trail_through"] = json!(context.trail.through.map(|sequence| sequence.to_string()));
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
	journal: Journal<'_>,
	is_checked: bool,
) -> Value {
	json!({
		"schema_version": 1,
		// The newest first.
		"expeditions": kept.expeditions.iter().rev().map(short).collect::<Vec<_>>(),
		"selected": chosen
			.and_then(|index| kept.expeditions.get(index))
			.map(|own| full(own, journal, is_checked)),
		"caveat": CAVEAT,
	})
}
