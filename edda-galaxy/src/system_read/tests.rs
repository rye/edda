use super::*;
use crate::{
	IsolatedPostgres, begin_system_read, ingest_eddn, ingest_spansh_chunk, migrate_online,
	read_body, read_system,
};

const OLD: &str = "2026-01-01T00:00:00Z";
const DUMP: &str = "2026-02-01T00:00:00Z";
const NEW: &str = "2026-03-01T00:00:00Z";
const NEW_STAMP: &str = "2026-03-01T00:00:00.000000000Z";
const BACTERIUM: &str = "$Codex_Ent_Bacterial_Genus_Name;";
const BIOLOGY: &str = "$SAA_SignalType_Biological;";

fn journal(event: &str, address: u64, time: &str, extra: &Value) -> Value {
	let mut message = json!({
		"event":event,"timestamp":time,"SystemAddress":address,
		"StarSystem":format!("System {address}"),"StarPos":[1,2,3]
	});
	for (field, value) in extra.as_object().unwrap() {
		message[field] = value.clone();
	}
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
		"header":{"gameversion":"4.0.0"},"message":message
	})
}

fn commodity(market: u64, system: &str, time: &str, stock: u64) -> Value {
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/commodity/3",
		"header":{"gameversion":"4.0.0"},
		"message":{
			"systemName":system,"stationName":format!("Market {market}"),"marketId":market,
			"timestamp":time,"commodities":[
				{"name":"gold","stock":stock,"buyPrice":7,"sellPrice":6,"demand":0,"meanPrice":9}
			]
		}
	})
}

fn dump_market(time: &str, supply: u64) -> Value {
	json!({
		"updateTime":time,"prohibitedCommodities":["Slaves"],
		"commodities":[{
			"name":"Gold","symbol":"Gold","category":"Metals","commodityId":128_049_154,
			"supply":supply,"buyPrice":5,"sellPrice":4,"demand":0
		}]
	})
}

/// A station belongs to one system, so each address gets its own market IDs.
fn market(address: u64, number: u64) -> u64 {
	address.wrapping_mul(1000).wrapping_add(number)
}

fn dump(address: u64) -> Value {
	json!({
		"id64":address,"name":format!("System {address}"),"coords":{"x":1,"y":2,"z":3},"date":DUMP,
		"population":100,
		"bodies":[
			{
				"bodyId":1,"name":"One","type":"Planet","subType":"dump","gravity":0.5,
				"materials":{"Iron":10.0},"updateTime":DUMP,
				"signals":{
					"updateTime":DUMP,"signals":{"$SAA_SignalType_Human;":1,BIOLOGY:1},
					"genuses":[BACTERIUM]
				},
				"atmosphereComposition":{"Sulphur dioxide":100.0},
				"rings":[{
					"name":"One A Ring","type":"Icy","mass":5.0,"innerRadius":1.0,"outerRadius":2.0,
					"id64":99,"signals":{"updateTime":DUMP,"signals":{"Platinum":2}}
				}]
			},
			{"bodyId":2,"name":"Two","subType":"dump","updateTime":DUMP,"stations":[
				{"id":market(address, 77),"name":"Ground","type":"Settlement","updateTime":DUMP,
					"market":dump_market(DUMP, 10)}
			]}
		],
		"stations":[
			{"id":market(address, 42),"name":"Port","type":"Coriolis Starport","updateTime":DUMP,
				"services":["Shipyard","Market"],"economies":{"Extraction":100.0},
				"market":dump_market(DUMP, 10)},
			{"id":market(address, 50),"name":"CAR-001","type":"Drake-Class Carrier","updateTime":DUMP}
		]
	})
}

fn member<'a>(system: &'a Value, list: &str, field: &str, number: u64) -> Option<&'a Value> {
	system[list]
		.as_array()?
		.iter()
		.find(|member| member[field].as_u64() == Some(number))
}

