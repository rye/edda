//! The dashboard's fixtures of a trip: what the read answers for a synthetic one.
use super::*;
use std::fmt::Write as _;

const FILE: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../apps/edd-ui/test/expedition-progress-fixtures.ts"
);
const HEAD: &str = "\
// Written by `EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib expeditions::tests::fixtures`
// from the synthetic trip in edd-ingest-api/src/expeditions/tests/fixtures.rs.
import type { ExpeditionsFeed } from \"../src/next/explorer/expedition/progress\";
";

const HOME: i64 = 90_000_000_001;
const NORTH: [i64; 2] = [90_000_000_101, 90_000_000_102];
const EAST: [i64; 3] = [90_000_000_201, 90_000_000_202, 90_000_000_203];
const FUEL: i64 = 90_000_000_401;
const ELSEWHERE: i64 = 90_000_000_901;

/// The places are those of the planner's fixtures.
fn stops() -> Vec<ExpeditionStop> {
	let place = |kind, address: i64, name: &str, position_ly, note: Option<&str>| ExpeditionStop {
		kind,
		address: Some(address.unsigned_abs()),
		name: name.into(),
		position_ly,
		note: note.map(str::to_owned),
		skipped: false,
	};
	let lead = StopKind::Lead;
	vec![
		place(
			lead,
			NORTH[0],
			"Synthuea North 1",
			[0.0, 0.0, 18.0],
			Some("2 bodies missing from the records"),
		),
		place(
			lead,
			NORTH[1],
			"Synthuea North 2",
			[0.0, 0.0, 36.0],
			Some("3 bodies missing from the records"),
		),
		place(
			lead,
			EAST[0],
			"Synthuea East 1",
			[36.0, 0.0, 0.0],
			Some("9 bodies missing from the records, 2 planets reported as unmapped"),
		),
		place(
			StopKind::Fuel,
			FUEL,
			"Synthuea Lantern",
			[72.0, 0.0, 0.0],
			None,
		),
		place(
			lead,
			EAST[1],
			"Synthuea East 2",
			[54.0, 0.0, 0.0],
			Some("12 bodies missing from the records"),
		),
		place(
			lead,
			EAST[2],
			"Synthuea East 3",
			[90.0, 0.0, 0.0],
			Some("14 bodies missing from the records"),
		),
		place(
			StopKind::Return,
			HOME,
			"Synthuea Start",
			[0.0, 0.0, 0.0],
			None,
		),
	]
}

fn star(seconds: i64, system: i64) -> Value {
	event(
		seconds,
		json!({"event": "Scan", "ScanType": "AutoScan", "SystemAddress": system, "BodyID": 0,
			"BodyName": "Synthetic A", "StarType": "K", "WasDiscovered": true, "WasMapped": false}),
	)
}

/// One stop is surveyed, one was passed, one is skipped, one has a part of its
/// bodies, and the last ones remain.
fn events() -> Vec<Value> {
	vec![
		jump(-900, HOME),
		jump(600, NORTH[0]),
		star(602, NORTH[0]),
		honk(610, NORTH[0], 3),
		scan(620, NORTH[0], 1),
		jump(900, ELSEWHERE),
		// Late, from the system before.
		scan(901, NORTH[0], 2),
		honk(910, ELSEWHERE, 4),
		scan(920, ELSEWHERE, 1),
		jump(1200, NORTH[0]),
		event(
			1300,
			json!({"event": "SAAScanComplete", "SystemAddress": NORTH[0], "BodyID": 1, "BodyName": "Synthetic A 1"}),
		),
		jump(1500, EAST[0]),
		star(1502, EAST[0]),
		honk(1510, EAST[0], 12),
		scan(1520, EAST[0], 1),
		scan(1530, EAST[0], 2),
		jump(1800, FUEL),
	]
}

struct Known {
	address: i64,
	updated: i64,
	total: Option<i64>,
	bodies: Vec<(i64, i64)>,
}

fn known(address: i64, updated: i64, total: Option<i64>, bodies: &[(i64, i64)]) -> Known {
	Known {
		address,
		updated,
		total,
		bodies: bodies.to_vec(),
	}
}

fn check(own: &mut Expedition, seconds: i64, systems: &[Known]) {
	let after = |seconds: i64| moment(START + seconds);
	let count = |known: &Known| i64::try_from(known.bodies.len()).unwrap();
	let read = CatalogRead {
		checked_at: after(seconds),
		dump_loaded_at: Some(after(-90_000)),
		merged_at: None,
		systems: systems
			.iter()
			.map(|known| {
				let entry = CatalogEntry {
					stored_before_mark: false,
					updated_at: Some(after(known.updated)),
					oldest_report_at: None,
					state: match known.total {
						None => CatalogState::NoTotal,
						Some(total) if total == count(known) => CatalogState::CountMatches,
						Some(_) => CatalogState::MissingBodies,
					},
					reported_total: known.total,
					cataloged: count(known),
					lacking_detail: 0,
					route_only: false,
				};
				(known.address, entry)
			})
			.collect(),
	};
	let bodies = systems
		.iter()
		.map(|known| {
			let bodies = known.bodies.iter().map(|(body_id, at)| CatalogBody {
				body_id: *body_id,
				lacks_detail: false,
				scanned_at: Some(after(*at)),
			});
			(known.address, bodies.collect())
		})
		.collect();
	let asked: Vec<_> = evidence::addresses(own).into_iter().collect();
	evidence::observe(own, &asked, &read, &bodies);
}

