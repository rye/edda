use super::*;
use crate::{IsolatedPostgres, ingest_eddn, ingest_spansh_chunk, migrate_online, read_system};
use serde_json::json;

const MONDAY: &str = "2026-02-02T00:00:00Z";
const TUESDAY: &str = "2026-02-03T00:00:00Z";
const WEDNESDAY: &str = "2026-02-04T00:00:00Z";

fn tally(changes: &SpanshChanges, field: &str) -> FactTally {
	changes.fields.get(field).copied().unwrap_or_default()
}

fn one(set: impl FnOnce(&mut FactTally)) -> FactTally {
	let mut tally = FactTally::default();
	set(&mut tally);
	tally
}

/// Compare views that were already merged.
fn views(old: &Value, new: &Value, before: &Value, after: &Value) -> SpanshChanges {
	compare(&Views {
		records: [old.clone(), new.clone()],
		reads: [before.clone(), after.clone()],
		known: true,
	})
	.unwrap()
}

#[test]
fn each_reported_fact_has_one_outcome() {
	let body = |fields: Value| json!({"population":1,"bodies":[fields]});
	let old = body(json!({"bodyId":1,"name":"1","subType":"1","isLandable":1,"type":1}));
	let new = body(json!({
		"bodyId":1,"name":"2","subType":"2","isLandable":2,"type":1,"earthMasses":5,"age":7
	}));
	// The class already arrived, and a newer value of `isLandable` too.
	let before = body(json!({"bodyId":1,"name":"1","subType":"2","isLandable":3,"type":1}));
	let after = body(json!({
		"bodyId":1,"name":"2","subType":"2","isLandable":3,"type":1,"earthMasses":5,"age":7
	}));
	let changes = views(&old, &new, &before, &after);
	assert_eq!(tally(&changes, "body.name"), one(|t| t.changed = 1));
	assert_eq!(tally(&changes, "body.subType"), one(|t| t.known = 1));
	assert_eq!(tally(&changes, "body.isLandable"), one(|t| t.newer = 1));
	assert_eq!(tally(&changes, "body.earthMasses"), one(|t| t.added = 1));
	assert_eq!(tally(&changes, "body.age"), one(|t| t.dump_only = 1));
	// An unchanged fact is not reported.
	assert_eq!(changes.fields.len(), 5);
	assert_eq!(changes.systems.changed, 1);
	assert_eq!(
		changes.known_systems["body"],
		FactTally {
			added: 1,
			changed: 1,
			known: 1,
			newer: 1,
			dump_only: 1,
			..FactTally::default()
		}
	);
}

#[test]
fn times_number_formats_and_list_order_are_not_changes() {
	let parse = |text: &str| serde_json::from_str::<Value>(text).unwrap();
	let old = parse(
		r#"{"date":"a","population":1,"x":0.5,"factions":[{"name":"A"},{"name":"B"}],
		"stations":[{"id":7,"updateTime":"a","services":["M","S"]}]}"#,
	);
	let new = parse(
		r#"{"date":"b","population":1.0,"x":0.50,"factions":[{"name":"B"},{"name":"A"}],
		"stations":[{"id":7,"updateTime":"b","services":["S","M"],"economies":{}}],"bodies":[]}"#,
	);
	let changes = views(&old, &new, &old, &new);
	assert_eq!(changes.systems.times_only, 1);
	assert!(changes.fields.is_empty());
	// Addresses above the exact range of a double stay distinct.
	assert_ne!(canonical(&json!(u64::MAX)), canonical(&json!(u64::MAX - 1)));
}

#[test]
fn journal_names_and_units_are_the_same_fact() {
	let with = |fields: &[&Value]| {
		let mut body = json!({"bodyId":1});
		for (name, value) in fields.iter().flat_map(|fields| fields.as_object().unwrap()) {
			body[name] = value.clone();
		}
		json!({"bodies":[body]})
	};
	let dump = json!({
		"gravity":0.5,"radius":1000.0,"orbitalPeriod":2.0,"meanAnomaly":10.0,
		"orbitalInclination":4.0,"subType":"K (Yellow-Orange) Star",
		"atmosphereType":"Thin Sulphur dioxide","volcanismType":"No volcanism"
	});
	let journal = json!({
		"surfaceGravity":4.903_32,"radiusMetres":1_000_000.0,"OrbitalPeriod":172_800.5,
		"MeanAnomaly":11.0,"OrbitalInclination":5.0,"starType":"K",
		"atmosphere":"thin sulfur dioxide atmosphere",
		"volcanism":"major silicate vapour geysers volcanism"
	});
	let changes = views(
		&json!({}),
		&with(&[&dump]),
		&with(&[&journal]),
		&with(&[&journal, &dump]),
	);
	for field in [
		"gravity",
		"radius",
		"orbitalPeriod",
		"atmosphereType",
		"subType",
		"meanAnomaly",
	] {
		let field = format!("body.{field}");
		assert_eq!(tally(&changes, &field), one(|t| t.known = 1), "{field}");
	}
	// A different measurement is a change, whatever its name.
	for field in ["body.orbitalInclination", "body.volcanismType"] {
		assert_eq!(tally(&changes, field), one(|t| t.added = 1), "{field}");
	}
	assert_eq!(changes.systems.changed, 1);
}