fn body(system: &Value, number: u64) -> &Value {
	member(system, "bodies", "bodyId", number).expect("listed body")
}

fn station(system: &Value, market: u64) -> Option<&Value> {
	member(system, "stations", "id", market)
}

/// The fixture's databases use the C locale, where punctuation sorts by byte.
/// The default provider of other clusters orders `:` and `;` differently.
async fn linguistic_database(pg: &IsolatedPostgres) -> Result<PgConnection> {
	let mut db = pg.connect().await?;
	sqlx::query(
		"CREATE DATABASE linguistic TEMPLATE template0
		LOCALE_PROVIDER icu ICU_LOCALE 'en-US' LOCALE 'C'",
	)
	.execute(&mut db)
	.await?;
	let mut db = PgConnection::connect_with(&pg.options().database("linguistic")).await?;
	let reversed: bool = sqlx::query_scalar("SELECT '12;'::text < '12:'::text")
		.fetch_one(&mut db)
		.await?;
	assert!(reversed, "expected punctuation in linguistic order");
	migrate_online(&mut db).await?;
	Ok(db)
}

async fn agree_on_bodies(db: &mut PgConnection, address: u64) -> Result<Value> {
	let system = read_system(db, address).await?.context("system")?;
	for listed in system["bodies"].as_array().into_iter().flatten() {
		let number = listed["bodyId"].as_u64().context("body ID")?;
		assert_eq!(
			read_body(db, address, number).await?.as_ref(),
			Some(listed),
			"{address}:{number}"
		);
	}
	Ok(system)
}

