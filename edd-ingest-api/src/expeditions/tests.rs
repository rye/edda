//! Synthetic trips: what the journal, the captured routes and the catalog say, in
//! several orders of arrival.
mod catalog;
mod fixtures;

mod requests;

use super::{
	attribution::{Change, Changes, Outcome, Own as Seen, Reason, What, changes},
	*,
};
use chrono::{DateTime, SecondsFormat, Utc};
use edd_commander::body_scans::{BodyScans, Span};
use edd_galaxy_search::{CatalogBody, CatalogEntry, CatalogRead, CatalogState};
use edd_journal_protocol::expeditions::{BeforePlot, SystemEvidence};
use plotted_routes::reconnaissance::Plot;
use std::collections::HashMap;

/// 2026-01-01T00:00:00Z.
const START: i64 = 1_767_225_600;
const SYSTEM: i64 = 90_000_000_201;

fn moment(at: i64) -> DateTime<Utc> {
	DateTime::from_timestamp(at, 0).unwrap()
}

/// A journal event this many seconds after the start.
fn event(seconds: i64, mut fields: Value) -> Value {
	fields["timestamp"] = json!(moment(START + seconds).to_rfc3339_opts(SecondsFormat::Secs, true));
	fields
}

fn jump(seconds: i64, system: i64) -> Value {
	event(
		seconds,
		json!({"event": "FSDJump", "StarSystem": "Synthetic", "SystemAddress": system}),
	)
}

fn honk(seconds: i64, system: i64, bodies: u64) -> Value {
	event(
		seconds,
		json!({"event": "FSSDiscoveryScan", "SystemAddress": system, "BodyCount": bodies, "NonBodyCount": 0}),
	)
}

fn scan(seconds: i64, system: i64, body: u64) -> Value {
	event(
		seconds,
		json!({"event": "Scan", "ScanType": "Detailed", "SystemAddress": system, "BodyID": body,
			"BodyName": "Synthetic 1", "PlanetClass": "Icy body", "MassEM": 0.5, "WasDiscovered": false, "WasMapped": false}),
	)
}

fn journal(events: &[Value]) -> BodyScans {
	let mut scans = BodyScans::default();
	for (event, sequence) in events.iter().zip(1..) {
		scans.apply(event, sequence);
	}
	scans
}

/// What a check found in [`SYSTEM`].
#[derive(Clone, Copy, Default)]
struct Found<'a> {
	/// Seconds after the start of the newest report.
	updated: Option<i64>,
	total: Option<i64>,
	/// Body IDs with the seconds of the newest scan, or None without detail.
	bodies: &'a [(i64, Option<i64>)],
}

/// The evidence after several checks.
struct Watch {
	own: Expedition,
	is_whole: bool,
}

impl Watch {
	fn new() -> Self {
		Self {
			own: Expedition {
				id: "synthetic".into(),
				parts: vec![ExpeditionPart {
					started_at: START,
					after_sequence: 0,
					ended: None,
				}],
				legs: Vec::new(),
				stops: vec![stop(StopKind::Lead, SYSTEM)],
				systems: std::iter::once((SYSTEM.unsigned_abs(), SystemEvidence::default()))
					.collect(),
			},
			is_whole: true,
		}
	}

	fn check(mut self, seconds: i64, found: Option<Found<'_>>) -> Self {
		let after = |seconds: i64| moment(START + seconds);
		let entry = found.map(|found| CatalogEntry {
			stored_before_mark: false,
			updated_at: found.updated.map(after),
			oldest_report_at: None,
			state: CatalogState::MissingBodies,
			reported_total: found.total,
			cataloged: 0,
			lacking_detail: 0,
			route_only: found.updated.is_none(),
		});
		let read = CatalogRead {
			checked_at: after(seconds),
			dump_loaded_at: self.is_whole.then(|| after(-1000)),
			merged_at: None,
			systems: entry.map(|entry| (SYSTEM, entry)).into_iter().collect(),
		};
		let bodies = found.map_or(&[][..], |found| found.bodies).iter();
		let bodies = bodies
			.map(|(body_id, scanned)| CatalogBody {
				body_id: *body_id,
				lacks_detail: scanned.is_none(),
				scanned_at: scanned.map(after),
			})
			.collect();
		let bodies = HashMap::from([(SYSTEM, bodies)]);
		evidence::observe(&mut self.own, &[SYSTEM], &read, &bodies);
		self
	}