#[test]
#[expect(
	clippy::too_many_lines,
	reason = "one table lists every known spelling pair"
)]
fn both_spellings_of_a_value_agree() {
	for (kind, field, dump, live) in [
		(
			"body",
			"subType",
			json!("High metal content world"),
			json!("High metal content body"),
		),
		(
			"body",
			"subType",
			json!("Metal-rich body"),
			json!("Metal rich body"),
		),
		(
			"body",
			"subType",
			json!("Rocky Ice world"),
			json!("Rocky ice body"),
		),
		(
			"body",
			"subType",
			json!("Earth-like world"),
			json!("Earthlike body"),
		),
		(
			"body",
			"subType",
			json!("Class III gas giant"),
			json!("Sudarsky class III gas giant"),
		),
		(
			"system",
			"government",
			json!("Prison"),
			json!("$government_PrisonColony;"),
		),
		(
			"system",
			"primaryEconomy",
			json!("High Tech"),
			json!("$economy_HighTech;"),
		),
		(
			"system",
			"primaryEconomy",
			json!("Agriculture"),
			json!("$economy_Agri;"),
		),
		(
			"system",
			"security",
			json!("Low"),
			json!("$SYSTEM_SECURITY_low;"),
		),
		(
			"system",
			"security",
			json!("Anarchy"),
			json!("$GAlAXY_MAP_INFO_state_anarchy;"),
		),
		(
			"system",
			"security",
			json!("Low Criminal"),
			json!("$GAlAXY_MAP_SECURITY_low_criminal;"),
		),
		(
			"station",
			"government",
			json!("Private Ownership"),
			json!("$government_Carrier;"),
		),
		(
			"station",
			"type",
			json!("Drake-Class Carrier"),
			json!("FleetCarrier"),
		),
		(
			"station",
			"type",
			json!("Coriolis Starport"),
			json!("Coriolis"),
		),
		(
			"station",
			"type",
			json!("Planetary Outpost"),
			json!("CraterOutpost"),
		),
		(
			"station",
			"carrierDockingAccess",
			json!("Squadron Friends"),
			json!("squadronfriends"),
		),
		(
			"station",
			"services",
			json!(["Dock", "Workshop", "Missions Generated", "Market"]),
			json!(["Commodities", "Docking", "Engineering", "missionsgenerated"]),
		),
		(
			"body",
			"belts",
			json!([{"mass":1.3638e17}]),
			json!([{"mass":136_380_000_000_000_000_u64}]),
		),
		(
			"system",
			"factions",
			json!([{"name":"A","influence":0.030_242,"state":"Civil War","government":"Corporate"}]),
			json!([{"name":"A","influence":0.030_2,"state":"Civil War","happiness":"x"}]),
		),
		(
			"station",
			"market.commodities",
			json!([{"name":"Gold","symbol":"Gold","category":"Metals","supply":1,"buyPrice":2}]),
			json!([{"name":"gold","symbol":"gold","supply":1,"buyPrice":2,"meanPrice":9}]),
		),
	] {
		assert_eq!(
			meaning(kind, field, &dump),
			meaning(kind, field, &live),
			"{field} {live}"
		);
	}
	for (field, a, b) in [
		(
			"subType",
			"Class I gas giant",
			"Sudarsky class II gas giant",
		),
		("subType", "Rocky body", "Icy body"),
	] {
		assert_ne!(
			meaning("body", field, &json!(a)),
			meaning("body", field, &json!(b))
		);
	}
	assert_ne!(
		meaning("system", "security", &json!("Low")),
		meaning("system", "security", &json!("$SYSTEM_SECURITY_high;"))
	);
}

#[test]
fn ring_signals_are_apart_from_the_ring() {
	let ring = |fields: Value| {
		let mut ring = json!({"name":"A Ring","mass":5});
		for (name, value) in fields.as_object().unwrap() {
			ring[name] = value.clone();
		}
		json!({"bodies":[{"bodyId":1,"rings":[ring]}]})
	};
	let dump = ring(json!({"id64":9,"mass":5.0,"signals":{"updateTime":"a","signals":{"Gold":1}}}));
	let changes = views(&json!({}), &dump, &ring(json!({})), &dump);
	assert_eq!(tally(&changes, "body.rings"), one(|t| t.known = 1));
	assert_eq!(
		tally(&changes, "body.rings.signals"),
		one(|t| t.dump_only = 1)
	);
	assert_eq!(changes.systems.dump_only, 1);
}

