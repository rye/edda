//! Counting what a dump adds to systems that messages of EDDN reported before.
use super::*;
use edd_galaxy_store::{Changes, Contribution};

const SEEN: &str = "2026-01-02T00:00:00Z";
const OLDER: &str = "2026-01-01T00:00:00Z";
const NEWER: &str = "2026-01-03T00:00:00Z";
const PORT: i64 = 128_000_000;

fn address(number: u64) -> u64 {
	let place = address_of(NAME).unwrap().parts().0;
	SystemAddress::from_parts(place, number).unwrap().get()
}

fn name(number: u64) -> String {
	NAME.replace("c3-9", &format!("c3-{number}"))
}

fn with(mut base: Value, fields: &Value) -> Value {
	base.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	base
}

/// A message about a system, from the time when somebody saw it.
fn seen(schema: &str, number: u64, fields: &Value) -> Message {
	let place = json!({"StarSystem": name(number), "SystemAddress": address(number)});
	eddn(schema, SEEN, &with(place, fields))
}

fn visit(number: u64) -> Message {
	let fields = json!({
		"event": "FSDJump", "Population": 1_000, "SystemAllegiance": "Independent",
		"SystemGovernment": "$government_Democracy;", "SystemEconomy": "$economy_HighTech;",
		"SystemSecondEconomy": "$economy_Refinery;", "SystemSecurity": "$SYSTEM_SECURITY_medium;",
		"SystemFaction": {"Name": "Red"},
		"Factions": [{"Name": "Red", "Influence": 0.5, "FactionState": "Boom"}],
	});
	seen("journal/1", number, &fields)
}

/// The system as [`visit`] reports it, in the words of the dump.
fn visited() -> Value {
	json!({"population": 1_000, "allegiance": "Independent", "government": "Democracy",
		"primaryEconomy": "High Tech", "secondaryEconomy": "Refinery", "security": "Medium"})
}

fn factions(influence: f64) -> Value {
	json!({"controllingFaction": {"name": "Red"},
		"factions": [{"name": "Red", "influence": influence, "state": "Boom"}]})
}

fn scanned(number: u64) -> Message {
	let fields = json!({"event": "Scan", "BodyID": 2, "BodyName": format!("{} 1", name(number)),
		"PlanetClass": "Rocky body", "MassEM": 0.5, "SurfaceTemperature": 300.0, "Volcanism": ""});
	seen("journal/1", number, &fields)
}

fn signaled(number: u64) -> Message {
	let fields = json!({"event": "SAASignalsFound", "BodyID": 2, "BodyName": format!("{} 1", name(number)),
		"Signals": [{"Type": "$SAA_SignalType_Biological;", "Count": 1}]});
	seen("journal/1", number, &fields)
}

/// The body as [`scanned`] reports it, and more.
fn body(number: u64, id: u64, fields: &Value) -> Value {
	let planet = json!({"id64": address(number) + (id << 55), "bodyId": id,
		"name": format!("{} {}", name(number), id - 1), "type": "Planet", "subType": "Rocky body",
		"earthMasses": 0.5, "surfaceTemperature": 300.0});
	json!({"bodies": [with(planet, fields)]})
}

fn port(number: u64) -> i64 {
	PORT + number.cast_signed()
}

fn docked_at(number: u64) -> Message {
	let fields = json!({"event": "Docked", "MarketID": port(number), "StationName": "Example Port",
		"StationType": "Coriolis", "StationServices": ["Dock"],
		"LandingPads": {"Small": 1, "Medium": 2, "Large": 3}});
	seen("journal/1", number, &fields)
}

fn traded(number: u64) -> Message {
	let fields = json!({"systemName": name(number), "stationName": "Example Port",
		"marketId": port(number), "commodities": [
			{"name": "gold", "buyPrice": 0, "sellPrice": 10, "stock": 0, "demand": 5},
			{"name": "silver", "buyPrice": 0, "sellPrice": 7, "stock": 0, "demand": 5}]});
	seen("commodity/3", number, &fields)
}