	fn changes(&self, events: &[Value], may_lack: bool) -> Vec<(What, Outcome, Option<Reason>)> {
		let trip = journal(events).trip(&[Span {
			started_at: START,
			after_sequence: 0,
			ended: None,
		}]);
		let found: Changes = changes(
			self.own.systems.get(&SYSTEM.unsigned_abs()),
			&Seen {
				trip: trip.systems.get(&SYSTEM.unsigned_abs()),
				may_lack,
			},
		);
		let row = |change: Change| (change.what, change.outcome, change.reason);
		found.into_keys().map(row).collect()
	}
}

fn stop(kind: StopKind, address: i64) -> ExpeditionStop {
	ExpeditionStop {
		kind,
		address: Some(address.unsigned_abs()),
		name: "Synthetic".into(),
		position_ly: [0.0; 3],
		note: None,
		skipped: false,
		leg: 0,
		added: None,
	}
}

const fn open(what: What, reason: Reason) -> (What, Outcome, Option<Reason>) {
	(what, Outcome::Unresolved, Some(reason))
}

const fn settled(what: What, outcome: Outcome) -> (What, Outcome, Option<Reason>) {
	(what, outcome, None)
}

use Outcome::{AlreadyPublic, Confirmed, NotPublished};
use What::{Body, BodyCount, Detail, System};

fn visit() -> Vec<Value> {
	vec![
		jump(600, SYSTEM),
		honk(610, SYSTEM, 3),
		scan(620, SYSTEM, 1),
	]
}

#[test]
fn partial_checks_cannot_establish_a_missing_total_or_missing_scan_detail() {
	let mut watch = Watch::new();
	watch.is_whole = false;
	let mut watch = watch.check(
		500,
		Some(Found {
			updated: Some(10),
			total: None,
			bodies: &[(1, None)],
		}),
	);
	watch.is_whole = true;
	let watch = watch.check(
		900,
		Some(Found {
			updated: Some(610),
			total: Some(3),
			bodies: &[(1, Some(620))],
		}),
	);
	assert_eq!(
		watch.changes(&visit(), false),
		[
			open(System, Reason::BaselineIncomplete),
			open(BodyCount, Reason::BaselineIncomplete),
			open(Body, Reason::BaselineIncomplete),
		]
	);
}

#[test]
fn a_later_scan_or_a_different_count_does_not_confirm_a_honk() {
	for (updated, total) in [(620, 3), (610, 4)] {
		let watch = Watch::new().check(500, None).check(
			900,
			Some(Found {
				updated: Some(updated),
				total: Some(total),
				bodies: &[(1, Some(620))],
			}),
		);
		assert!(
			watch
				.changes(&visit(), false)
				.contains(&open(BodyCount, Reason::OtherReport))
		);
	}
}

#[test]
fn additions_matching_the_journal_are_confirmed() {
	let watch = Watch::new().check(5, None).check(500, None).check(
		900,
		Some(Found {
			updated: Some(610),
			total: Some(3),
			bodies: &[(1, Some(620))],
		}),
	);
	let all = [
		settled(System, Confirmed),
		settled(BodyCount, Confirmed),
		settled(Body, Confirmed),
	];
	assert_eq!(watch.changes(&visit(), false), all);
	// Later reports of others change nothing about that.
	let later = watch.check(
		5000,
		Some(Found {
			updated: Some(4000),
			total: Some(3),
			bodies: &[(1, Some(4000))],
		}),
	);
	assert_eq!(later.changes(&visit(), false), all);
	let start = &later.own.systems[&SYSTEM.unsigned_abs()];
	assert_eq!(start.baseline.as_ref().unwrap().at, START + 5);
	assert!(start.baseline.as_ref().unwrap().known.is_none());
}

