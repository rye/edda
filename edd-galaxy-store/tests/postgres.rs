#![cfg(unix)]
//! Merging reports into a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	eddn::{self, Message},
	names::{RegionId, address_of, generated_name, regions, sectors},
	report::SystemReport,
	spansh,
};
use edd_galaxy_store::{
	Disk, LoadOptions, Loaded, Outcome, Writer, Written, after_load, create_indexes, create_tables,
	description, fill_values, finish_load, install, is_ready, load, thin_history,
};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	io::{BufReader, Write},
	time::{Duration, Instant},
};

#[path = "postgres/contribution.rs"]
mod contribution;

const NAME: &str = "Col 359 Sector IL-V c3-9";
const ADDRESS: u64 = 2_557_351_138_058;
const POSITION: [f64; 3] = [-251.25, 130.75, 294.6875];

async fn store(pg: &IsolatedPostgres) -> Result<(IsolatedDatabase, PgConnection, Writer)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	let writer = Writer::new(database.connect().await?).await?;
	Ok((database, db, writer))
}

fn eddn(schema: &str, at: &str, fields: &Value) -> Message {
	eddn::read(envelope(schema, at, fields).as_bytes()).unwrap()
}

/// A message as it arrives, with what identifies its sender.
fn envelope(schema: &str, at: &str, fields: &Value) -> String {
	let mut message = json!({
		"timestamp": at, "StarSystem": NAME, "SystemAddress": ADDRESS, "StarPos": POSITION,
	});
	message
		.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	let envelope = json!({
		"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
		"header": {"gameversion": "4.5.0.0", "uploaderID": "example"}, "message": message,
	});
	envelope.to_string()
}

fn jump(at: &str, population: i64, influence: f64, factions: &[&str]) -> Message {
	let factions: Vec<_> = factions
		.iter()
		.map(|name| {
			json!({"Name": name, "Allegiance": "Independent", "Government": "Democracy",
				"Influence": influence, "FactionState": "Boom", "Happiness": "$Faction_HappinessBand2;",
				"ActiveStates": [{"State": "Boom"}]})
		})
		.collect();
	eddn(
		"journal/1",
		at,
		&json!({
			"event": "FSDJump", "Population": population, "SystemAllegiance": "Independent",
			"SystemGovernment": "$government_Democracy;", "SystemEconomy": "$economy_HighTech;",
			"SystemSecondEconomy": "$economy_Refinery;", "SystemSecurity": "$SYSTEM_SECURITY_medium;",
			"SystemFaction": {"Name": factions[0]["Name"]}, "Factions": factions,
			"Conflicts": [{"WarType": "war", "Status": "active",
				"Faction1": {"Name": "Red", "Stake": "Port", "WonDays": 1},
				"Faction2": {"Name": "Blue", "Stake": "", "WonDays": 0}}],
			"Powers": ["Aisling Duval", "Edmund Mahon"], "PowerplayState": "Unoccupied",
			"PowerplayConflictProgress": [{"Power": "Aisling Duval", "ConflictProgress": 0.25}],
		}),
	)
}

fn scan(at: &str, temperature: f64, footfall: Option<bool>) -> Message {
	eddn(
		"journal/1",
		at,
		&json!({
			"event": "Scan", "BodyID": 2, "BodyName": format!("{NAME} 1"), "Parents": [{"Null": 1}, {"Star": 0}],
			"PlanetClass": "Rocky body", "MassEM": 0.5, "SurfaceTemperature": temperature,
			"Materials": [{"Name": "iron", "Percent": 20.5}], "Landable": true,
			"Rings": [{"Name": format!("{NAME} 1 A Ring"), "RingClass": "eRingClass_Icy", "MassMT": 5.0,
				"InnerRad": 2000.0, "OuterRad": 3000.0}],
			"WasDiscovered": true, "WasMapped": false, "WasFootfalled": footfall,
		}),
	)
}

fn ring_signals(at: &str, minerals: &[(&str, i16)]) -> Message {
	let signals: Vec<_> = minerals
		.iter()
		.map(|(kind, count)| json!({"Type": kind, "Count": count}))
		.collect();
	eddn(
		"journal/1",
		at,
		&json!({"event": "SAASignalsFound", "BodyID": 3, "BodyName": format!("{NAME} 1 A Ring"), "Signals": signals}),
	)
}

fn docked(at: &str, services: &[&str]) -> Message {
	eddn(
		"journal/1",
		at,
		&json!({
			"event": "Docked", "MarketID": 128_000_000, "StationName": "Example Port", "StationType": "Coriolis",
			"StationFaction": {"Name": "Red"}, "StationGovernment": "$government_Democracy;",
			"StationEconomy": "$economy_HighTech;", "StationServices": services, "DistFromStarLS": 12.5,
			"StationEconomies": [{"Name": "$economy_HighTech;", "Proportion": 1.0}],
			"LandingPads": {"Small": 1, "Medium": 2, "Large": 3},
		}),
	)
}

fn market(at: &str, goods: &[(&str, i32, i32)]) -> Message {
	let goods: Vec<_> = goods
		.iter()
		.map(|(name, sell, demand)| {
			json!({"name": name, "buyPrice": 0, "sellPrice": sell, "stock": 0, "demand": demand})
		})
		.collect();
	eddn(
		"commodity/3",
		at,
		&json!({"systemName": NAME, "stationName": "Example Port", "marketId": 128_000_000, "commodities": goods}),
	)
}

fn record(at: &str, body: &Value) -> Message {
	let mut planet = json!({
		"id64": ADDRESS + (2_u64 << 55), "bodyId": 2, "name": format!("{NAME} 1"), "type": "Planet",
		"subType": "Rocky body", "parents": [{"Null": 1}, {"Star": 0}], "updateTime": at, "earthMasses": 0.5,
		"surfaceTemperature": 100.0, "materials": {"Iron": 20.5}, "isLandable": true, "orbitalPeriod": 3.0,
		"signals": {"signals": {"$SAA_SignalType_Biological;": 1}, "genuses": ["$Codex_Ent_Bacterial_Genus_Name;"], "updateTime": at},
	});
	planet
		.as_object_mut()
		.unwrap()
		.extend(body.as_object().unwrap().clone());
	let record = json!({
		"id64": ADDRESS, "name": NAME, "date": at, "bodyCount": 2,
		"coords": {"x": POSITION[0], "y": POSITION[1], "z": POSITION[2]},
		"population": 900, "government": "Democracy", "allegiance": "Independent",
		"primaryEconomy": "High Tech", "secondaryEconomy": "Refinery", "security": "Medium",
		"bodies": [planet],
	});
	let report = spansh::read(record.to_string().as_bytes()).unwrap();
	Message::Systems(vec![report])
}

/// What a carrier or other station sells and buys on foot, by name and quantity.
fn materials(
	at: &str,
	station: i64,
	sales: &[(&str, i32)],
	purchases: Option<&[(&str, i32)]>,
) -> Message {
	let sales: serde_json::Map<_, _> = sales
		.iter()
		.enumerate()
		.map(|(id, (name, stock))| {
			(
				id.to_string(),
				json!({"name": name, "price": 10, "stock": stock}),
			)
		})
		.collect();
	let purchases = purchases.map(|purchases| {
		let list = purchases.iter();
		list.map(|(name, left)| json!({"name": name, "price": 20, "outstanding": left}))
			.collect::<Vec<_>>()
	});
	let envelope = json!({
		"$schemaRef": "https://eddn.edcd.io/schemas/fcmaterials_capi/1",
		"header": {"gameversion": "CAPI-Live-market"},
		"message": {"event": "FCMaterials", "timestamp": at, "MarketID": station, "CarrierID": "A1B-C2D",
			"Items": {"sales": sales, "purchases": purchases}},
	});
	eddn::read(envelope.to_string().as_bytes()).unwrap()
}

/// Every row of the tables that hold the present, with names in place of IDs that
/// depend on the order of reports.
async fn contents(db: &mut PgConnection) -> Result<Vec<String>> {
	let mut rows = Vec::new();
	for (table, query) in [
		(
			"system",
			"SELECT s.*, (SELECT name FROM galaxy.faction WHERE id = controlling_faction) \
			AS owner FROM galaxy.system AS s",
		),
		(
			"system_faction",
			"SELECT f.name, s.* FROM galaxy.system_faction AS s \
			JOIN galaxy.faction AS f ON f.id = faction_id",
		),
		("system_conflict", "SELECT * FROM galaxy.system_conflict"),
		("system_power", "SELECT * FROM galaxy.system_power"),
		("body", "SELECT * FROM galaxy.body"),
		("ring", "SELECT * FROM galaxy.ring"),
		("body_signal", "SELECT * FROM galaxy.body_signal"),
		("body_claim", "SELECT * FROM galaxy.body_claim"),
		("body_value", "SELECT * FROM galaxy.body_value"),
		("station", "SELECT * FROM galaxy.station"),
		("market", "SELECT * FROM galaxy.market"),
		("carrier_material", "SELECT * FROM galaxy.carrier_material"),
		("body_organism", "SELECT * FROM galaxy.body_organism"),
		("codex_entry", "SELECT * FROM galaxy.codex_entry"),
		("codex_sighting", "SELECT * FROM galaxy.codex_sighting"),
	] {
		let json: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT (to_jsonb(t) - '{{controlling_faction,faction_id,first_faction,second_faction}}'::text[])
			FROM ({query}) AS t"
		)))
		.fetch_all(&mut *db)
		.await?;
		let mut lines: Vec<_> = json.iter().map(|row| format!("{table} {row}")).collect();
		lines.sort();
		rows.append(&mut lines);
	}
	Ok(rows)
}