fn station(number: u64, fields: &Value) -> Value {
	let station = json!({"id": port(number), "name": "Example Port"});
	json!({"stations": [with(station, fields)]})
}

fn goods(goods: &[(&str, i32)]) -> Value {
	let goods: Vec<_> = goods
		.iter()
		.map(|(symbol, price)| {
			json!({"symbol": symbol, "buyPrice": 0, "sellPrice": price, "supply": 0, "demand": 5})
		})
		.collect();
	json!({"market": {"commodities": goods}})
}

/// A line of a dump.
fn line(number: u64, at: &str, fields: &Value) -> String {
	let system = json!({"id64": address(number), "name": name(number), "date": at,
		"coords": {"x": POSITION[0], "y": POSITION[1], "z": POSITION[2]}});
	with(system, fields).to_string()
}

fn read(line: &[u8]) -> Result<Message> {
	Ok(Message::Systems(vec![spansh::read(line)?]))
}

#[derive(Clone, Copy)]
enum Fate {
	New,
	Changed,
	ChangedAndFilled,
	Filled,
	Refreshed,
	Unchanged,
	NotStored,
}

fn changes(fates: &[Fate]) -> Changes {
	let mut changes = Changes::default();
	for fate in fates {
		changes.observed += 1;
		match fate {
			Fate::New => changes.new += 1,
			Fate::Changed => changes.changed += 1,
			Fate::ChangedAndFilled => {
				changes.changed += 1;
				changes.changed_and_filled += 1;
			}
			Fate::Filled => changes.filled += 1,
			Fate::Refreshed => changes.refreshed += 1,
			Fate::Unchanged => changes.unchanged += 1,
			Fate::NotStored => changes.not_stored += 1,
		}
	}
	changes
}

struct Case {
	what: &'static str,
	/// What EDDN reported before.
	before: Vec<Message>,
	line: String,
	added: Contribution,
}

/// One case for each system, so that they do not depend on each other.
#[derive(Default)]
struct Cases(Vec<Case>);

impl Cases {
	/// `before`, `at` and `fields` make the case, and the fates are those of the
	/// system, its bodies and its stations.
	fn add(
		&mut self,
		what: &'static str,
		before: &[fn(u64) -> Message],
		(at, fields): (&str, impl FnOnce(u64) -> Value),
		[systems, bodies, stations]: [&[Fate]; 3],
	) {
		let number = self.0.len() as u64 + 20;
		self.0.push(Case {
			what,
			before: before.iter().map(|message| message(number)).collect(),
			line: line(number, at, &fields(number)),
			added: Contribution {
				systems: changes(systems),
				bodies: changes(bodies),
				stations: changes(stations),
			},
		});
	}
}