async fn bodies(db: &mut PgConnection) -> Result<()> {
	let neighbors = [12, 123, 1, u64::MAX];
	let records: Vec<_> = neighbors.map(dump).into();
	ingest_spansh_chunk(db, &records, "dump").await?;
	for address in neighbors {
		// Without newer observations the record is unchanged except for the
		// lowercase material names.
		let mut expected = dump(address);
		expected["bodies"][0]["materials"] = json!({"iron":10.0});
		let system = agree_on_bodies(db, address).await?;
		assert_eq!(system, expected);
	}

	let scan = json!({
		"BodyID":1,"BodyName":"One","PlanetClass":"eddn","Radius":1000.0,"SurfaceGravity":4.9,
		"Materials":[{"Name":"Iron","Percent":12.0}],
		"AtmosphereComposition":[
			{"Name":"CarbonDioxide","Percent":60.0},{"Name":"Nitrogen","Percent":40.0}
		],
		"Rings":[
			{"Name":"One A Ring","RingClass":"eRingClass_MetalRich","MassMT":6.0,"InnerRad":3.0,"OuterRad":4.0},
			{"Name":"One A Belt","RingClass":"eRingClass_Metalic","MassMT":7.0,"InnerRad":5.0,"OuterRad":6.0}
		],
		"Signals":[{"Type":"$SAA_SignalType_Geological;","Count":3}]
	});
	ingest_eddn(db, &journal("Scan", 12, NEW, &scan), "eddn").await?;
	let stale = json!({"BodyID":2,"BodyName":"Stale","PlanetClass":"stale","StarType":"K"});
	ingest_eddn(db, &journal("Scan", 12, OLD, &stale), "eddn").await?;
	for (address, number) in [(12, 9), (12, u64::MAX), (123, 45), (1, 23), (u64::MAX, 9)] {
		let new = json!({
			"BodyID":number,"BodyName":format!("{address} {number}"),
			"Signals":[{"Type":BIOLOGY,"Count":2}],"Genuses":[{"Genus":BACTERIUM}]
		});
		ingest_eddn(db, &journal("SAASignalsFound", address, NEW, &new), "eddn").await?;
	}

	let system = agree_on_bodies(db, 12).await?;
	let numbers = |system: &Value| -> Vec<u64> {
		let bodies = system["bodies"].as_array().unwrap().iter();
		bodies
			.map(|body| body["bodyId"].as_u64().unwrap())
			.collect()
	};
	assert_eq!(numbers(&system), [1, 2, 9, u64::MAX]);
	let one = body(&system, 1);
	assert_eq!(one["subType"], "eddn");
	assert_eq!(one["type"], "Planet");
	assert_eq!(one["materials"], json!({"iron":12.0}));
	// Values in other units keep their own names.
	assert_eq!(
		(&one["gravity"], &one["surfaceGravity"]),
		(&json!(0.5), &json!(4.9))
	);
	assert_eq!(one["radiusMetres"], json!(1000.0));
	assert_eq!(
		one["atmosphereComposition"],
		json!({"Carbon dioxide":60.0,"Nitrogen":40.0})
	);
	// The later count has no biology, so the earlier genera no longer hold.
	assert_eq!(
		one["signals"],
		json!({"updateTime":NEW_STAMP,"signals":{"$SAA_SignalType_Geological;":3}})
	);
	assert_eq!(
		one["rings"],
		json!([{
			"name":"One A Ring","type":"Metal Rich","mass":6.0,"innerRadius":3.0,"outerRadius":4.0,
			"id64":99,"signals":{"updateTime":DUMP,"signals":{"Platinum":2}}
		}])
	);
	assert_eq!(
		one["belts"],
		json!([{"name":"One A Belt","type":"Metallic","mass":7.0,"innerRadius":5.0,"outerRadius":6.0}])
	);
	assert!(one.get(body_values::SCAN_FIELD).is_none());

	let two = body(&system, 2);
	assert_eq!(
		(&two["name"], &two["subType"]),
		(&json!("Two"), &json!("dump"))
	);
	// A field only the older observation has is still known.
	assert_eq!(two["starType"], "K");
	assert_eq!(
		body(&system, 9)["signals"],
		json!({"updateTime":NEW_STAMP,"signals":{BIOLOGY:2},"genuses":[BACTERIUM]})
	);
	assert!(body(&system, 9).get("genuses").is_none());

	for (address, expected) in [(123, [1, 2, 45]), (1, [1, 2, 23]), (u64::MAX, [1, 2, 9])] {
		let system = agree_on_bodies(db, address).await?;
		assert_eq!(numbers(&system), expected, "{address}");
		assert_eq!(body(&system, 1)["subType"], "dump");
	}
	assert!(read_body(db, 12, 45).await?.is_none());
	Ok(())
}