#[test]
fn batches_add_up() {
	let batch = views(
		&json!({}),
		&json!({"population":1}),
		&json!({}),
		&json!({"population":1}),
	);
	let mut total = batch.clone();
	total += batch;
	assert_eq!((total.systems.compared, total.systems.changed), (2, 2));
	assert_eq!(tally(&total, "system.population"), one(|t| t.added = 2));
}

fn dump(address: u64, time: &str, population: u64, body_class: &str, supply: u64) -> Value {
	json!({
		"id64":address,"name":format!("System {address}"),"coords":{"x":1,"y":2,"z":3},"date":time,
		"population":population,
		"bodies":[{"bodyId":1,"name":"One","subType":body_class,"updateTime":time}],
		"stations":[{"id":address * 100,"name":"Port","type":"Coriolis Starport","updateTime":time,
			"market":{"updateTime":time,"commodities":[
				{"name":"Gold","symbol":"Gold","supply":supply,"buyPrice":5,"sellPrice":4,"demand":0}
			]}}]
	})
}

fn scan(address: u64, time: &str, body_class: &str) -> Value {
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0.0"},
		"message":{
			"event":"Scan","timestamp":time,"SystemAddress":address,"StarPos":[1,2,3],
			"StarSystem":format!("System {address}"),"BodyID":1,"BodyName":"One","PlanetClass":body_class
		}
	})
}

/// Facts that projection derives for entity rows, which the preview leaves out.
fn without_derived(mut system: Value) -> Value {
	for station in system["stations"].as_array_mut().into_iter().flatten() {
		station.as_object_mut().unwrap().remove("landingPads");
	}
	system
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL dump comparison proof"]
async fn a_preview_predicts_the_import_and_writes_nothing() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let first = [1, 2, 3, 4].map(|address| dump(address, MONDAY, 10, "Old", 1));
	ingest_spansh_chunk(&mut db, &first, "monday").await?;
	// System 2 got the dump's news live, and system 3 something newer.
	ingest_eddn(&mut db, &scan(2, TUESDAY, "New"), "eddn").await?;
	ingest_eddn(&mut db, &scan(3, WEDNESDAY, "Newer"), "eddn").await?;

	let second = [
		dump(1, TUESDAY, 10, "New", 2),
		dump(2, TUESDAY, 10, "New", 1),
		dump(3, TUESDAY, 10, "New", 1),
		dump(4, TUESDAY, 10, "Old", 1),
		dump(5, TUESDAY, 10, "New", 1),
	];
	let changes = preview_spansh_changes(&mut db, &second).await?;
	assert_eq!(
		changes.systems,
		SystemTally {
			compared: 5,
			new: 1,
			changed: 1,
			dump_only: 0,
			covered: 2,
			times_only: 1,
			future: 0,
		}
	);
	assert_eq!(
		tally(&changes, "body.subType"),
		FactTally {
			changed: 1,
			known: 1,
			newer: 1,
			..FactTally::default()
		}
	);
	assert_eq!(
		tally(&changes, "station.market.commodities"),
		one(|t| t.changed = 1)
	);

	// The predicted reads are the reads after the import.
	let mut expected = Vec::new();
	for (address, (_, new)) in chunks::preview(&mut db, &second).await? {
		let mut observed = Observations::default();
		for (query, keys) in [(SYSTEMS_AND_BODIES, &address), (LISTED_STATIONS, &address)] {
			let keys = if query == LISTED_STATIONS {
				vec![format!("{keys}00")]
			} else {
				vec![keys.clone()]
			};
			let mut rows = sqlx::query(query).bind(keys);
			if query == SYSTEMS_AND_BODIES {
				rows = rows.bind(super::super::LAST_BODY);
			}
			observed.fetch(&mut db, rows).await?;
		}
		let read = view(&address, new, Some(&observed))?;
		expected.push((address.parse::<u64>()?, read));
	}
	let before: (i64, i64) = written(&mut db).await?;
	preview_spansh_changes(&mut db, &second).await?;
	assert_eq!(written(&mut db).await?, before);

	ingest_spansh_chunk(&mut db, &second, "tuesday").await?;
	for (address, expected) in expected {
		let read = read_system(&mut db, address).await?.context("system")?;
		let (read, expected) = (without_derived(read), without_derived(expected));
		let (read, expected) = (facts(&read)?, facts(&expected)?);
		for (fact, value) in &expected {
			assert!(
				same(fact, read.get(fact), Some(value)),
				"{address} {fact:?}"
			);
		}
	}

	// An imported dump has nothing left to add.
	let again = preview_spansh_changes(&mut db, &second).await?;
	assert_eq!((again.systems.times_only, again.fields.len()), (5, 0));
	pg.stop().await?;
	Ok(())
}

async fn written(db: &mut PgConnection) -> Result<(i64, i64)> {
	Ok(sqlx::query_as(
		"SELECT (SELECT count(*) FROM edda_galaxy.evidence),
			(SELECT count(*) FROM edda_galaxy.system_record_chunk)",
	)
	.fetch_one(db)
	.await?)
}
