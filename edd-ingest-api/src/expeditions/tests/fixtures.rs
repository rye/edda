//! The dashboard's fixtures of a trip: what the read answers for a synthetic one.
use super::*;
use edd_commander_state::unsold_data::UnsoldData;
use std::fmt::Write as _;

const FILE: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../apps/edd-ui/test/expedition-progress-fixtures.ts"
);
const HEAD: &str = "\
// Written by `EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib expeditions::tests::fixtures`
// from the synthetic trip in edd-ingest-api/src/expeditions/tests/fixtures.rs.
import type { ExpeditionsFeed, TrailFeed } from \"../src/next/explorer/expedition/progress\";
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
		leg: 0,
		added: None,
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
			"BodyName": "Synthetic A", "StarType": "K", "StellarMass": 0.7, "DistanceFromArrivalLS": 0.0, "WasDiscovered": true, "WasMapped": false}),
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
	start(&mut kept, Aim::Survey.into(), stops(), &[], START, position).unwrap();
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

/// What the unsold data knows after the same events.
fn unsold(events: &[Value]) -> UnsoldData {
	let mut unsold = UnsoldData::default();
	for (event, sequence) in events.iter().zip(1..) {
		unsold.apply(event, sequence);
	}
	unsold
}

fn arrival(seconds: i64, system: i64, name: &str, place: [f64; 3]) -> Value {
	event(
		seconds,
		json!({"event": "FSDJump", "StarSystem": name, "SystemAddress": system, "StarPos": place}),
	)
}

fn world(seconds: i64, system: i64, body: u64, class: &str, seen_before: bool) -> Value {
	event(
		seconds,
		json!({"event": "Scan", "ScanType": "Detailed", "SystemAddress": system, "BodyID": body, "BodyName": format!("Synthetic {body}"),
			"PlanetClass": class, "TerraformState": "Terraformable", "MassEM": 0.8, "DistanceFromArrivalLS": 400.0,
			"WasDiscovered": seen_before, "WasMapped": seen_before, "WasFootfalled": seen_before}),
	)
}

fn mapped(seconds: i64, system: i64, body: u64) -> Value {
	event(
		seconds,
		json!({"event": "SAAScanComplete", "SystemAddress": system, "BodyID": body, "BodyName": format!("Synthetic {body}"), "ProbesUsed": 4, "EfficiencyTarget": 6}),
	)
}

const BEND: [i64; 5] = [
	90_000_000_501,
	90_000_000_502,
	90_000_000_503,
	90_000_000_504,
	90_000_000_505,
];

/// When the aim changed, and the last record before that.
const CHANGED: (i64, u64) = (4000, 17);
const ADDED: (i64, u64) = (6000, 26);

/// Two systems to earn from, then two that nobody had seen, with samples on the last.
fn changing_events() -> Vec<Value> {
	let sample = |seconds, species: &str, name: &str| {
		event(
			seconds,
			json!({"event": "ScanOrganic", "ScanType": "Analyse", "SystemAddress": BEND[3], "Body": 6, "Genus": "$Synthetic_Genus;",
				"Species": species, "Species_Localised": name, "WasLogged": false}),
		)
	};
	vec![
		event(
			-5000,
			json!({"event": "SellOrganicData", "BioData": [{"Species": "$Synthetic_Moss;", "Value": 4_500_000, "Bonus": 0}]}),
		),
		arrival(-900, HOME, "Synthuea Start", [0.0, 0.0, 0.0]),
		arrival(300, NORTH[0], "Synthuea North 1", [0.0, 0.0, 18.0]),
		star(302, NORTH[0]),
		honk(310, NORTH[0], 3),
		world(420, NORTH[0], 1, "High metal content body", true),
		world(430, NORTH[0], 2, "Water world", true),
		mapped(1100, NORTH[0], 1),
		mapped(1500, NORTH[0], 2),
		event(
			1510,
			json!({"event": "FSSAllBodiesFound", "SystemAddress": NORTH[0], "Count": 3}),
		),
		arrival(2000, BEND[0], "Synthuea Bend 1", [14.0, 3.0, 26.0]),
		arrival(2100, EAST[0], "Synthuea East 1", [36.0, 0.0, 0.0]),
		star(2102, EAST[0]),
		honk(2110, EAST[0], 12),
		world(2200, EAST[0], 1, "High metal content body", true),
		mapped(3300, EAST[0], 1),
		arrival(3900, BEND[1], "Synthuea Bend 2", [48.0, -4.0, 14.0]),
		// The aim changes here.
		honk(4100, BEND[1], 1),
		arrival(4300, BEND[2], "Synthuea Bend 3", [52.0, 6.0, 31.0]),
		star(4302, BEND[2]),
		honk(4310, BEND[2], 7),
		world(4400, BEND[2], 1, "Earthlike body", false),
		mapped(5000, BEND[2], 1),
		arrival(5400, BEND[3], "Synthuea Bend 4", [38.0, 2.0, 47.0]),
		honk(5410, BEND[3], 9),
		world(5500, BEND[3], 6, "High metal content body", false),
		// Two stops are added here.
		event(
			6300,
			json!({"event": "Disembark", "OnPlanet": true, "SystemAddress": BEND[3], "BodyID": 6}),
		),
		sample(6900, "$Synthetic_Moss;", "Synthetic moss"),
		sample(7600, "$Synthetic_Fungus;", "Synthetic fungus"),
	]
}