async fn stations(db: &mut PgConnection) -> Result<()> {
	let huge = u64::MAX - 1;
	// System 2 is known only from observations; 3 has nothing at all.
	for (market, kind) in [(60, "Outpost"), (huge, "Coriolis")] {
		let docked = json!({
			"MarketID":market,"StationName":"Found","StationType":kind,
			"StationServices":["commodities"],"LandingPads":{"Small":1,"Medium":1,"Large":0},
			"StationEconomies":[
				{"Name":"$economy_HighTech;","Proportion":0.29},{"Name":"$economy_Agri;","Proportion":0.71}
			]
		});
		ingest_eddn(db, &journal("Docked", 2, NEW, &docked), "eddn").await?;
	}
	let system = agree_on_bodies(db, 2).await?;
	assert_eq!(system["name"], "System 2");
	assert!(system.get("bodies").is_none());
	assert_eq!(system["stations"].as_array().context("stations")?.len(), 2);
	assert_eq!(
		station(&system, huge),
		Some(&json!({
			"id":huge,"name":"Found","type":"Coriolis","services":["Commodities"],
			"landingPads":{"small":1,"medium":1,"large":0},
			"economies":{"High Tech":29.0,"Agriculture":71.0}
		}))
	);
	assert!(read_system(db, 3).await?.is_none());
	assert!(read_body(db, 3, 1).await?.is_none());
	assert!(read_body(db, 2, 1).await?.is_none());

	// The carrier leaves 12 for 2. Only its newest position counts.
	let carrier = market(12, 50);
	let jump = json!({"MarketID":carrier,"StationName":"CAR-001","StationType":"FleetCarrier"});
	ingest_eddn(db, &journal("CarrierJump", 2, OLD, &jump), "eddn").await?;
	assert!(station(&agree_on_bodies(db, 12).await?, carrier).is_some());
	assert!(station(&agree_on_bodies(db, 2).await?, carrier).is_none());
	ingest_eddn(db, &journal("CarrierJump", 2, NEW, &jump), "eddn").await?;
	let system = agree_on_bodies(db, 12).await?;
	assert!(station(&system, carrier).is_none());
	assert!(station(&system, market(12, 42)).is_some());
	let system = agree_on_bodies(db, 2).await?;
	assert_eq!(
		station(&system, carrier).context("carrier")?["name"],
		"CAR-001"
	);

	// A market report names its system without the address.
	let later = "2026-03-02T00:00:00Z";
	ingest_eddn(db, &commodity(60, "System 2", later, 3), "eddn").await?;
	let system = agree_on_bodies(db, 2).await?;
	assert_eq!(
		station(&system, 60).context("station")?["market"],
		json!({"updateTime":"2026-03-02T00:00:00.000000000Z","commodities":[
			{"symbol":"gold","name":"gold","supply":3,"buyPrice":7,"sellPrice":6,"demand":0,"meanPrice":9}
		]})
	);
	ingest_eddn(db, &commodity(carrier, "System 123", later, 3), "eddn").await?;
	assert!(station(&agree_on_bodies(db, 2).await?, carrier).is_none());
	assert!(station(&agree_on_bodies(db, 123).await?, carrier).is_some());
	// Back where the record lists it, with nothing but the name to say so.
	let latest = "2026-03-03T00:00:00Z";
	ingest_eddn(db, &commodity(carrier, "System 12", latest, 3), "eddn").await?;
	let system = agree_on_bodies(db, 12).await?;
	let listed = station(&system, carrier).context("returned carrier")?;
	assert_eq!(listed["market"]["commodities"][0]["supply"], 3);

	// A name that two systems share places neither of them.
	let twin = journal("FSDJump", 4, NEW, &json!({"StarSystem":"System 2"}));
	ingest_eddn(db, &twin, "eddn").await?;
	assert!(station(&agree_on_bodies(db, 2).await?, 60).is_none());
	assert!(agree_on_bodies(db, 4).await?.get("stations").is_none());
	Ok(())
}

async fn markets(db: &mut PgConnection) -> Result<()> {
	let (port, ground) = (market(5, 42), market(5, 77));
	ingest_spansh_chunk(db, &[dump(5)], "dump").await?;
	for (market, time) in [(port, OLD), (ground, NEW)] {
		ingest_eddn(db, &commodity(market, "System 5", time, 55), "eddn").await?;
	}
	let system = agree_on_bodies(db, 5).await?;
	assert_eq!(station(&system, port), dump(5)["stations"].get(0));
	let nested = &body(&system, 2)["stations"][0];
	assert_eq!(nested["name"], format!("Market {ground}"));
	assert_eq!(
		nested["market"],
		json!({
			"updateTime":NEW_STAMP,"prohibitedCommodities":["Slaves"],
			"commodities":[{
				"name":"Gold","symbol":"Gold","category":"Metals","commodityId":128_049_154,
				"supply":55,"buyPrice":7,"sellPrice":6,"demand":0,"meanPrice":9
			}]
		})
	);
	assert!(station(&system, ground).is_none());

	// A station nested under a body can leave as well.
	let docked = json!({"MarketID":ground,"StationName":"Ground"});
	let moved = journal("Docked", 6, "2026-03-03T00:00:00Z", &docked);
	ingest_eddn(db, &moved, "eddn").await?;
	let system = agree_on_bodies(db, 5).await?;
	assert_eq!(body(&system, 2)["stations"], json!([]));
	assert!(station(&agree_on_bodies(db, 6).await?, ground).is_some());
	Ok(())
}