/// The version of each row, which changes with every write.
async fn versions(db: &mut PgConnection) -> Result<Vec<String>> {
	let tables: Vec<String> = sqlx::query_scalar(
		"SELECT tablename::text FROM pg_tables WHERE schemaname = 'galaxy' ORDER BY 1",
	)
	.fetch_all(&mut *db)
	.await?;
	let mut versions = Vec::new();
	for table in tables {
		let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT '{table} ' || ctid || ' ' || xmin FROM galaxy.{table} ORDER BY ctid"
		)))
		.fetch_all(&mut *db)
		.await?;
		versions.extend(rows);
	}
	Ok(versions)
}

fn messages() -> Vec<Message> {
	let mut messages = vec![
		record("2026-01-01T00:00:00Z", &json!({})),
		scan("2026-01-02T00:00:00Z", 120.5, Some(false)),
		jump("2026-01-02T01:00:00Z", 1000, 0.5, &["Red", "Blue"]),
		docked("2026-01-02T02:00:00Z", &["Dock", "Refuel"]),
		jump("2026-01-03T00:00:00Z", 1100, 0.25, &["Blue", "Green"]),
		docked("2026-01-03T01:00:00Z", &["Dock", "Repair", "Contacts"]),
		scan("2026-01-04T00:00:00Z", 130.5, None),
	];
	// These say which system or ring they are about only by name, so they have to
	// come after something that says where that is.
	messages.push(ring_signals(
		"2026-01-04T01:00:00Z",
		&[("Alexandrite", 2), ("Monazite", 1)],
	));
	messages.push(ring_signals("2026-01-05T01:00:00Z", &[("Alexandrite", 3)]));
	messages.push(market(
		"2026-01-04T02:00:00Z",
		&[("gold", 10, 5), ("silver", 7, 5)],
	));
	messages.push(market(
		"2026-01-05T02:00:00Z",
		&[("gold", 12, 6), ("tritium", 9, 5)],
	));
	messages.push(materials(
		"2026-01-04T03:00:00Z",
		128_000_000,
		&[("aerogel", 2), ("graphene", 1)],
		Some(&[("weaponschematic", 4)]),
	));
	// Nothing is for sale anymore, and what it buys is unknown.
	messages.push(materials("2026-01-05T03:00:00Z", 128_000_000, &[], None));
	messages
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn only_the_writer_disables_jit_across_merges() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut other = database.connect().await?;
	install(&mut other).await?;
	let mut db = database.connect().await?;
	for connection in [&mut db, &mut other] {
		sqlx::query("SET jit = on").execute(connection).await?;
	}
	let mut writer = Writer::new(db).await?;
	writer.messages(messages()).await?;
	for (connection, expected) in [(writer.connection(), "off"), (&mut other, "on")] {
		let jit: String = sqlx::query_scalar("SHOW jit").fetch_one(connection).await?;
		assert_eq!(jit, expected);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn any_order_gives_the_same_rows() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_first, mut db, mut writer) = store(&pg).await?;
	let written = writer.messages(messages()).await?;
	assert_eq!(
		written,
		Written {
			reports: 13,
			unplaced: 0,
			..Written::default()
		}
	);
	let expected = contents(&mut db).await?;
	assert!(expected.len() > 15, "{expected:#?}");

	// The first seven place everything else.
	for turn in 1..14 {
		let (_other, mut db, mut writer) = store(&pg).await?;
		let mut first = messages();
		let mut rest = first.split_off(7);
		first.rotate_left(turn % 7);
		rest.rotate_left(turn % 6);
		if turn > 7 {
			first.reverse();
			rest.reverse();
		}
		for message in first.into_iter().chain(rest) {
			writer.messages(vec![message]).await?;
		}
		let found = contents(&mut db).await?;
		assert_eq!(found, expected, "turn {turn}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn repeated_reports_write_nothing() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	writer.messages(messages()).await?;
	let before = versions(&mut db).await?;
	for message in messages() {
		writer.messages(vec![message]).await?;
	}
	assert_eq!(versions(&mut db).await?, before);
	Ok(())
}

/// A scan of the body of [`record`] as a planet of some class.
fn planet(at: &str, class: &str, state: Option<&str>, mass: f64) -> Message {
	eddn(
		"journal/1",
		at,
		&json!({
			"event": "Scan", "BodyID": 2, "BodyName": format!("{NAME} 1"), "PlanetClass": class,
			"TerraformState": state, "MassEM": mass, "SurfaceTemperature": 300.0,
		}),
	)
}

/// Messages about one planet on its orbit, with or without its place.
fn on_orbit(at: &str, mass: Option<f64>, mean_anomaly: Option<f64>) -> Message {
	eddn(
		"journal/1",
		at,
		&json!({
			"event": "Scan", "BodyID": 2, "BodyName": format!("{NAME} 1"), "Parents": [{"Star": 0}],
			"PlanetClass": "Rocky body", "MassEM": mass, "OrbitalPeriod": 86_400.0,
			"SemiMajorAxis": 1.0e9, "MeanAnomaly": mean_anomaly,
		}),
	)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_mean_anomaly_keeps_the_time_of_its_scan() -> Result<()> {
	const EARLY: &str = "2026-01-01T00:00:00Z";
	const LATE: &str = "2026-01-02T00:00:00Z";
	let pg = IsolatedPostgres::start().await?;
	let place = |at, mean_anomaly| on_orbit(at, Some(0.5), mean_anomaly);
	let partial = |at, mean_anomaly| on_orbit(at, None, mean_anomaly);
	let dumped = |at, mean_anomaly: Option<f64>| {
		record(
			at,
			&json!({"parents": [{"Star": 0}], "orbitalPeriod": 1.0, "meanAnomaly": mean_anomaly}),
		)
	};
	for (reports, expected) in [
		(
			vec![place(EARLY, Some(10.0)), place(LATE, Some(20.0))],
			(Some(LATE), Some(20.0)),
		),
		// Nobody knows where it was at the later time, or at the earlier one.
		(
			vec![place(EARLY, Some(10.0)), place(LATE, None)],
			(Some(LATE), None),
		),
		(
			vec![place(LATE, Some(20.0)), partial(EARLY, Some(10.0))],
			(Some(LATE), Some(20.0)),
		),
		(
			vec![place(LATE, None), partial(EARLY, Some(10.0))],
			(Some(LATE), None),
		),
		// The same between a message and a dump, which wrote down its own time.
		(
			vec![place(EARLY, Some(10.0)), dumped(LATE, Some(20.0))],
			(Some(LATE), Some(20.0)),
		),
		(
			vec![dumped(EARLY, Some(10.0)), place(LATE, Some(20.0))],
			(Some(LATE), Some(20.0)),
		),
		(
			vec![dumped(EARLY, Some(10.0)), place(LATE, None)],
			(Some(LATE), None),
		),
		(
			vec![place(EARLY, Some(10.0)), dumped(LATE, None)],
			(Some(LATE), None),
		),
		// At the same time the message counts.
		(
			vec![dumped(LATE, Some(10.0)), place(LATE, Some(20.0))],
			(Some(LATE), Some(20.0)),
		),
		(
			vec![dumped(LATE, Some(10.0)), place(LATE, None)],
			(Some(LATE), None),
		),
		// A partial report has a place without a time.
		(
			vec![partial(EARLY, Some(10.0)), partial(LATE, None)],
			(None, Some(10.0)),
		),
	] {
		for reversed in [false, true] {
			let (_database, mut db, mut writer) = store(&pg).await?;
			let mut reports = reports.clone();
			if reversed {
				reports.reverse();
			}
			for report in reports {
				writer.messages(vec![report]).await?;
			}
			let (at, anomaly, period): (Option<String>, Option<f32>, Option<f32>) = sqlx::query_as(
				"SELECT to_char(scanned_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),
					mean_anomaly_deg, orbital_period_days FROM galaxy.body WHERE body_id = 2",
			)
			.fetch_one(&mut db)
			.await?;
			assert_eq!((at.as_deref(), anomaly), expected);
			assert_eq!(period, Some(1.0));
		}
	}
	Ok(())
}

async fn values(db: &mut PgConnection) -> Result<Vec<(i64, i16, i32, f32)>> {
	Ok(
		sqlx::query_as("SELECT system_address, body_id, value_cr, x FROM galaxy.body_value")
			.fetch_all(db)
			.await?,
	)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_merge_brings_the_value_of_a_body_up_to_date() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let address = i64::try_from(ADDRESS)?;
	let row = |value, x| vec![(address, 2, value, x)];
	let mut merge = async |message| writer.messages(vec![message]).await;

	let water = |day, state, mass| {
		planet(
			&format!("2026-01-{day:02}T00:00:00Z"),
			"Water world",
			state,
			mass,
		)
	};
	merge(water(2, Some("Terraformable"), 1.0)).await?;
	assert_eq!(values(&mut db).await?, row(1_229_057, -251.25));
	merge(water(1, Some(""), 5.0)).await?;
	let found = values(&mut db).await?;
	assert_eq!(found, row(1_229_057, -251.25), "an older report");
	merge(water(3, Some("Terraformable"), 2.0)).await?;
	let heavier = values(&mut db).await?;
	assert!(heavier[0].2 > 1_229_057, "{heavier:?}");

	// The system is all that this report is about.
	sqlx::raw_sql("UPDATE galaxy.body_value SET x = 0")
		.execute(&mut db)
		.await?;
	merge(jump("2026-01-04T00:00:00Z", 1_000, 0.5, &["Red"])).await?;
	assert_eq!(values(&mut db).await?, heavier);

	merge(planet("2026-01-05T00:00:00Z", "Icy body", Some(""), 1.0)).await?;
	assert_eq!(values(&mut db).await?, []);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn stored_bodies_get_their_values_in_steps() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, _writer) = store(&pg).await?;
	// Far apart, so that they need more than one step. Those with an even ID are
	// worth it.
	sqlx::raw_sql(
		"ALTER TABLE galaxy.body SET (fillfactor = 10);
		INSERT INTO galaxy.system (address, x, y, z)
		SELECT n, n, 0, 0 FROM generate_series(1, 60) AS n;
		INSERT INTO galaxy.body (system_address, body_id, class, mass_earths)
		SELECT n, id, CASE WHEN id % 2 = 0 THEN 108 ELSE 105 END, 1
		FROM generate_series(1, 60) AS n, generate_series(1, 1000) AS id",
	)
	.execute(&mut db)
	.await?;
	fill_values(&mut db).await?;
	let filled = values(&mut db).await?;
	assert_eq!(filled.len(), 30_000);
	assert!(
		filled
			.iter()
			.all(|row| row.1 % 2 == 0 && row.2 == filled[0].2)
	);
	let steps: Vec<i64> = sqlx::query_scalar(
		"SELECT step FROM galaxy.progress WHERE task LIKE 'values %' ORDER BY step",
	)
	.fetch_all(&mut db)
	.await?;
	assert!(steps.len() > 1, "{steps:?}");

	// After a stop it goes on with the first step that is not done, and doesn't
	// look again at what the steps before have stored.
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"TRUNCATE galaxy.body_value;
		DELETE FROM galaxy.progress WHERE task LIKE 'values %' AND step > {}",
		steps[0]
	)))
	.execute(&mut db)
	.await?;
	fill_values(&mut db).await?;
	let rest = values(&mut db).await?.len();
	assert!(0 < rest && rest < filled.len(), "{rest}");

	// With another formula it starts again and corrects what is stored.
	sqlx::raw_sql(
		"UPDATE galaxy.progress SET task = 'values 1' WHERE task LIKE 'values %';
		UPDATE galaxy.body_value SET value_cr = 1;
		INSERT INTO galaxy.body_value (system_address, x, y, z, value_cr, body_id)
		SELECT n, n, 0, 0, 1, 1 FROM generate_series(1, 60) AS n",
	)
	.execute(&mut db)
	.await?;
	fill_values(&mut db).await?;
	let mut again = values(&mut db).await?;
	again.sort_by_key(|row| (row.0, row.1));
	let mut filled = filled;
	filled.sort_by_key(|row| (row.0, row.1));
	assert_eq!(again, filled);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_footfall_is_never_taken_back() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let reports = [Some(false), Some(true), Some(false), None];
	for turn in 0..4 {
		let (_database, mut db, mut writer) = store(&pg).await?;
		for at in 0..4 {
			let day = (at + turn) % 4;
			let at = format!("2026-01-{:02}T00:00:00Z", day + 1);
			writer
				.messages(vec![scan(&at, 100.0, reports[day])])
				.await?;
		}
		let claim: (Option<bool>, String) = sqlx::query_as(
			"SELECT footfall, (observed_at AT TIME ZONE 'UTC')::date::text \
			FROM galaxy.body_claim",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(claim, (Some(true), "2026-01-04".into()), "turn {turn}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn only_changes_make_history() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	for (hour, population, influence, sell) in [
		(1, 1000, 0.5, 10),
		(2, 1000, 0.5, 10),
		(3, 1100, 0.5, 12),
		(4, 1100, 0.25, 12),
		(5, 1100, 0.25, 10),
	] {
		let at = format!("2026-01-01T0{hour}:00:00Z");
		writer
			.messages(vec![
				jump(&at, population, influence, &["Red"]),
				docked(&at, &["Dock"]),
				market(&at, &[("gold", sell, hour)]),
			])
			.await?;
	}
	// Late news does not change the past.
	writer
		.messages(vec![jump("2026-01-01T02:30:00Z", 5, 0.1, &["Red"])])
		.await?;
	let hours = |query: &'static str| sqlx::query_as::<_, (String, f64)>(query);
	assert_eq!(
		hours(
			"SELECT to_char(changed_at AT TIME ZONE 'UTC', 'HH24'), population::float8 \
			FROM galaxy.population_history ORDER BY 1"
		)
		.fetch_all(&mut db)
		.await?,
		[("02".into(), 1000.0), ("03".into(), 1100.0)]
	);
	assert_eq!(
		hours(
			"SELECT to_char(changed_at AT TIME ZONE 'UTC', 'HH24'), influence::float8 \
			FROM galaxy.influence_history ORDER BY 1"
		)
		.fetch_all(&mut db)
		.await?,
		[("03".into(), 0.5), ("04".into(), 0.25)]
	);
	assert_eq!(
		hours(
			"SELECT to_char(changed_at AT TIME ZONE 'UTC', 'HH24'), sell_price::float8 \
			FROM galaxy.price_history ORDER BY 1"
		)
		.fetch_all(&mut db)
		.await?,
		[
			("02".into(), 10.0),
			("03".into(), 12.0),
			("05".into(), 10.0)
		]
	);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn old_days_keep_their_last_value() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, _writer) = store(&pg).await?;
	// Four changes on each day, at 0, 6, 12 and 18 hours. The value is the hour
	// since the first one, and the last day is 29 days ago.
	sqlx::raw_sql(
		"INSERT INTO galaxy.price_history (station_id, changed_at, buy_price, sell_price, commodity_id)
			SELECT station, date_trunc('day', now(), 'UTC') + make_interval(days => -33, hours => hour),
				hour, hour, commodity
			FROM generate_series(0, 119, 6) AS hour, generate_series(1, 2) AS station,
				generate_series(1, 2) AS commodity;
		INSERT INTO galaxy.influence_history (system_address, changed_at, faction_id, influence)
			SELECT 1, changed_at, commodity_id, buy_price FROM galaxy.price_history WHERE station_id = 1",
	)
	.execute(&mut db)
	.await?;
	let left =
		"SELECT sell_price FROM galaxy.price_history WHERE station_id = 2 AND commodity_id = 1
		ORDER BY changed_at";
	// Days 33, 32 and 31 are over for more than 30 days.
	assert_eq!(thin_history(&mut db, 30).await?, 3 * 3 * (4 + 2));
	let prices: Vec<i32> = sqlx::query_scalar(left).fetch_all(&mut db).await?;
	assert_eq!(prices, [18, 42, 66, 72, 78, 84, 90, 96, 102, 108, 114]);
	let influences: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.influence_history")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(influences, 2 * 11);
	assert_eq!(thin_history(&mut db, 30).await?, 0);
	assert_eq!(thin_history(&mut db, 29).await?, 3 * (4 + 2));
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn unfamiliar_facts_are_kept_and_flagged() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (database, mut db, mut writer) = store(&pg).await?;
	let odd = || {
		record(
			"2026-01-01T00:00:00Z",
			&json!({"subType": "Chocolate world", "shininess": 3}),
		)
	};
	writer.messages(vec![odd()]).await?;
	let terms: Vec<(String, i16, String)> =
		sqlx::query_as("SELECT vocabulary, code, name FROM galaxy.term WHERE NOT known")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(
		terms,
		[("body_class".into(), 10_000, "Chocolate world".into())]
	);
	let class: i16 = sqlx::query_scalar("SELECT class FROM galaxy.body WHERE body_id = 2")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(class, 10_000);
	let facts: Vec<(String, String, String)> =
		sqlx::query_as("SELECT subject, path, value::text FROM galaxy.unmapped_fact")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(
		facts,
		[(
			format!("system {ADDRESS} body 2"),
			"shininess".into(),
			"3".into()
		)]
	);

	// Another writer uses the same code, and installing again changes nothing.
	install(&mut db).await?;
	let before = versions(&mut db).await?;
	let mut other = Writer::new(database.connect().await?).await?;
	other.messages(vec![odd()]).await?;
	install(&mut db).await?;
	assert_eq!(versions(&mut db).await?, before);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn hearsay_needs_a_known_system() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let signals = |at: &str, system: &str| {
		eddn(
			"fsssignaldiscovered/1",
			at,
			&json!({"StarSystem": system, "signals": [
				{"SignalName": "$MULTIPLAYER_SCENARIO79_TITLE;", "SignalType": "ResourceExtraction"},
				{"SignalName": "EXAMPLE SHIP A1B-C2D", "SignalType": "FleetCarrier", "IsStation": true},
			]}),
		)
	};
	let unknown = writer
		.messages(vec![signals("2026-01-01T00:00:00Z", NAME)])
		.await?;
	assert_eq!((unknown.reports, unknown.unplaced), (0, 1));
	writer.messages(messages()).await?;
	let elsewhere = writer
		.messages(vec![signals("2026-01-06T00:00:00Z", "Somewhere Else")])
		.await?;
	assert_eq!((elsewhere.reports, elsewhere.misplaced), (0, 1));

	// A carrier that was seen in the system moves there.
	let mut carrier = record("2026-01-01T00:00:00Z", &json!({}));
	let Message::Systems(reports) = &mut carrier else {
		unreachable!();
	};
	let home = address_of("Col 359 Sector IL-V c3-7").context("a name")?;
	let mut other = SystemReport::new(home, reports[0].source, reports[0].observed_at);
	other.name = Some((
		"Col 359 Sector IL-V c3-7".into(),
		edd_galaxy_model::names::naming(home, "Col 359 Sector IL-V c3-7"),
	));
	other.position = Some([-238.40625, 109.9375, 283.28125]);
	let mut station =
		edd_galaxy_model::report::StationReport::new(3_700_000_000, other.observed_at);
	station.name = Some("A1B-C2D".into());
	other.stations.push(station);
	writer.reports(vec![other]).await?;
	let seen = writer
		.messages(vec![signals("2026-01-06T00:00:00Z", NAME)])
		.await?;
	assert_eq!(seen.reports, 1);
	let carrier: (i64, String, f32) = sqlx::query_as(
		"SELECT system_address, given_name, x FROM galaxy.station WHERE id = 3700000000",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(
		carrier,
		(ADDRESS.cast_signed(), "EXAMPLE SHIP".into(), -251.25)
	);
	let kinds: Vec<String> = sqlx::query_scalar(
		"SELECT t.name FROM galaxy.system_signal JOIN galaxy.term AS t
		ON t.vocabulary = 'system_signal' AND t.code = kind",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(kinds, ["resource_site_hazardous"]);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_plotted_route_is_no_sighting() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let route = |at: &str, class: &str| {
		eddn(
			"navroute/1",
			at,
			&json!({"event": "NavRoute", "Route": [
				{"StarSystem": NAME, "SystemAddress": ADDRESS, "StarPos": POSITION, "StarClass": class},
			]}),
		)
	};
	let seen = "SELECT updated_at::text FROM galaxy.system WHERE x = -251.25";

	// It introduces a system, which nobody has seen yet.
	writer
		.messages(vec![route("2026-01-05T00:00:00Z", "K")])
		.await?;
	let at: Option<String> = sqlx::query_scalar(seen).fetch_one(&mut db).await?;
	assert_eq!(at, None);

	// A visit counts, even if the route was plotted later.
	writer
		.messages(vec![jump("2026-01-02T00:00:00Z", 1000, 0.5, &["Red"])])
		.await?;
	let visited = "SELECT updated_at = '2026-01-02T00:00:00Z' AND star_class IS NOT NULL
		FROM galaxy.system";
	let is_visited: bool = sqlx::query_scalar(visited).fetch_one(&mut db).await?;
	assert!(is_visited);

	// Later routes change nothing.
	let before = versions(&mut db).await?;
	writer
		.messages(vec![route("2026-01-06T00:00:00Z", "M")])
		.await?;
	assert_eq!(versions(&mut db).await?, before);

	// The other way around gives the same rows.
	let expected = contents(&mut db).await?;
	let (_other, mut db, mut writer) = store(&pg).await?;
	writer
		.messages(vec![
			jump("2026-01-02T00:00:00Z", 1000, 0.5, &["Red"]),
			route("2026-01-05T00:00:00Z", "K"),
		])
		.await?;
	assert_eq!(contents(&mut db).await?, expected);
	Ok(())
}

const PORT: i64 = 128_000_000;
const CARRIER: i64 = 3_700_000_000;

/// One message of each kind, the station that it is about, and whether somebody
/// was in the system to send it.
#[expect(clippy::too_many_lines, reason = "a list")]
fn each_kind() -> Vec<(&'static str, Value, Option<i64>, bool)> {
	let station = |id: i64, kind: &str| json!({"MarketID": id, "StationName": "Example", "StationType": kind});
	let event = |name: &str, fields: Value| {
		let mut event = json!({"event": name});
		let fields = fields.as_object().unwrap().clone();
		event.as_object_mut().unwrap().extend(fields);
		event
	};
	let trade = |goods: &str, id: i64| json!({"systemName": NAME, "stationName": "Example", "marketId": id, goods: []});
	let body = json!({"BodyID": 2, "BodyName": format!("{NAME} 1")});
	let materials = json!({"MarketID": CARRIER, "CarrierID": "A1B-C2D", "Items": []});
	vec![
		("journal/1", event("FSDJump", json!({})), None, true),
		("journal/1", event("Location", json!({})), None, true),
		(
			"journal/1",
			event("CarrierJump", station(CARRIER, "FleetCarrier")),
			Some(CARRIER),
			true,
		),
		(
			"journal/1",
			event("Docked", station(PORT, "Coriolis")),
			Some(PORT),
			true,
		),
		("journal/1", event("Scan", body.clone()), None, true),
		(
			"journal/1",
			event("SAASignalsFound", body.clone()),
			None,
			true,
		),
		("scanbarycentre/1", json!({"BodyID": 1}), None, true),
		("fssbodysignals/1", body, None, true),
		("fssdiscoveryscan/1", json!({"BodyCount": 2}), None, true),
		("fssallbodiesfound/1", json!({"Count": 2}), None, true),
		("navbeaconscan/1", json!({"NumBodies": 2}), None, true),
		(
			"approachsettlement/1",
			json!({"MarketID": PORT, "Name": "Example"}),
			Some(PORT),
			true,
		),
		(
			"scanorganic/1",
			json!({"BodyID": 2, "ScanType": "Log", "Species": "$Codex_Ent_Bacterial_01_Name;"}),
			None,
			true,
		),
		(
			"codexentry/1",
			json!({"System": NAME, "EntryID": 1_400_102, "BodyID": 2, "Name": "$Codex_Ent_Example_Name;",
				"Category": "$Codex_Category_Biology;", "Region": "$Codex_RegionName_18;"}),
			None,
			true,
		),
		("fsssignaldiscovered/1", json!({"signals": []}), None, true),
		("commodity/3", trade("commodities", PORT), Some(PORT), true),
		(
			"outfitting/2",
			trade("modules", CARRIER),
			Some(CARRIER),
			true,
		),
		("outfitting/3", trade("modules", PORT), Some(PORT), true),
		("shipyard/2", trade("ships", PORT), Some(PORT), true),
		// A port stays where it is, and a carrier may have left.
		(
			"dockinggranted/1",
			station(PORT, "Unknown"),
			Some(PORT),
			true,
		),
		(
			"dockingdenied/1",
			station(PORT, "Coriolis"),
			Some(PORT),
			true,
		),
		(
			"dockinggranted/1",
			station(CARRIER, "FleetCarrier"),
			Some(CARRIER),
			false,
		),
		(
			"dockingdenied/1",
			station(CARRIER, "Unknown"),
			Some(CARRIER),
			false,
		),
		(
			"fcmaterials_journal/1",
			materials.clone(),
			Some(CARRIER),
			false,
		),
		("fcmaterials_capi/1", materials, Some(CARRIER), false),
		// Nobody has to fly a plotted route.
		(
			"navroute/1",
			json!({"Route": [{"StarSystem": NAME, "SystemAddress": ADDRESS, "StarPos": POSITION}]}),
			None,
			false,
		),
	]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn one_rule_says_when_things_were_last_seen() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let dock = |id: i64, kind: &str| {
		let fields = json!({"event": "Docked", "MarketID": id, "StationName": "Example", "StationType": kind});
		eddn("journal/1", "2026-01-01T00:00:00Z", &fields)
	};
	writer
		.messages(vec![dock(PORT, "Coriolis"), dock(CARRIER, "FleetCarrier")])
		.await?;
	let mut expected = [
		"2026-01-01 00:00:00".to_owned(),
		"2026-01-01 00:00:00".into(),
		"2026-01-01 00:00:00".into(),
	];
	for (hour, (schema, fields, station, is_seen)) in (1..).zip(each_kind()) {
		let (day, hour) = (2 + hour / 24, hour % 24);
		let at = format!("2026-01-{day:02}T{hour:02}:00:00Z");
		let merged = writer.messages(vec![eddn(schema, &at, &fields)]).await?;
		assert_eq!(merged.reports, 1, "{schema} {fields}");
		let at = format!("2026-01-{day:02} {hour:02}:00:00");
		if is_seen {
			expected[0].clone_from(&at);
		}
		match station {
			Some(PORT) => expected[1] = at,
			Some(_) => expected[2] = at,
			None => {}
		}
		let found: Vec<String> = sqlx::query_scalar(
			"SELECT (at AT TIME ZONE 'UTC')::text FROM (
				SELECT 0, updated_at FROM galaxy.system UNION ALL
				SELECT id, updated_at FROM galaxy.station) AS t (id, at) ORDER BY id",
		)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(found, expected, "{schema} {fields}");
	}
	Ok(())
}