fn systems(cases: &mut Cases) {
	use Fate::{Changed, ChangedAndFilled, Filled, New, NotStored, Refreshed, Unchanged};
	let mut add = |what, before: &[fn(u64) -> Message], at, fields: Value, fate| {
		cases.add(what, before, (at, |_| fields), [&[fate], &[], &[]]);
	};
	add("nobody saw it", &[], NEWER, visited(), New);
	add(
		"no place",
		&[],
		NEWER,
		json!({"coords": null, "population": 5}),
		NotStored,
	);
	add(
		"the same again",
		&[visit],
		NEWER,
		with(visited(), &factions(0.5)),
		Refreshed,
	);
	// The time of the system is the only news.
	add("nothing is said", &[visit], NEWER, json!({}), Refreshed);
	let fewer = with(visited(), &json!({"population": 0}));
	add("zero is a value", &[visit], NEWER, fewer.clone(), Changed);
	add(
		"zero was unknown",
		&[scanned],
		NEWER,
		json!({"population": 0}),
		Filled,
	);
	let counted = with(fewer.clone(), &json!({"bodyCount": 0}));
	add("both", &[visit], NEWER, counted.clone(), ChangedAndFilled);
	add("older", &[visit], OLDER, fewer, Unchanged);
	add(
		"older, with something unknown",
		&[visit],
		OLDER,
		counted,
		Filled,
	);
	add("influence", &[visit], NEWER, factions(0.25), Changed);
	let nobody = json!({"factions": []});
	add(
		"the factions are gone",
		&[visit],
		NEWER,
		nobody.clone(),
		Changed,
	);
	add("older factions", &[visit], OLDER, nobody.clone(), Unchanged);
	add("first factions", &[scanned], NEWER, factions(0.5), Filled);
	add("known to have none", &[scanned], NEWER, nobody, Filled);
	let powers = json!({"powers": ["Aisling Duval"], "powerState": "Unoccupied",
		"powerConflictProgress": [{"power": "Aisling Duval", "progress": 0.25}]});
	add("first powers", &[scanned], NEWER, powers.clone(), Filled);
	// Somebody was there, and there were no powers.
	add("new powers", &[visit], NEWER, powers, ChangedAndFilled);
}

fn bodies(cases: &mut Cases) {
	use Fate::{Changed, ChangedAndFilled, Filled, New, Refreshed, Unchanged};
	let mut add = |what, before: &[fn(u64) -> Message], at, id, fields: Value, fates: &[Fate]| {
		let system = if at == OLDER { Unchanged } else { Refreshed };
		cases.add(
			what,
			before,
			(at, |number| body(number, id, &fields)),
			[&[system], fates, &[]],
		);
	};
	add("same body", &[scanned], NEWER, 2, json!({}), &[Refreshed]);
	let warmer = json!({"surfaceTemperature": 310.0});
	add("warmer", &[scanned], NEWER, 2, warmer.clone(), &[Changed]);
	add("older scan", &[scanned], OLDER, 2, warmer, &[Unchanged]);
	add(
		"zero gravity",
		&[scanned],
		NEWER,
		2,
		json!({"gravity": 0.0}),
		&[Filled],
	);
	add(
		"both at once",
		&[scanned],
		NEWER,
		2,
		json!({"gravity": 0.5, "surfaceTemperature": 310.0}),
		&[ChangedAndFilled],
	);
	// The same ID is another body in another system, and is stored in many here.
	add("same ID", &[visit], NEWER, 2, json!({}), &[New]);
	add(
		"a parent",
		&[scanned],
		NEWER,
		3,
		json!({"parents": [{"Star": 0}]}),
		&[New, New],
	);
	let signals = |count| json!({"signals": {"signals": {"$SAA_SignalType_Biological;": count}}});
	add("first signals", &[scanned], NEWER, 2, signals(1), &[Filled]);
	add(
		"same signals",
		&[scanned, signaled],
		NEWER,
		2,
		signals(1),
		&[Refreshed],
	);
	add(
		"more signals",
		&[scanned, signaled],
		NEWER,
		2,
		signals(2),
		&[Changed],
	);
	add(
		"no signals",
		&[scanned],
		NEWER,
		2,
		json!({"signals": {"signals": {}}}),
		&[Filled],
	);
	add(
		"first ring",
		&[scanned],
		NEWER,
		2,
		json!({"rings": [{"name": "Own Ring", "type": "Icy", "mass": 5.0}]}),
		&[Filled],
	);
}