async fn repeated_listings(db: &mut PgConnection) -> Result<()> {
	let (address, port) = (20, market(20, 42));
	ingest_spansh_chunk(db, &[dump(address)], "dump").await?;
	let mut later = dump(address);
	later["date"] = json!(NEW);
	let mut moved = later["stations"].as_array_mut().unwrap().remove(0);
	moved["updateTime"] = json!(NEW);
	moved["name"] = json!("Moved");
	later["bodies"][0]["updateTime"] = json!(NEW);
	later["bodies"][0]["stations"] = json!([moved]);
	ingest_spansh_chunk(db, &[later], "later dump").await?;
	let record = chunks::record(db, &address.to_string())
		.await?
		.context("record")?;
	let listed = chunks::stations(&record.system)?
		.iter()
		.filter(|(_, station)| station["id"].as_u64() == Some(port))
		.count();
	assert_eq!(listed, 2, "the record must hold both listings");

	let system = agree_on_bodies(db, address).await?;
	assert!(station(&system, port).is_none());
	let nested = body(&system, 1)["stations"].as_array().context("nested")?;
	assert_eq!(nested.len(), 1);
	assert_eq!(nested[0]["name"], "Moved");
	assert!(station(&system, market(address, 50)).is_some());
	Ok(())
}

async fn system_shapes(db: &mut PgConnection) -> Result<()> {
	let mut known = dump(21);
	known["controllingFaction"] =
		json!({"name":"Known","allegiance":"Empire","government":"Feudal","state":"Boom"});
	ingest_spansh_chunk(db, &[known], "dump").await?;
	let jump = |faction: &str| {
		json!({
			"StarPos":[4,5,6],"SystemFaction":{"Name":faction,"FactionState":"CivilUnrest"},
			"Factions":[{
				"Name":faction,"FactionState":"CivilUnrest","Government":"Feudal","Influence":0.5,
				"Allegiance":"Empire","ActiveStates":[{"State":"PublicHoliday"}],
				"RecoveringStates":[{"State":"Boom","Trend":0}]
			}]
		})
	};
	ingest_eddn(db, &journal("FSDJump", 21, NEW, &jump("Known")), "eddn").await?;
	let system = agree_on_bodies(db, 21).await?;
	assert_eq!(system["coords"], json!({"x":4,"y":5,"z":6}));
	assert_eq!(
		system["factions"],
		json!([{
			"name":"Known","state":"Civil Unrest","government":"Feudal","influence":0.5,
			"allegiance":"Empire","activeStates":[{"state":"Public Holiday"}],
			"recoveringStates":[{"state":"Boom","trend":0}]
		}])
	);
	assert_eq!(
		system["controllingFaction"],
		json!({"name":"Known","allegiance":"Empire","government":"Feudal","state":"Civil Unrest"})
	);
	let later = journal("FSDJump", 21, "2026-03-02T00:00:00Z", &jump("Other"));
	ingest_eddn(db, &later, "eddn").await?;
	assert_eq!(
		read_system(db, 21).await?.context("system")?["controllingFaction"],
		json!({"name":"Other","state":"Civil Unrest"})
	);

	let orbit = json!({"BodyID":30,"SemiMajorAxis":1.5,"Eccentricity":0.1});
	ingest_eddn(db, &journal("ScanBaryCentre", 21, NEW, &orbit), "eddn").await?;
	let star = json!({"BodyID":31,"BodyName":"Star","StarType":"K"});
	ingest_eddn(db, &journal("Scan", 21, NEW, &star), "eddn").await?;
	let system = agree_on_bodies(db, 21).await?;
	assert_eq!(body(&system, 30)["type"], "Barycentre");
	assert_eq!(body(&system, 31)["type"], "Star");
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL merged system read proof"]
async fn merged_reads_agree_in_every_collation() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut plain = pg.create_database().await?.connect().await?;
	migrate_online(&mut plain).await?;
	let mut linguistic = linguistic_database(&pg).await?;
	for db in [&mut plain, &mut linguistic] {
		bodies(db).await?;
		stations(db).await?;
		markets(db).await?;
		repeated_listings(db).await?;
		system_shapes(db).await?;
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL statement and snapshot proof"]
async fn a_read_uses_constant_statements_and_one_snapshot() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let (mut db, mut writer) = (database.connect().await?, database.connect().await?);
	migrate_online(&mut db).await?;
	let mut large = dump(8);
	for number in 10..300 {
		let body = json!({"bodyId":number,"name":"dump","updateTime":DUMP});
		large["bodies"].as_array_mut().unwrap().push(body);
	}
	let mut small = dump(7);
	small["stations"] = json!([]);
	small["bodies"] = json!([]);
	ingest_spansh_chunk(&mut db, &[small, large], "dump").await?;
	for number in 200..400 {
		let scan = json!({"BodyID":number,"BodyName":"eddn"});
		ingest_eddn(&mut db, &journal("Scan", 8, NEW, &scan), "eddn").await?;
	}
	let backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut db)
		.await?;
	sqlx::query("SET log_statement='all'")
		.execute(&mut db)
		.await?;
	let log = pg.root().join("postgres.log");
	let mut counts = Vec::new();
	for address in [7, 8, 9] {
		let before = std::fs::read_to_string(&log)?.len();
		let system = read_system(&mut db, address).await?;
		let statements = std::fs::read_to_string(&log)?[before..]
			.lines()
			.filter(|line| line.contains(&format!("[{backend}]")))
			.filter(|line| line.contains("execute ") || line.contains("statement: "))
			.count();
		counts.push(statements);
		let listed = system.map(|system| system["bodies"].as_array().map_or(0, Vec::len));
		assert_eq!(listed, [Some(0), Some(392), None][counts.len() - 1]);
	}
	// Layout, BEGIN, record, system and bodies, stations, COMMIT.
	assert_eq!(counts, [6, 6, 6]);
	sqlx::query("RESET log_statement").execute(&mut db).await?;

	let mut tx = begin_system_read(&mut db).await?;
	let before = read_system(&mut tx, 8).await?;
	let mut newer = dump(8);
	newer["date"] = json!("2026-04-01T00:00:00Z");
	newer["bodies"][0]["updateTime"] = newer["date"].clone();
	ingest_spansh_chunk(&mut writer, &[newer], "newer dump").await?;
	let scan = json!({"BodyID":1,"BodyName":"concurrent"});
	let scan = journal("Scan", 8, "2026-05-01T00:00:00Z", &scan);
	ingest_eddn(&mut writer, &scan, "eddn").await?;
	assert_eq!(read_system(&mut tx, 8).await?, before);
	tx.commit().await?;
	let after = read_system(&mut db, 8).await?.context("system")?;
	assert_eq!(body(&after, 1)["name"], "concurrent");
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL index use proof"]
async fn lookups_use_the_key_and_position_indexes() -> Result<()> {
	fn conditions(plan: &Value, found: &mut Vec<(String, String)>) {
		if let (Some(index), Some(condition)) =
			(plan["Index Name"].as_str(), plan["Index Cond"].as_str())
		{
			found.push((index.into(), condition.into()));
		}
		assert_ne!(plan["Node Type"], "Seq Scan", "{plan}");
		for child in plan["Plans"].as_array().into_iter().flatten() {
			conditions(child, found);
		}
	}
	let mut pg = IsolatedPostgres::start().await?;
	let mut plain = pg.create_database().await?.connect().await?;
	migrate_online(&mut plain).await?;
	let mut linguistic = linguistic_database(&pg).await?;
	for db in [&mut plain, &mut linguistic] {
		for statement in [
			"INSERT INTO edda_galaxy.entity(world,kind,key,data)
			SELECT 'live','system',n::text,jsonb_build_object('name','System '||n) FROM generate_series(1,2000) n",
			"INSERT INTO edda_galaxy.entity(world,kind,key,data)
			SELECT 'live','body',n||':'||b,'{}' FROM generate_series(1,2000) n, generate_series(0,9) b",
			"INSERT INTO edda_galaxy.entity(world,kind,key,data)
			SELECT 'live','station',n::text,jsonb_build_object('position',
				jsonb_build_object('system','System '||n/2)
				|| CASE WHEN n%2=0 THEN jsonb_build_object('systemAddress',(n/2)::text) ELSE '{}' END)
			FROM generate_series(1,4000) n",
			"ANALYZE edda_galaxy.entity",
		] {
			sqlx::query(statement).execute(&mut *db).await?;
		}
		let mut found = Vec::new();
		// A cached statement can switch to a generic plan, so check both.
		for mode in ["force_custom_plan", "force_generic_plan"] {
			sqlx::query("SELECT set_config('plan_cache_mode',$1,false)")
				.bind(mode)
				.execute(&mut *db)
				.await?;
			let bodies: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
				"EXPLAIN (FORMAT JSON) {SYSTEM_AND_BODIES}"
			)))
			.bind("12")
			.bind("12:0")
			.bind(format!("12:{LAST_BODY}"))
			.fetch_one(&mut *db)
			.await?;
			conditions(&bodies[0]["Plan"], &mut found);
			let range = found.last().context("body range")?;
			assert_eq!(range.0, "entity_pkey");
			assert!(
				range.1.contains("key >=") && range.1.contains("key <="),
				"{}",
				range.1
			);
			let stations: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
				"EXPLAIN (FORMAT JSON) {STATIONS}"
			)))
			.bind(vec!["24".to_owned(), "77".into()])
			.bind("12")
			.bind("System 12")
			.fetch_one(&mut *db)
			.await?;
			conditions(&stations[0]["Plan"], &mut found);
			for index in [
				"entity_pkey",
				"galaxy_station_address",
				"galaxy_station_system",
			] {
				assert!(
					found.iter().any(|(name, _)| name == index),
					"{mode} {index}: {stations}"
				);
			}
			found.clear();
		}
	}
	pg.stop().await?;
	Ok(())
}