/// The game writes `SurfaceStation` for some stations in space too.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_station_in_space_never_lands() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let dock = |id: i64, day: u8, kind: &str| {
		let fields = json!({"event": "Docked", "MarketID": id, "StationName": "Example", "StationType": kind,
			"StationServices": ["dock"], "LandingPads": {"Small": 1, "Medium": 1, "Large": 1}});
		eddn("journal/1", &format!("2026-01-{day:02}T00:00:00Z"), &fields)
	};
	let approach =
		json!({"MarketID": 4, "Name": "Example", "BodyID": 2, "Latitude": 1.5, "Longitude": 2.5});
	for message in [
		// The other type is newer, or older and later here, or only at first.
		dock(1, 1, "Dodec"),
		dock(1, 2, "SurfaceStation"),
		dock(2, 2, "SurfaceStation"),
		dock(2, 1, "Dodec"),
		dock(3, 1, "SurfaceStation"),
		dock(3, 2, "Coriolis"),
		// Somebody saw where on the ground it is.
		dock(4, 1, "Outpost"),
		eddn("approachsettlement/1", "2026-01-02T00:00:00Z", &approach),
		dock(4, 3, "CraterOutpost"),
		// Any other type is replaced by a newer one.
		dock(5, 1, "SurfaceStation"),
		dock(5, 2, "CraterPort"),
		dock(6, 1, "Coriolis"),
		dock(6, 2, "Orbis"),
	] {
		writer.messages(vec![message]).await?;
	}
	let kinds: Vec<(i64, i16, String)> = sqlx::query_as(
		"SELECT id, kind, extract(day FROM docked_at AT TIME ZONE 'UTC')::text \
		FROM galaxy.station ORDER BY id",
	)
	.fetch_all(&mut db)
	.await?;
	let day = |day: &str| day.to_owned();
	// The rest of a report still counts, and with it when it was made.
	assert_eq!(
		kinds,
		[
			(1, 4, day("2")),
			(2, 4, day("2")),
			(3, 1, day("2")),
			(4, 11, day("3")),
			(5, 10, day("2")),
			(6, 2, day("2")),
		]
	);
	Ok(())
}