#[test]
fn a_late_publication_is_unpublished_until_it_arrives() {
	let watch = Watch::new().check(5, None).check(900, None);
	assert_eq!(
		watch.changes(&visit(), false),
		[
			settled(System, NotPublished),
			settled(BodyCount, NotPublished),
			settled(Body, NotPublished),
		]
	);
	let day = 24 * 3600;
	let published = watch.check(day, None).check(
		2 * day,
		Some(Found {
			updated: Some(610),
			total: Some(3),
			bodies: &[(1, Some(620))],
		}),
	);
	assert!(
		published
			.changes(&visit(), false)
			.iter()
			.all(|(_, outcome, _)| *outcome == Confirmed)
	);
}

#[test]
fn an_unrelated_public_update_is_never_the_commanders() {
	let watch = Watch::new().check(5, None).check(
		900,
		Some(Found {
			updated: Some(700),
			total: Some(3),
			bodies: &[(1, Some(300)), (2, Some(700))],
		}),
	);
	assert_eq!(
		watch.changes(&visit(), false),
		[
			open(System, Reason::OtherReport),
			open(BodyCount, Reason::OtherReport),
			open(Body, Reason::OtherReport),
			open(Body, Reason::NoObservation),
		]
	);
	// Nobody was there at all, or a lost record may say otherwise.
	assert_eq!(
		watch.changes(&[], false),
		[
			open(System, Reason::NoObservation),
			open(BodyCount, Reason::NoObservation),
			open(Body, Reason::NoObservation),
		]
	);
	assert!(
		watch
			.changes(&[], true)
			.iter()
			.all(|(_, _, reason)| *reason == Some(Reason::JournalGap))
	);
}

#[test]
fn a_plotted_route_is_never_a_visit() {
	// The route names the system in public before the commander is there.
	let mut watch = Watch::new()
		.check(5, None)
		.check(500, Some(Found::default()));
	let address = SYSTEM.unsigned_abs();
	assert_eq!(watch.changes(&[], false), [open(System, Reason::Route)]);
	watch = watch.check(
		900,
		Some(Found {
			updated: Some(610),
			total: Some(3),
			bodies: &[(1, Some(620))],
		}),
	);
	assert_eq!(
		watch.changes(&visit(), false),
		[
			open(System, Reason::Route),
			settled(BodyCount, Confirmed),
			settled(Body, Confirmed),
		]
	);
	// Both came between two checks, so either of them can have added it.
	let mut both = Watch::new().check(5, None).check(500, None);
	let plot = |plotted_at, class: &str| Plot {
		plotted_at,
		systems: vec![
			(1, None),
			(
				address,
				Some(BeforePlot {
					plotted_at,
					class: class.into(),
					uncertain_because: None,
				}),
			),
		],
	};
	assert!(evidence::plotted(
		&mut both.own,
		&[plot(START + 550, "not_in_catalog")]
	));
	assert_eq!(both.own.systems[&address].plotted_at, Some(START + 550));
	both = both.check(
		900,
		Some(Found {
			updated: Some(600),
			..Found::default()
		}),
	);
	assert!(
		both.changes(&visit(), false)
			.contains(&open(System, Reason::PlotOrVisit))
	);
	// The route was plotted before the trip, and the first check came after it.
	let mut before = Watch::new();
	evidence::plotted(&mut before.own, &[plot(START - 500, "not_in_catalog")]);
	assert_eq!(before.own.systems[&address].plotted_at, None);
	let before = before.check(5, Some(Found::default()));
	assert_eq!(
		before.changes(&visit(), false)[1],
		settled(BodyCount, NotPublished)
	);
	assert!(
		before
			.changes(&visit(), false)
			.contains(&open(System, Reason::Route))
	);
	// Plotting again keeps the comparison from before the first plot.
	let mut again = before.own.clone();
	evidence::plotted(
		&mut again,
		&[
			plot(START - 500, "not_in_catalog"),
			plot(START + 100, "route_only"),
		],
	);
	assert_eq!(
		again.systems[&address].before_plot,
		before.own.systems[&address].before_plot
	);
	assert_eq!(again.systems[&address].plotted_at, Some(START + 100));
}