#[test]
fn unconvertible_observations_leave_the_record_alone() {
	let provenance = |fields: &[&str]| -> Value {
		let stamps = fields
			.iter()
			.map(|field| ((*field).to_owned(), json!([NEW_STAMP])));
		Value::Object(stamps.collect())
	};
	let observed = Observed {
		data: json!({
			"signals":[{"Type":BIOLOGY}],"rings":[{"Name":"A Ring"}],
			"atmosphereComposition":[{"Name":"Iron"}]
		})
		.as_object()
		.unwrap()
		.clone(),
		provenance: provenance(&["signals", "rings", "atmosphereComposition"]),
	};
	let stamps = Stamps::new();
	let clocks = Clocks {
		stamps: &stamps,
		prefix: String::new(),
	};
	let record = dump(1)["bodies"][0].as_object().unwrap().clone();
	let mut merged = record.clone();
	merge_body(&mut merged, &observed, &clocks);
	assert_eq!(merged, record);
	let observed = Observed {
		data: json!({
			"market":{"system":"System 1","commodities":null},
			"economies":[{"Name":"$economy_Extraction;"}]
		})
		.as_object()
		.unwrap()
		.clone(),
		provenance: provenance(&["market", "economies"]),
	};
	let record = dump(1)["stations"][0].as_object().unwrap().clone();
	let mut merged = record.clone();
	merge_station(&mut merged, &observed, &clocks);
	assert_eq!(merged, record);
}