/// The rows about messages that wait for a place: the reason, and whether the next
/// merge takes it.
async fn held(db: &mut PgConnection) -> Result<Vec<(String, bool)>> {
	Ok(
		sqlx::query_as("SELECT reason, is_ready FROM galaxy.held_message ORDER BY 1, 2")
			.fetch_all(db)
			.await?,
	)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_kind_of_message_can_come_before_its_place() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let mut lines: Vec<_> = (1..)
		.zip(each_kind())
		// A route would place the system before the others.
		.filter(|(_, (schema, ..))| *schema != "navroute/1")
		.map(|(minute, (schema, fields, ..))| {
			envelope(schema, &format!("2026-01-02T00:{minute:02}:00Z"), &fields)
		})
		.collect();
	let (_database, mut db, mut writer) = store(&pg).await?;
	let written = writer.lines(&lines, eddn::read).await?;
	assert_eq!((written.held, written.unplaced), (0, 0));
	let expected = contents(&mut db).await?;
	assert!(
		expected.iter().any(|row| row.starts_with("codex_sighting")),
		"{expected:#?}"
	);

	lines.reverse();
	for page in [1, lines.len()] {
		let (_database, mut db, mut writer) = store(&pg).await?;
		let mut written = Written::default();
		for page in lines.chunks(page) {
			written += writer.lines(page, eddn::read).await?;
		}
		assert_eq!(contents(&mut db).await?, expected);
		assert_eq!(held(&mut db).await?, []);
		// One at a time, those that do not say where something is have to wait.
		assert_eq!(written.held, if page == 1 { 11 } else { 0 });
		assert_eq!((written.released, written.unplaced), (written.held, 0));
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_held_message_is_merged_when_its_place_is_stored() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (database, mut db, mut writer) = store(&pg).await?;
	let nothing: [String; 0] = [];
	let trade = |system: &str, id: i64| {
		let fields = json!({"systemName": system, "stationName": "Example", "marketId": id, "commodities": []});
		envelope("commodity/3", "2026-01-02T00:00:00Z", &fields)
	};
	let in_system = |number: u64, name: &str, fields: Value| {
		let place = address_of(NAME).unwrap().parts().0;
		let address = SystemAddress::from_parts(place, number).unwrap();
		let mut jump =
			json!({"event": "FSDJump", "SystemAddress": address.get(), "StarSystem": name});
		let fields = fields.as_object().unwrap().clone();
		jump.as_object_mut().unwrap().extend(fields);
		envelope("journal/1", "2026-01-01T00:00:00Z", &jump)
	};
	let stations = "SELECT count(*) FROM galaxy.station";

	// A dump brings the system, which marks the message in the same transaction.
	let market = [trade(NAME, 1)];
	for _ in 0..2 {
		let (written, outcomes) = writer.each(&market, eddn::read).await?;
		assert_eq!((written.held, &outcomes[..]), (1, &[Outcome::Held][..]));
	}
	assert_eq!(held(&mut db).await?, [("unknown system".into(), false)]);
	let sender: bool =
		sqlx::query_scalar("SELECT message LIKE '%uploader%' FROM galaxy.held_message")
			.fetch_one(&mut db)
			.await?;
	assert!(!sender);
	let Message::Systems(dump) = record("2026-01-01T00:00:00Z", &json!({})) else {
		unreachable!();
	};
	writer.reports(dump).await?;
	assert_eq!(held(&mut db).await?, [("unknown system".into(), true)]);
	// The program stops here, and another one goes on.
	let mut writer = Writer::new(database.connect().await?).await?;
	let written = writer.lines(&nothing, eddn::read).await?;
	assert_eq!((written.released, written.reports), (1, 1));
	assert_eq!(held(&mut db).await?, []);
	let count: i64 = sqlx::query_scalar(stations).fetch_one(&mut db).await?;
	assert_eq!(count, 1);

	// Two systems have this name, and the station is in one of them.
	let twins = [
		in_system(1, "Twin", json!({})),
		in_system(2, "Twin", json!({})),
	];
	let market = [trade("Twin", 2)];
	writer.lines(&twins[..1], eddn::read).await?;
	writer.lines(&twins[1..], eddn::read).await?;
	assert_eq!(writer.lines(&market, eddn::read).await?.held, 1);
	let elsewhere = [in_system(3, "Own name", json!({}))];
	assert_eq!(writer.lines(&elsewhere, eddn::read).await?.released, 0);
	// Another report of the name does not help, and the message goes on waiting.
	let again = [in_system(1, "Twin", json!({"Population": 5}))];
	assert_eq!(writer.lines(&again, eddn::read).await?.released, 0);
	assert_eq!(held(&mut db).await?.len(), 1);
	let dock = json!({"event": "Docked", "MarketID": 2, "StationName": "Example", "StationType": "Outpost"});
	let docked = [in_system(2, "Twin", dock)];
	assert_eq!(writer.lines(&docked, eddn::read).await?.released, 1);
	let traded: bool = sqlx::query_scalar(
		"SELECT market_at IS NOT NULL \
		AND market_system = system_address FROM galaxy.station \
		WHERE id = 2",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(traded);
	assert_eq!(held(&mut db).await?, []);
	Ok(())
}

/// A message about a market has only the name of its system.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_market_message_gives_a_station_no_wrong_place() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let cube = address_of(NAME).context("a name")?.parts().0;
	let address = |number| SystemAddress::from_parts(cube, number).unwrap();
	let at_system = |number: u64, name: &str, day: &str, fields: &Value| {
		let mut fields = fields.clone();
		fields["SystemAddress"] = json!(address(number).get());
		fields["StarSystem"] = json!(name);
		envelope("journal/1", &format!("2026-01-{day}T00:00:00Z"), &fields)
	};
	let trade = |system: &str, day: &str| {
		let fields = json!({"systemName": system, "stationName": "A1B-C2D", "marketId": CARRIER,
			"commodities": [{"name": "gold", "buyPrice": 10, "sellPrice": 0, "stock": 5, "demand": 0}]});
		envelope("commodity/3", &format!("2026-01-{day}T00:00:00Z"), &fields)
	};
	let docked = json!({"event": "Docked", "MarketID": CARRIER, "StationName": "A1B-C2D",
		"StationType": "FleetCarrier"});
	for (reported, place, market, waiting) in [
		("Home", 1, Some(1), 0),
		("Away", 2, Some(2), 0),
		// Two systems have this name, and the carrier was in neither of them. The
		// message waits, so the last place that is known keeps its own date.
		("Twin", 1, None, 1),
	] {
		let mut results = Vec::new();
		for backward in [false, true] {
			let (_database, mut db, mut writer) = store(&pg).await?;
			let systems: Vec<_> = [(1, "Home"), (2, "Away"), (3, "Twin"), (4, "Twin")]
				.map(|(number, name)| at_system(number, name, "01", &json!({"event": "FSDJump"})))
				.into();
			writer.lines(&systems, eddn::read).await?;
			let mut lines = [at_system(1, "Home", "02", &docked), trade(reported, "03")];
			if backward {
				lines.reverse();
			}
			for line in lines {
				writer.lines(&[line], eddn::read).await?;
			}
			let found: (i64, Option<i64>) =
				sqlx::query_as("SELECT system_address, market_system FROM galaxy.station")
					.fetch_one(&mut db)
					.await?;
			let expected = (
				address(place).to_i64(),
				market.map(|number| address(number).to_i64()),
			);
			assert_eq!(found, expected, "{reported} {backward}");
			assert_eq!(held(&mut db).await?.len(), waiting, "{reported} {backward}");
			let rows = contents(&mut db).await?;
			// A newer message from the same place replaces rows and adds none.
			if market.is_some() {
				writer.lines(&[trade(reported, "04")], eddn::read).await?;
				assert_eq!(contents(&mut db).await?.len(), rows.len());
			}
			results.push(rows);
		}
		assert_eq!(results[0], results[1], "{reported}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn held_messages_are_few_and_found_by_key() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (database, mut db, writer) = store(&pg).await?;
	drop(writer);
	// The first five are too old, and the next five are too many.
	for page in 0..20 {
		sqlx::query(
			"INSERT INTO galaxy.held_message
				(id, held_at, system_address, system_name, station_id, reason, message)
			SELECT md5(n::text)::uuid, now() - make_interval(days => CASE WHEN n < 5 THEN 8 ELSE 1 END)
				+ make_interval(secs => n), n, 'name ' || n, n, 'example', ''
			FROM generate_series($1 * 5001, $1 * 5001 + 5000) AS n WHERE n < 100010",
		)
		.bind(page)
		.execute(&mut db)
		.await?;
	}
	let looked_up =
		"SELECT sum(idx_tup_read)::bigint FROM pg_stat_user_indexes WHERE indexrelname IN
		('held_message_system', 'held_message_station', 'held_message_name', 'held_message_ready')";
	reads(&mut db).await?;
	let before: i64 = sqlx::query_scalar(looked_up).fetch_one(&mut db).await?;

	let mut writer = Writer::new(database.connect().await?).await?;
	let lines = [envelope(
		"journal/1",
		"2026-01-01T00:00:00Z",
		&json!({"event": "Docked", "MarketID": PORT}),
	)];
	let written = writer.lines(&lines, eddn::read).await?;
	assert_eq!(written.expired, 10);
	drop(writer);
	let left: (i64, i64) =
		sqlx::query_as("SELECT count(*), min(station_id) FROM galaxy.held_message")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(left, (100_000, 10));
	reads(&mut db).await?;
	let after: i64 = sqlx::query_scalar(looked_up).fetch_one(&mut db).await?;
	assert!(after - before < 10, "read {} entries", after - before);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_list_of_materials_does_not_place_the_carrier() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let place = address_of(NAME).context("a name")?.parts().0;
	// Docking at the carrier, in another system each time.
	let docked = |at: &str, number: u64| {
		let address = SystemAddress::from_parts(place, number).unwrap();
		eddn(
			"journal/1",
			at,
			&json!({"event": "Docked", "SystemAddress": address.get(), "StarSystem": format!("Own name {number}"),
				"MarketID": CARRIER, "StationName": "A1B-C2D", "StationType": "FleetCarrier",
				"StationServices": ["dock"], "LandingPads": {"Small": 4, "Medium": 4, "Large": 8}}),
		)
	};
	let messages = || {
		vec![
			docked("2026-01-01T00:00:00Z", 1),
			docked("2026-01-02T00:00:00Z", 2),
			materials("2026-01-03T00:00:00Z", CARRIER, &[("aerogel", 2)], None),
		]
	};
	let (_database, mut db, mut writer) = store(&pg).await?;
	// An unknown carrier is not stored.
	let unknown = writer.messages(vec![messages().remove(2)]).await?;
	assert_eq!((unknown.reports, unknown.unplaced), (0, 1));
	assert_eq!(contents(&mut db).await?, [] as [&str; 0]);

	for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0]] {
		let (_database, mut db, mut writer) = store(&pg).await?;
		for message in order {
			writer.messages(vec![messages().remove(message)]).await?;
		}
		let found: (i64, String, String) = sqlx::query_as(
			"SELECT s.system_address >> 38, to_char(updated_at AT TIME ZONE 'UTC', 'DD'),
				to_char(placed_at AT TIME ZONE 'UTC', 'DD') FROM galaxy.station AS s",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(found, (2, "03".into(), "02".into()), "{order:?}");
		// The carrier may have left both systems since somebody docked.
		let seen: Vec<String> = sqlx::query_scalar(
			"SELECT to_char(updated_at AT TIME ZONE 'UTC', 'DD') \
			FROM galaxy.system ORDER BY address",
		)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(seen, ["01", "02"], "{order:?}");
		let list: (bool, Vec<String>, Vec<i32>, Vec<i32>) = sqlx::query_as(
			"SELECT is_sale, (SELECT array_agg(symbol ORDER BY id) FROM galaxy.onfoot_material
				WHERE id = ANY(materials)), prices, quantities FROM galaxy.carrier_material",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(list, (true, vec!["aerogel".into()], vec![10], vec![2]));
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn sql_derives_the_same_names() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, _writer) = store(&pg).await?;
	let mut cases = Vec::new();
	for (place, (sector, _)) in sectors().enumerate().step_by(97) {
		for size in 0..8_u8 {
			let cubes = 1_u16 << (7 - size);
			let within = u16::try_from(place % 128)? % cubes;
			let position = sector.0.map(|at| u16::from(at) * cubes + within);
			let cube = Cube::new(size, position).context("a cube")?;
			let address =
				SystemAddress::from_parts(cube, place as u64 % 2000).context("a number")?;
			cases.push((address, None));
		}
	}
	for region in regions() {
		for size in region.size..8 {
			let position = region.corner.map(|at| (at >> (size - region.size)) + 1);
			let cube = Cube::new(size, position).context("a cube")?;
			cases.push((
				SystemAddress::from_parts(cube, 7).context("a number")?,
				Some(region.id),
			));
		}
	}
	let addresses: Vec<_> = cases.iter().map(|(address, _)| address.to_i64()).collect();
	let ids: Vec<_> = cases
		.iter()
		.map(|(_, id)| id.map(|RegionId(id)| id))
		.collect();
	let names: Vec<Option<String>> = sqlx::query_scalar(
		"SELECT galaxy.system_name(address, region, NULL)
		FROM unnest($1::bigint[], $2::smallint[]) WITH ORDINALITY AS t (address, region, place)
		ORDER BY place",
	)
	.bind(addresses)
	.bind(ids)
	.fetch_all(&mut db)
	.await?;
	assert!(names.len() > 1000);
	for ((address, region), name) in cases.into_iter().zip(names) {
		assert_eq!(name, generated_name(address, region), "{address}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn the_schema_comes_and_goes_alone() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	assert!(!is_ready(&mut db).await?);
	create_tables(&mut db).await?;
	assert!(!is_ready(&mut db).await?, "the indexes are missing");
	install(&mut db).await?;
	assert!(is_ready(&mut db).await?);
	sqlx::raw_sql("DROP SCHEMA galaxy CASCADE")
		.execute(&mut db)
		.await?;
	let left: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM pg_class JOIN pg_namespace AS n ON n.oid = relnamespace
		WHERE nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(left, 0);
	Ok(())
}

/// Records of a dump: systems with a star each.
fn stars(count: u64) -> Result<Vec<String>> {
	let (cube, _) = address_of(NAME).context("a name")?.parts();
	Ok((0..count)
		.map(|number| {
			let address = SystemAddress::from_parts(cube, number).unwrap();
			json!({
				"id64": address.get(), "name": generated_name(address, Some(RegionId(41))), "date": "2026-01-01T00:00:00Z",
				"coords": {"x": POSITION[0], "y": POSITION[1], "z": POSITION[2]},
				"bodies": [{"id64": address.get(), "bodyId": 0, "type": "Star", "subType": "K (Yellow-Orange) Star",
					"solarMasses": 0.5, "updateTime": "2026-01-01T00:00:00Z", "mainStar": true}],
			})
			.to_string()
		})
		.collect())
}

fn dump(lines: &[String]) -> Vec<u8> {
	format!("[\n{}\n]\n", lines.join(",\n")).into_bytes()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_load_goes_on_where_it_stopped() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let lines = stars(12_000)?;
	create_tables(&mut db).await?;
	// Nothing is stored when the disk is too full, and the load ends.
	let full = Disk::find(&mut db, u64::MAX).await?;
	assert!(full.is_some());
	let refused = load(
		&database.options(),
		&dump(&lines)[..],
		LoadOptions {
			disk: full.as_ref(),
			..LoadOptions::default()
		},
	)
	.await;
	refused.unwrap_err();
	// The first run ends early, after two whole batches.
	let first = load(
		&database.options(),
		&dump(&lines)[..],
		LoadOptions {
			workers: 2,
			..LoadOptions::default()
		},
	)
	.await;
	assert_eq!(first?.systems, 12_000);
	sqlx::raw_sql(
		"DELETE FROM galaxy.progress WHERE task = 'load' AND step = 2;
		DELETE FROM galaxy.system WHERE address >> 38 >= 9999;
		DELETE FROM galaxy.body WHERE system_address >> 38 >= 9999;",
	)
	.execute(&mut db)
	.await?;
	let second = load(
		&database.options(),
		&dump(&lines)[..],
		LoadOptions {
			workers: 3,
			..LoadOptions::default()
		},
	)
	.await?;
	assert_eq!(
		second,
		Loaded {
			skipped: 2,
			batches: 1,
			systems: 2_001,
			rejected: 0
		}
	);
	create_indexes(&mut db).await?;
	let waits = "SELECT reloptions::text LIKE '%analyze_threshold%' FROM pg_class
		WHERE oid = 'galaxy.body'::regclass";
	assert!(
		sqlx::query_scalar::<_, bool>(waits)
			.fetch_one(&mut db)
			.await?
	);
	after_load(&mut db).await?;
	assert!(
		!sqlx::query_scalar::<_, bool>(waits)
			.fetch_one(&mut db)
			.await?
	);
	assert!(is_ready(&mut db).await?);
	let counts: (i64, i64) = sqlx::query_as(
		"SELECT (SELECT count(*) FROM galaxy.system), (SELECT count(*) FROM galaxy.body)",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(counts, (12_000, 12_000));
	load(&database.options(), &b""[..], LoadOptions::default())
		.await
		.unwrap_err();

	// What was loaded is what merging gives.
	let (_other, mut merged, mut writer) = store(&pg).await?;
	let reports = lines[..500]
		.iter()
		.map(|line| spansh::read(line.as_bytes()))
		.collect::<Result<_>>()?;
	writer.reports(reports).await?;
	sqlx::raw_sql(
		"DELETE FROM galaxy.system WHERE address >> 38 >= 500;
		DELETE FROM galaxy.body WHERE system_address >> 38 >= 500;",
	)
	.execute(&mut db)
	.await?;
	assert_eq!(contents(&mut db).await?, contents(&mut merged).await?);
	Ok(())
}

/// Fails to finish, and returns why.
async fn refusal(db: &mut PgConnection, batches: i64, disk: Option<&Disk>) -> String {
	let error = finish_load(db, batches, disk).await.unwrap_err();
	format!("{error:#}")
}

async fn has_keys(db: &mut PgConnection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT to_regclass('galaxy.system_pkey') IS NOT NULL")
			.fetch_one(db)
			.await?,
	)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn only_a_complete_load_is_finished() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let dump = dump(&stars(12_000)?);
	assert!(refusal(&mut db, 3, None).await.contains("no galaxy store"));
	create_tables(&mut db).await?;
	assert!(refusal(&mut db, 3, None).await.contains("no batch"));
	assert!(refusal(&mut db, 0, None).await.contains("at least 1"));

	// The end of a dump that was cut off is not stored, so another run can add it.
	let cut = &dump[..dump.len() / 20];
	let cut = load(&database.options(), cut, LoadOptions::default()).await;
	assert!(cut.unwrap_err().to_string().contains("cut off"));
	assert!(refusal(&mut db, 1, None).await.contains("no batch"));

	// A sample has the first and the third batch.
	let sample = load(
		&database.options(),
		&dump[..],
		LoadOptions {
			workers: 2,
			every: 2,
			..LoadOptions::default()
		},
	)
	.await?;
	assert_eq!(sample.batches, 2);
	assert!(refusal(&mut db, 2, None).await.contains("some are missing"));
	let rest = load(
		&database.options(),
		&dump[..],
		LoadOptions {
			workers: 2,
			..LoadOptions::default()
		},
	)
	.await?;
	assert_eq!((rest.skipped, rest.batches, rest.rejected), (2, 1, 0));
	assert!(refusal(&mut db, 2, None).await.contains("and not 2"));
	assert!(refusal(&mut db, 4, None).await.contains("only 3 of 4"));
	let full = Disk::new(std::env::temp_dir(), u64::MAX);
	let refused = refusal(&mut db, 3, Some(&full)).await;
	assert!(refused.contains("have to stay free"), "{refused}");
	assert!(!has_keys(&mut db).await?, "nothing was built");

	// An older program would have loaded tables without the last change.
	sqlx::raw_sql("DELETE FROM galaxy.migration WHERE version = 78")
		.execute(&mut db)
		.await?;
	assert!(refusal(&mut db, 3, None).await.contains("[78]"));
	sqlx::raw_sql("INSERT INTO galaxy.migration (version) VALUES (78)")
		.execute(&mut db)
		.await?;
	assert!(!has_keys(&mut db).await?, "nothing was built");

	// A step fails, and the next time goes on with it.
	sqlx::raw_sql("CREATE TABLE galaxy.system_cell ()")
		.execute(&mut db)
		.await?;
	assert!(refusal(&mut db, 3, None).await.contains("system_cell"));
	assert!(has_keys(&mut db).await?);
	assert!(!is_ready(&mut db).await?);
	sqlx::raw_sql("DROP TABLE galaxy.system_cell")
		.execute(&mut db)
		.await?;
	let room = Disk::new(std::env::temp_dir(), 0);
	finish_load(&mut db, 3, Some(&room)).await?;
	assert!(is_ready(&mut db).await?);
	// Again, because the end of the first time may not have been seen.
	finish_load(&mut db, 3, None).await?;

	let (memory, locks, everyday): (String, i64, bool) = sqlx::query_as(
		"SELECT current_setting('maintenance_work_mem'),
			(SELECT count(*) FROM pg_locks WHERE locktype = 'advisory'),
			(SELECT reloptions::text NOT LIKE '%analyze_threshold%' FROM pg_class
				WHERE oid = 'galaxy.body'::regclass)",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!((memory.as_str(), locks, everyday), ("4MB", 0, true));

	// A loader that did not know of the lock could still add a batch.
	sqlx::raw_sql("INSERT INTO galaxy.progress (task, step) VALUES ('load', 3)")
		.execute(&mut db)
		.await?;
	assert!(refusal(&mut db, 3, None).await.contains("and not 3"));
	sqlx::raw_sql("DELETE FROM galaxy.progress WHERE task = 'load' AND step = 3")
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(
		"UPDATE pg_index SET indisvalid = false \
		WHERE indexrelid = 'galaxy.system_name'::regclass",
	)
	.execute(&mut db)
	.await?;
	let refused = refusal(&mut db, 3, None).await;
	assert!(refused.contains("invalid: system_name"), "{refused}");
	Ok(())
}

/// The key that a load shares and that finishing takes alone.
const LOAD_LOCK: i64 = 0x6761_6c61_787b;

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_load_and_its_finish_keep_each_other_out() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	create_tables(&mut db).await?;
	let (input, mut output) = std::io::pipe()?;
	let options = database.options();
	let loading = std::thread::spawn(move || {
		tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()?
			.block_on(load(
				&options,
				BufReader::new(input),
				LoadOptions::default(),
			))
	});
	// The first batch is stored, and the load waits for more.
	let dump = dump(&stars(5_100)?);
	let writing = std::thread::spawn(move || output.write_all(&dump).map(|()| output));
	let output = writing.join().unwrap()?;
	let stored = "SELECT count(*) FROM galaxy.progress WHERE task = 'load'";
	let deadline = Instant::now() + Duration::from_secs(30);
	while sqlx::query_scalar::<_, i64>(stored)
		.fetch_one(&mut db)
		.await?
		== 0
	{
		assert!(Instant::now() < deadline && !loading.is_finished());
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	assert!(
		refusal(&mut db, 1, None)
			.await
			.contains("a load, an install")
	);
	for refused in [install(&mut db).await, create_indexes(&mut db).await] {
		let refused = refused.unwrap_err().to_string();
		assert!(refused.contains("a load, an install"), "{refused}");
	}
	assert!(!has_keys(&mut db).await?);
	drop(output);
	let loaded = loading.join().unwrap()?;
	assert_eq!((loaded.batches, loaded.systems), (2, 5_100));

	// Loaders from before the lock are known by their name or by what they write.
	for name in ["edd-galaxy-store", "edda-galaxy-store"] {
		let older = database.options().application_name(name);
		let older = PgConnection::connect_with(&older).await?;
		let refused = refusal(&mut db, 2, None).await;
		assert!(refused.contains("another program"), "{name}: {refused}");
		older.close().await?;
	}
	let mut other = database.connect().await?;
	let mut tx = other.begin().await?;
	sqlx::raw_sql("INSERT INTO galaxy.progress (task, step) VALUES ('load', 2)")
		.execute(&mut *tx)
		.await?;
	assert!(refusal(&mut db, 2, None).await.contains("another program"));
	tx.rollback().await?;

	// The other way around.
	sqlx::query("SELECT pg_advisory_lock($1)")
		.bind(LOAD_LOCK)
		.execute(&mut other)
		.await?;
	let refused = load(&database.options(), &b""[..], LoadOptions::default()).await;
	assert!(refused.unwrap_err().to_string().contains("being finished"));
	other.close().await?;
	finish_load(&mut db, 2, None).await?;
	assert!(is_ready(&mut db).await?);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_plain_owner_can_finish_a_load() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"CREATE ROLE plain LOGIN; ALTER DATABASE {} OWNER TO plain",
		database.name()
	)))
	.execute(&mut database.connect().await?)
	.await?;
	let options = database.options().username("plain");
	let mut db = PgConnection::connect_with(&options).await?;
	create_tables(&mut db).await?;
	let loaded = load(
		&options,
		&dump(&stars(100)?)[..],
		LoadOptions {
			workers: 2,
			..LoadOptions::default()
		},
	)
	.await?;
	assert_eq!((loaded.batches, loaded.rejected), (1, 0));
	// It may not know where the server has its data.
	Disk::find(&mut db, 0).await.unwrap_err();
	let volume = Disk::new(pg.data_dir(), 0);
	finish_load(&mut db, 1, Some(&volume)).await?;
	assert!(is_ready(&mut db).await?);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn one_bad_record_does_not_stop_the_others() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, mut writer) = store(&pg).await?;
	let place = address_of(NAME).context("a name")?;
	let record = |number: u64| {
		let address = SystemAddress::from_parts(place.parts().0, number).unwrap();
		// The station in number 5 has a name that does not fit into an index.
		let name = if number == 5 {
			(0..20_000_u64)
				.map(|i| (i.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40).to_string())
				.collect()
		} else {
			"A\u{0} Port".to_owned()
		};
		let station = json!({"id": number, "name": name, "updateTime": "2026-01-01T00:00:00Z"});
		json!({"id64": address.get(), "name": format!("Own name {number}"), "date": "2026-01-01T00:00:00Z",
			"coords": {"x": POSITION[0], "y": POSITION[1], "z": POSITION[2]}, "stations": [station]})
		.to_string()
	};
	let lines: Vec<_> = ["{".into()]
		.into_iter()
		.chain((0..20).map(record))
		.collect();
	let (written, outcomes) = writer
		.each(&lines, |line| {
			Ok(Message::Systems(vec![spansh::read(line)?]))
		})
		.await?;
	assert!(matches!(outcomes[0], Outcome::Unreadable(_)));
	assert!(matches!(&outcomes[6], Outcome::Refused { sqlstate, .. } if sqlstate == "54000"));
	let merged = outcomes.iter().filter(|one| **one == Outcome::Merged);
	assert_eq!((outcomes.len(), merged.count()), (21, 19));
	let systems: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
		.fetch_one(&mut db)
		.await?;
	assert_eq!((written.rejected, systems), (2, 19));
	writer.set_position("eddn", 7).await?;
	assert_eq!(writer.position("eddn").await?, Some(7));
	assert_eq!(writer.position("other").await?, None);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn each_message_has_its_outcome() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, _db, mut writer) = store(&pg).await?;
	let at = "2026-01-02T00:00:00Z";
	let signals = |system: &str| {
		eddn(
			"fsssignaldiscovered/1",
			at,
			&json!({"StarSystem": system, "signals": []}),
		)
	};
	let messages = [
		Message::Nothing("a test message"),
		market(at, &[("gold", 10, 5)]),
		signals(NAME),
		signals("Somewhere Else"),
		jump(at, 1_000, 0.5, &["Red"]),
	];
	// One message per line, named by its number.
	let lines: Vec<_> = (0..messages.len()).map(|n| n.to_string()).collect();
	let read = |line: &[u8]| Ok(messages[std::str::from_utf8(line)?.parse::<usize>()?].clone());
	let nothing = Outcome::Nothing("a test message");
	// A market and a list of signals find a system that comes with another message.
	let (_, first) = writer.each(&lines, read).await?;
	let expected = [
		nothing.clone(),
		Outcome::Merged,
		Outcome::Merged,
		Outcome::Misplaced,
		Outcome::Merged,
	];
	assert_eq!(first, expected);
	let (_, second) = writer.each(&lines, read).await?;
	let expected = [
		nothing,
		Outcome::Merged,
		Outcome::Merged,
		Outcome::Misplaced,
		Outcome::Merged,
	];
	assert_eq!(second, expected);
	Ok(())
}