fn stations(cases: &mut Cases) {
	use Fate::{Changed, Filled, New, NotStored, Refreshed, Unchanged};
	let mut add = |what, before: &[fn(u64) -> Message], at, fields: Value, system, fate| {
		cases.add(
			what,
			before,
			(at, |number| station(number, &fields)),
			[&[system], &[], &[fate]],
		);
	};
	add("new station", &[visit], NEWER, json!({}), Refreshed, New);
	let both = &[docked_at as fn(u64) -> Message, traded][..];
	add("same station", both, NEWER, json!({}), Refreshed, Refreshed);
	add("older visit", both, OLDER, json!({}), Unchanged, Unchanged);
	let all = [("Gold", 10), ("Silver", 7)];
	add(
		"first market",
		&[docked_at],
		NEWER,
		goods(&all),
		Refreshed,
		Filled,
	);
	add("same goods", both, NEWER, goods(&all), Refreshed, Refreshed);
	add(
		"other price",
		both,
		NEWER,
		goods(&[("Gold", 0), ("Silver", 7)]),
		Refreshed,
		Changed,
	);
	add(
		"fewer goods",
		both,
		NEWER,
		goods(&all[..1]),
		Refreshed,
		Changed,
	);
	add(
		"older goods",
		both,
		OLDER,
		goods(&all[..1]),
		Unchanged,
		Unchanged,
	);
	add(
		"other services",
		&[docked_at],
		NEWER,
		json!({"type": "Coriolis Starport", "services": ["Dock", "Repair"],
			"landingPads": {"small": 1, "medium": 2, "large": 3}}),
		Refreshed,
		Changed,
	);
	cases.add(
		"a station without a place",
		&[],
		(NEWER, |number| {
			with(station(number, &json!({})), &json!({"coords": null}))
		}),
		[&[NotStored], &[], &[NotStored]],
	);
}