fn trip() -> Expedition {
	let position = Position::at(1, 1, false);
	let mut kept = Expeditions::default();
	start(&mut kept, stops(), &[], START, position).unwrap();
	let mut own = kept.expeditions.remove(0);
	own.id = "00000000-0000-4000-8000-000000000001".into();
	own.stops[1].skipped = true;
	let old = -5_000_000;
	let start = |address, total| known(address, old, total, &[(0, old)]);
	let others = [HOME, FUEL, NORTH[1], EAST[1], EAST[2]];
	let all = |first: [Known; 2]| -> Vec<Known> {
		let others = others.map(|address| start(address, Some(20)));
		first.into_iter().chain(others).collect()
	};
	check(
		&mut own,
		3,
		&all([start(NORTH[0], None), start(EAST[0], Some(12))]),
	);
	check(
		&mut own,
		550,
		&all([start(NORTH[0], None), start(EAST[0], Some(12))]),
	);
	// The count was visible before the later scans changed the system time.
	check(
		&mut own,
		615,
		&all([
			known(NORTH[0], 610, Some(3), &[(0, 602)]),
			start(EAST[0], Some(12)),
		]),
	);
	let north = |bodies| known(NORTH[0], 901, Some(3), bodies);
	check(
		&mut own,
		1100,
		&all([north(&[(0, 602), (1, 620)]), start(EAST[0], Some(12))]),
	);
	// Somebody else reports in the east too.
	let east = known(
		EAST[0],
		1700,
		Some(12),
		&[(0, 1502), (1, 1520), (2, 1700), (3, 1690)],
	);
	check(&mut own, 1850, &all([north(&[(0, 602), (1, 620)]), east]));
	let plot = |plotted_at, to: &[i64]| Plot {
		plotted_at,
		systems: to.iter().map(|to| (to.unsigned_abs(), None)).collect(),
	};
	evidence::plotted(
		&mut own,
		&[
			plot(START + 100, &[HOME, NORTH[0], NORTH[1]]),
			plot(START + 1810, &[FUEL, EAST[1]]),
		],
	);
	own
}

fn feeds() -> Vec<(&'static str, Value)> {
	let scans = journal(&events());
	let position = Position::at(17, 17, false);
	let read = |kept: &Expeditions, chosen, position, is_checked| {
		view::view(kept, chosen, &scans, position, is_checked)
	};
	let active = Expeditions {
		expeditions: vec![trip()],
	};
	assert!(active.valid());
	let mut finished = active.clone();
	finished.expeditions[0].parts[0].ended = Some(ExpeditionEnd {
		at: START + 1900,
		sequence: 17,
	});
	let mut unchecked = active.clone();
	for system in unchecked.expeditions[0].systems.values_mut() {
		*system = SystemEvidence::default();
	}
	vec![
		("activeExpedition", read(&active, Some(0), position, true)),
		(
			"finishedExpedition",
			read(&finished, Some(0), position, true),
		),
		(
			"uncheckedExpedition",
			read(&unchecked, Some(0), Position::at(17, 19, true), true),
		),
		("pastExpeditions", read(&finished, None, position, true)),
		(
			"noExpeditions",
			read(&Expeditions::default(), None, position, true),
		),
	]
}

fn opening(name: &str) -> String {
	format!("export const {name}: ExpeditionsFeed = ")
}

/// Set `EDDINGTON_WRITE_DOCS=1` to rewrite the file after the read has changed.
#[test]
fn the_dashboard_fixtures_are_what_the_read_answers() {
	let feeds = feeds();
	if std::env::var_os("EDDINGTON_WRITE_DOCS").is_some() {
		let mut file = HEAD.to_owned();
		for (name, feed) in &feeds {
			let mut text = Vec::new();
			let tabs = serde_json::ser::PrettyFormatter::with_indent(b"\t");
			serde::Serialize::serialize(
				feed,
				&mut serde_json::Serializer::with_formatter(&mut text, tabs),
			)
			.unwrap();
			let text = String::from_utf8(text).unwrap();
			write!(file, "\n{}{text};\n", opening(name)).unwrap();
		}
		std::fs::write(FILE, file).unwrap();
	}
	let file = std::fs::read_to_string(FILE).unwrap();
	for (name, feed) in feeds {
		let (_, rest) = file.split_once(&opening(name)).expect(name);
		let (written, _) = rest.split_once("\n};\n").expect(name);
		let written: Value = serde_json::from_str(&format!("{written}\n}}")).unwrap();
		assert_eq!(
			written, feed,
			"{name} has changed: run again with EDDINGTON_WRITE_DOCS=1"
		);
	}
	let trip = &feeds_by_name("activeExpedition")["selected"];
	assert_eq!(
		trip["progress"],
		json!({"stops": 7, "done": 2, "skipped": 1, "passed": 1, "remaining": 4})
	);
	assert_eq!(trip["on_plan"]["observed"]["bodies_found"], 6);
}

fn feeds_by_name(name: &str) -> Value {
	let found = feeds().into_iter().find(|(own, _)| *own == name);
	found.unwrap().1
}