/// How often the tables were read whole and by key. A session reports this when
/// it ends, so this waits until no other is left. Its own session reports too, but
/// not more than once a second unless it is told to.
async fn reads(db: &mut PgConnection) -> Result<(i64, i64)> {
	sqlx::raw_sql("SELECT pg_stat_force_next_flush()")
		.execute(&mut *db)
		.await?;
	while sqlx::query_scalar(
		"SELECT EXISTS (SELECT FROM pg_stat_activity
			WHERE datname = current_database() AND pid <> pg_backend_pid())",
	)
	.fetch_one(&mut *db)
	.await?
	{
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	Ok(sqlx::query_as(
		"SELECT sum(seq_scan)::bigint, sum(idx_scan)::bigint FROM pg_stat_user_tables
		WHERE schemaname = 'galaxy' AND relname IN ('system', 'body', 'ring', 'body_signal',
			'station', 'market', 'system_faction', 'system_conflict', 'system_power',
			'codex_entry', 'codex_sighting', 'held_message', 'body_value')",
	)
	.fetch_one(db)
	.await?)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_merge_finds_rows_by_key() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (database, mut db, writer) = store(&pg).await?;
	drop(writer);
	let before = reads(&mut db).await?;
	let mut writer = Writer::new(database.connect().await?).await?;
	for day in 1..5 {
		let at = format!("2026-01-{day:02}T00:00:00Z");
		writer
			.messages(vec![
				jump(&at, 1_000, 0.5, &["Red", "Blue"]),
				scan(&at, 100.0, Some(false)),
				ring_signals(&at, &[("Platinum", 2)]),
				docked(&at, &["dock"]),
				market(&at, &[("gold", 5, 10), ("silver", 6, 10)]),
				record(&at, &json!({})),
			])
			.await?;
	}
	drop(writer);
	let after = reads(&mut db).await?;
	assert_eq!(after.0, before.0);
	assert!(after.1 > before.1);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_table_and_index_is_described_once() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (_database, mut db, _writer) = store(&pg).await?;
	let relations: Vec<(String, bool)> = sqlx::query_as(
		"SELECT relname::text, obj_description(oid, 'pg_class') IS NOT NULL FROM pg_class
		WHERE relnamespace = 'galaxy'::regnamespace AND relkind IN ('r', 'i')",
	)
	.fetch_all(&mut db)
	.await?;
	for (name, has_comment) in relations {
		assert_ne!(
			description(&name).is_some(),
			has_comment,
			"{name} needs a comment in the schema or a line in descriptions.json, and not both"
		);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn an_interrupted_index_is_built_again() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let (database, mut db, mut writer) = store(&pg).await?;
	let usable = "SELECT indisvalid FROM pg_index
		WHERE indexrelid = to_regclass('galaxy.system_region')";
	let is_usable: bool = sqlx::query_scalar(usable).fetch_one(&mut db).await?;
	assert!(is_usable);

	sqlx::query("DELETE FROM galaxy.migration WHERE version = 77")
		.execute(&mut db)
		.await?;
	sqlx::query(
		"UPDATE pg_index SET indisvalid = false
		WHERE indexrelid = to_regclass('galaxy.system_region')",
	)
	.execute(&mut db)
	.await?;
	// Writers need not wait for it, and it does not matter how many build it.
	assert!(is_ready(&mut db).await?);
	writer.messages(messages()).await?;
	let mut other = database.connect().await?;
	let (one, two) = tokio::join!(install(&mut db), install(&mut other));
	one?;
	two?;
	let is_usable: bool = sqlx::query_scalar(usable).fetch_one(&mut db).await?;
	assert!(is_usable);
	let times: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.migration WHERE version = 77")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(times, 1);
	Ok(())
}