#[test]
fn a_start_that_proves_nothing_leaves_everything_open() {
	let public = Some(Found {
		updated: Some(610),
		total: Some(3),
		bodies: &[(1, Some(620))],
	});
	let every = |watch: &Watch| -> Vec<_> {
		let all = watch.changes(&visit(), false);
		assert_eq!(all.len(), 3);
		all.into_iter().map(|(_, _, reason)| reason).collect()
	};
	assert_eq!(every(&Watch::new()), [Some(Reason::NoBaseline); 3]);
	let mut partial = Watch::new();
	partial.is_whole = false;
	let partial = partial.check(5, None).check(900, public);
	assert_eq!(every(&partial), [Some(Reason::BaselineIncomplete); 3]);
	// The commander's report was public before the first check.
	assert_eq!(
		every(&Watch::new().check(900, public)),
		[Some(Reason::LateBaseline); 3]
	);
	// The server was off for long before the visit.
	let unwatched = Watch::new().check(5, None).check(4 * 3600, None);
	let mut late = visit();
	for (event, seconds) in late.iter_mut().zip([36_000, 36_010, 36_020]) {
		*event = self::event(seconds, event.clone());
	}
	let unwatched = unwatched.check(
		36_100,
		Some(Found {
			updated: Some(36_010),
			total: Some(3),
			bodies: &[(1, Some(36_020))],
		}),
	);
	assert!(
		unwatched
			.changes(&late, false)
			.iter()
			.all(|(_, _, reason)| *reason == Some(Reason::Unwatched))
	);
}

#[test]
fn what_was_public_at_the_start_stays_so_and_only_its_detail_can_be_added() {
	let start = Some(Found {
		updated: Some(-9000),
		total: Some(3),
		bodies: &[(0, Some(-9000)), (1, None), (2, None)],
	});
	let mut events = visit();
	events.push(scan(630, SYSTEM, 0));
	events.push(scan(640, SYSTEM, 2));
	let watch = Watch::new().check(5, start);
	assert_eq!(
		watch.changes(&events, false),
		[
			settled(System, AlreadyPublic),
			settled(BodyCount, AlreadyPublic),
			settled(Body, AlreadyPublic),
			settled(Detail, NotPublished),
		]
	);
	let watch = watch.check(
		900,
		Some(Found {
			updated: Some(640),
			total: Some(3),
			bodies: &[(0, Some(630)), (1, Some(620)), (2, None)],
		}),
	);
	assert_eq!(
		watch.changes(&events, false),
		[
			settled(System, AlreadyPublic),
			settled(BodyCount, AlreadyPublic),
			settled(Body, AlreadyPublic),
			settled(Detail, Confirmed),
			settled(Detail, NotPublished),
		]
	);
}

#[test]
fn a_body_that_appears_without_a_complete_scan_is_nobodys() {
	let mut events = visit();
	events.push(scan(640, SYSTEM, 2));
	let found = |bodies| {
		Some(Found {
			updated: Some(-9000),
			total: Some(3),
			bodies,
		})
	};
	let watch = Watch::new()
		.check(5, found(&[]))
		.check(900, found(&[(2, None), (3, None)]));
	let bodies = |may_lack| -> Vec<_> {
		let all = watch.changes(&events, may_lack).into_iter();
		all.filter(|(what, ..)| matches!(what, Body | Detail))
			.collect()
	};
	assert_eq!(
		bodies(false),
		[
			// The one that `visit` scans is still missing.
			settled(Body, NotPublished),
			open(Body, Reason::NoObservation),
			open(Body, Reason::Undated)
		]
	);
	assert_eq!(
		bodies(true),
		[
			settled(Body, NotPublished),
			open(Body, Reason::JournalGap),
			open(Body, Reason::Undated)
		]
	);
}