/// Otherwise the cases below would count changes that only the fixture makes.
#[test]
fn both_sources_say_the_same_about_a_system() -> Result<()> {
	let one = |message| match message {
		Message::Systems(mut reports) => reports.pop().unwrap(),
		_ => unreachable!(),
	};
	let mut fields = with(visited(), &factions(0.5));
	for more in [
		body(1, 2, &json!({})),
		station(1, &goods(&[("Gold", 10), ("Silver", 7)])),
	] {
		fields = with(fields, &more);
	}
	let dump = one(read(line(1, SEEN, &fields).as_bytes())?);
	let visit = one(visit(1));
	assert_eq!(dump.society, visit.society);
	assert_eq!(dump.position, visit.position);
	assert_eq!(dump.name, visit.name);
	let (ours, theirs) = (dump.factions.unwrap(), visit.factions.unwrap());
	assert_eq!(ours.present, theirs.present);
	assert_eq!(ours.controlling, theirs.controlling);
	let scan = one(scanned(1));
	assert_eq!(dump.bodies[&2].scan, scan.bodies[&2].scan);
	assert_eq!(dump.bodies[&2].name, scan.bodies[&2].name);
	assert_eq!(dump.bodies[&2].kind, scan.bodies[&2].kind);
	let Message::Station { station, .. } = traded(1) else {
		unreachable!();
	};
	assert_eq!(dump.stations[0].market, station.market);
	// A visit always tells about powers, even if there are none.
	assert!(visit.power.is_some());
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_outcome_is_counted_and_nothing_else_changes() -> Result<()> {
	let mut cases = Cases::default();
	systems(&mut cases);
	bodies(&mut cases);
	stations(&mut cases);
	let Cases(cases) = cases;
	let pg = IsolatedPostgres::start().await?;

	// One at a time, which says what is wrong.
	let (_one, mut db, mut writer) = store(&pg).await?;
	for case in &cases {
		writer.messages(case.before.clone()).await?;
	}
	let mut total = Contribution::default();
	let mut wrong = Vec::new();
	for case in &cases {
		let (_, outcomes, added) = writer.each_measured(&[&case.line], read).await?;
		assert_eq!(outcomes, [Outcome::Merged], "{}", case.what);
		if added != case.added {
			wrong.push(format!(
				"{}: {added:#?} instead of {:#?}",
				case.what, case.added
			));
		}
		total += case.added;
	}
	assert!(wrong.is_empty(), "{}", wrong.join("\n"));
	let stored = contents(&mut db).await?;

	// The same dump again adds nothing.
	let lines: Vec<_> = cases.iter().map(|case| &case.line).collect();
	let versions_before = versions(&mut db).await?;
	let (_, _, again) = writer.each_measured(&lines, read).await?;
	let nothing = |changes: Changes| Changes {
		observed: changes.observed,
		unchanged: changes.observed - changes.not_stored,
		not_stored: changes.not_stored,
		..Changes::default()
	};
	let expected = Contribution {
		systems: nothing(total.systems),
		bodies: nothing(total.bodies),
		stations: nothing(total.stations),
	};
	assert_eq!(again, expected);
	assert_eq!(versions(&mut db).await?, versions_before);

	// In one merge the counts are the same, and so are the rows without measuring.
	for is_measured in [true, false] {
		let (_other, mut db, mut writer) = store(&pg).await?;
		for case in &cases {
			writer.messages(case.before.clone()).await?;
		}
		if is_measured {
			let (_, _, added) = writer.each_measured(&lines, read).await?;
			assert_eq!(added, total);
		} else {
			writer.each(&lines, read).await?;
		}
		assert_eq!(contents(&mut db).await?, stored, "{is_measured}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_record_counts_once_when_another_is_refused() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, _db, mut writer) = store(&pg).await?;
	// It does not fit into an index.
	let long: String = (0..20_000_u64)
		.map(|i| (i.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40).to_string())
		.collect();
	// The first two are about the same system, so the first one is committed before
	// the second one is refused, and merged again after that.
	let lines = [
		line(1, SEEN, &visited()),
		line(1, NEWER, &station(1, &json!({"name": long}))),
		line(2, SEEN, &visited()),
		"{".into(),
		line(1, NEWER, &json!({"population": 5})),
	];
	let (_, outcomes, added) = writer.each_measured(&lines, read).await?;
	assert!(matches!(
		outcomes[..],
		[
			Outcome::Merged,
			Outcome::Refused { .. },
			Outcome::Merged,
			Outcome::Unreadable(_),
			Outcome::Merged
		]
	));
	let expected = Contribution {
		systems: changes(&[Fate::New, Fate::New, Fate::Refreshed]),
		..Contribution::default()
	};
	assert_eq!(added, expected);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn messages_that_waited_for_the_dump_are_not_its_own() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let trade = envelope(
		"commodity/3",
		SEEN,
		&json!({"systemName": NAME, "stationName": "Example Port", "marketId": PORT, "commodities": []}),
	);
	let (written, _) = writer.each(&[trade], eddn::read).await?;
	assert_eq!(written.held, 1);
	let dump = [line(9, NEWER, &visited())];
	let (written, _, added) = writer.each_measured(&dump, read).await?;
	assert_eq!(written.released, 1);
	let expected = Contribution {
		systems: changes(&[Fate::New]),
		..Contribution::default()
	};
	assert_eq!(added, expected);
	let stations: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.station")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(stations, 1);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn measuring_finds_rows_by_key() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (database, mut db, writer) = store(&pg).await?;
	drop(writer);
	let (before, _) = reads(&mut db).await?;
	let mut writer = Writer::new(database.connect().await?).await?;
	// More often than the server plans a prepared statement anew.
	for day in 1..9 {
		let at = format!("2026-01-{day:02}T00:00:00Z");
		let lines: Vec<_> = (1..20)
			.map(|number| {
				let fields = with(
					with(visited(), &factions(0.5)),
					&body(number, 2, &json!({})),
				);
				let price = i32::try_from(number)? + day;
				let market = station(number, &goods(&[("Gold", price)]));
				Ok(line(number, &at, &with(fields, &market)))
			})
			.collect::<Result<_>>()?;
		let (_, _, added) = writer.each_measured(&lines, read).await?;
		assert_eq!(added.stations.observed, 19);
	}
	drop(writer);
	let (after, _) = reads(&mut db).await?;
	assert_eq!(after, before);
	Ok(())
}