fn changing_trip(scans: &BodyScans) -> Expeditions {
	let at = |(seconds, sequence): (i64, u64)| {
		(START + seconds, Position::at(sequence, sequence, false))
	};
	let mut kept = Expeditions::default();
	let plan: Vec<_> = stops()
		.into_iter()
		.filter(|stop| stop.kind == StopKind::Lead)
		.collect();
	let (now, position) = at((0, 2));
	start(&mut kept, Aim::Payday.into(), plan, &[], now, position).unwrap();
	let id = "00000000-0000-4000-8000-000000000002".to_owned();
	kept.expeditions[0].id = id.clone();
	let mut change = |when, action| {
		let (now, position) = at(when);
		alter(&mut kept, id.clone(), action, now, scans, position).unwrap();
	};
	change(
		CHANGED,
		Action::ChangeAim {
			goal: Aim::FirstLight.into(),
			stops: Vec::new(),
			keep: false,
		},
	);
	let place = |kind, address: i64, name: &str, position_ly| ExpeditionStop {
		name: name.into(),
		position_ly,
		..stop(kind, address)
	};
	change(
		ADDED,
		Action::AddStops {
			stops: vec![
				ExpeditionStop {
					note: Some("no record of how many bodies there are".into()),
					..place(
						StopKind::Lead,
						BEND[4],
						"Synthuea Bend 5",
						[22.0, -5.0, 58.0],
					)
				},
				place(StopKind::Return, HOME, "Synthuea Start", [0.0; 3]),
			],
			next: false,
		},
	);
	kept
}

fn changing_feeds() -> Vec<(&'static str, Value)> {
	let events = changing_events();
	let (scans, unsold) = (journal(&events), unsold(&events));
	let last = u64::try_from(events.len()).unwrap();
	let position = Position::at(last, last, false);
	let kept = changing_trip(&scans);
	assert!(kept.valid());
	let journal = view::Journal {
		scans: &scans,
		unsold: &unsold,
		position,
	};
	let own = &kept.expeditions[0];
	let trail = view::Context::new(own, &scans, position).trail;
	vec![
		(
			"changedExpedition",
			view::view(&kept, Some(0), journal, true),
		),
		("changedTrail", trail::steps(own, &trail, &unsold, None)),
	]
}

fn feeds() -> Vec<(&'static str, Value)> {
	let events = events();
	let (scans, unsold) = (journal(&events), unsold(&events));
	let position = Position::at(17, 17, false);
	let read = |kept: &Expeditions, chosen, position, is_checked| {
		let journal = view::Journal {
			scans: &scans,
			unsold: &unsold,
			position,
		};
		view::view(kept, chosen, journal, is_checked)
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
	let mut feeds = vec![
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
	];
	feeds.extend(changing_feeds());
	feeds
}

fn opening(name: &str) -> String {
	let kind = if name.ends_with("Trail") {
		"TrailFeed"
	} else {
		"ExpeditionsFeed"
	};
	format!("export const {name}: {kind} = ")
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

#[test]
fn a_changed_trip_shows_its_legs_and_what_each_brought() {
	let trip = &feeds_by_name("changedExpedition")["selected"];
	let stop = |index: usize| {
		let stop = &trip["stops"][index];
		(
			stop["status"].as_str().unwrap(),
			stop["leg"].as_u64().unwrap(),
			stop["is_left_out"] == true,
		)
	};
	assert_eq!(stop(0), ("surveyed", 0, false));
	assert_eq!(stop(1), ("planned", 0, true));
	assert_eq!(stop(2), ("honked", 0, false), "reached, and not left out");
	assert_eq!(stop(4), ("planned", 0, true));
	assert_eq!(stop(5), ("planned", 1, false));
	// The commander began there, and has not come back.
	assert_eq!(stop(6), ("planned", 1, false));
	assert_eq!(
		trip["progress"],
		json!({"stops": 2, "done": 0, "skipped": 0, "passed": 0, "remaining": 2})
	);
	let legs = trip["legs"].as_array().unwrap();
	let of = |key: &str| legs.iter().map(|leg| leg[key].clone()).collect::<Vec<_>>();
	assert_eq!(of("aim"), ["payday", "first_light"]);
	assert_eq!(of("jumps"), [4, 2]);
	assert_eq!(of("samples"), [0, 2]);
	assert_eq!(of("untrodden"), [0, 1]);
	assert_eq!(of("stops")[0], json!({"all": 5, "done": 1, "left_out": 3}));
	for key in [
		"jumps",
		"bodies",
		"mapped",
		"credits",
		"played_seconds",
		"honked",
	] {
		let sum: u64 = legs.iter().map(|leg| leg[key].as_u64().unwrap()).sum();
		assert_eq!(sum, trip["total"][key].as_u64().unwrap(), "{key}");
	}
	// Everything of the trip is still aboard, and nothing else.
	assert_eq!(trip["total"]["credits"], trip["unsold"]["credits"]);
	assert_eq!(legs[1]["sample_credits"], 4_500_000);
	assert_eq!(legs[1]["possible_bonus"], 18_000_000);
	assert_eq!(legs[1]["unvalued"], 1, "a species that was never sold");
	let trail = feeds_by_name("changedTrail");
	let steps = trail["steps"].as_array().unwrap();
	let way: Vec<_> = steps
		.iter()
		.map(|step| step["by"].as_str().unwrap())
		.collect();
	assert_eq!(
		way,
		[
			"began", "jump", "jump", "jump", "jump", "began", "jump", "jump"
		]
	);
	assert_eq!(trail["through"], trip["trail_through"]);
	assert_eq!(steps.last().unwrap()["address"], trip["place"]["address"]);
	assert_eq!(steps[2].get("credits"), None, "nothing was found there");
}

fn feeds_by_name(name: &str) -> Value {
	let found = feeds().into_iter().find(|(own, _)| *own == name);
	found.unwrap().1
}

impl From<Aim> for Goal {
	fn from(aim: Aim) -> Self {
		Self { aim, minutes: None }
	}
}
