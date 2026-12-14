use anyhow::Result;
use edda_galaxy::*;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Connection;
fn record() -> Value {
	json!({"id64":18_446_744_073_709_551_615_u64,"name":"Sol","coords":{"x":0,"y":0,"z":0},"date":"2026-01-01T00:00:00Z","bodies":[{"bodyId":1,"name":"Earth","isLandable":false,"materials":{"iron":10},"updateTime":"2026-01-01T00:00:00Z"}],"stations":[{"id":42,"name":"Port","type":"Coriolis Starport","updateTime":"2026-01-01T00:00:00Z","market":{"updateTime":"2026-01-02T00:00:00Z","commodities":[{"name":"Gold","symbol":"gold","supply":100,"buyPrice":5,"sellPrice":4}],"prohibitedCommodities":[]}}]})
}
fn commodity(time: &str, system: &str, list: Option<Value>) -> Value {
	let mut m = json!({"systemName":system,"stationName":"Port","marketId":42,"timestamp":time});
	if let Some(v) = list {
		m["commodities"] = v;
	}
	json!({"$schemaRef":"https://eddn.edcd.io/schemas/commodity/3","header":{"gameversion":"CAPI-Live-market","uploaderID":"private"},"message":m})
}
fn query() -> CommodityQuery {
	CommodityQuery {
		commodity: "gold".into(),
		center_ly: [0., 0., 0.],
		radius_ly: 20.,
		limit: 10,
		min_stock: 1,
		side: edda_domain::query::CommoditySide::Buy,
		min_demand: 1,
		quantity: None,
		max_age_seconds: None,
		include_carriers: true,
		min_pad: None,
		allow_inferred_pads: false,
		max_arrival_ls: None,
	}
}
async fn data(db: &mut sqlx::PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar("SELECT jsonb_agg(jsonb_build_array(world,kind,key,data) ORDER BY world,kind,key) FROM edda_galaxy.entity").fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL contract proof"]
async fn dedicated_eddn_schema_contracts() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	// Required field shapes follow EDCD's dedicated v1 schemas. In particular,
	// discovery events contain SystemName and have no StarSystem alias.
	let cases = [
		(
			"fssallbodiesfound",
			"FSSAllBodiesFound",
			"SystemName",
			json!({"Count":12}),
		),
		(
			"fssdiscoveryscan",
			"FSSDiscoveryScan",
			"SystemName",
			json!({"BodyCount":15,"NonBodyCount":2}),
		),
		(
			"fssbodysignals",
			"FSSBodySignals",
			"StarSystem",
			json!({"BodyID":1,"Signals":[{"Type":"Biological","Count":2}]}),
		),
		(
			"fsssignaldiscovered",
			"FSSSignalDiscovered",
			"StarSystem",
			json!({"signals":[{"timestamp":"2026-10-31T00:00:00Z","SignalName":"Beacon"}]}),
		),
		(
			"scanbarycentre",
			"ScanBaryCentre",
			"StarSystem",
			json!({"BodyID":1,"SemiMajorAxis":1234.0}),
		),
		("codexentry", "CodexEntry", "System", json!({"EntryID":42})),
		(
			"approachsettlement",
			"ApproachSettlement",
			"StarSystem",
			json!({"Name":"Test Settlement","BodyID":1,"BodyName":"Test Body","Latitude":1.0,"Longitude":2.0,"MarketID":99}),
		),
		(
			"navbeaconscan",
			"NavBeaconScan",
			"StarSystem",
			json!({"NumBodies":17}),
		),
	];
	for (i, (schema, event, name_field, extra)) in cases.into_iter().enumerate() {
		let mut message = json!({"event":event,"timestamp":format!("2026-10-31T00:00:{i:02}Z"),"SystemAddress":u64::MAX,"StarPos":[0,0,0]});
		message[name_field] = json!("Contract System");
		message
			.as_object_mut()
			.unwrap()
			.extend(extra.as_object().unwrap().clone());
		let envelope = json!({"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}/1"),"header":{"gameversion":"4.0","uploaderID":"fixture","softwareName":"fixture","softwareVersion":"1"},"message":message});
		ingest_eddn(&mut db, &envelope, "dedicated-contract").await?;
		assert!(ingest_eddn(&mut db, &envelope, "replay").await?.duplicate);
		let system = read_system(&mut db, u64::MAX).await?.unwrap();
		assert_eq!(system["name"], "Contract System");
		match schema {
			"fssallbodiesfound" => assert_eq!(system["bodyCount"], 12),
			"fssdiscoveryscan" => {
				assert_eq!(system["bodyCount"], 15);
				assert_eq!(system["nonBodyCount"], 2);
				assert!(system.get("discoveryProgress").is_none());
			}
			"fssbodysignals" => assert_eq!(
				read_body(&mut db, u64::MAX, 1).await?.unwrap()["signals"]["signals"]["Biological"],
				2
			),
			"fsssignaldiscovered" => assert_eq!(system["signals"][0]["SignalName"], "Beacon"),
			"navbeaconscan" => assert_eq!(system["navBeaconBodyCount"], 17),
			_ => {}
		}
	}
	// Even a noncompliant sender's disallowed personal Progress field must not
	// become shared galaxy state; the public body counts remain usable.
	let extra_personal = json!({"$schemaRef":"https://eddn.edcd.io/schemas/fssdiscoveryscan/1","header":{"gameversion":"4.0"},"message":{"event":"FSSDiscoveryScan","timestamp":"2026-10-31T01:00:00Z","SystemName":"Contract System","SystemAddress":u64::MAX,"StarPos":[0,0,0],"BodyCount":18,"NonBodyCount":3,"Progress":0.75}});
	ingest_eddn(&mut db, &extra_personal, "noncompliant-sender").await?;
	let system = read_system(&mut db, u64::MAX).await?.unwrap();
	assert_eq!(system["bodyCount"], 18);
	assert!(system.get("discoveryProgress").is_none());
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lifecycle proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn retained_pipeline_postgres() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let a = pg.create_database().await?;
	let b = pg.create_database().await?;
	let mut db = a.connect().await?;
	let mut other = b.connect().await?;
	migrate(&mut db).await?;
	migrate(&mut db).await?;
	migrate(&mut other).await?;
	let base = record();
	let newer = commodity(
		"2026-02-01T00:00:00Z",
		"Sol",
		Some(json!([{"name":"gold","stock":55,"buyPrice":10}])),
	);
	ingest_spansh_system(&mut db, &base, "artifact-a").await?;
	ingest_eddn(&mut db, &newer, "live").await?;
	ingest_eddn(&mut other, &newer, "archive").await?;
	ingest_spansh_system(&mut other, &base, "artifact-a").await?;
	assert_eq!(data(&mut db).await?, data(&mut other).await?);
	// The checked-in provider contract fixture includes max-u64 identities,
	// unknown future fields, missing bodies and an explicitly empty body list.
	let fixture: Value = serde_json::from_str(include_str!(
		"../../edda-sources/tests/fixtures/spansh-array.json"
	))?;
	for system in fixture.as_array().unwrap() {
		ingest_spansh_system(&mut other, system, "fixture").await?;
	}
	let future = read_system(&mut other, u64::MAX).await?.unwrap();
	assert_eq!(future["futureSystemField"]["accepted"], true);
	let found = find_commodity(&mut db, &query()).await?;
	assert_eq!(found["results"][0]["stock"], 55);
	assert_eq!(
		found["results"][0]["system_address"],
		"18446744073709551615"
	);
	assert!(found["results"][0]["provenance"].is_array());
	assert!(found["results"][0]["position_provenance"].is_array());
	assert!(found["results"][0]["system_provenance"]["name"].is_array());
	let mut fresh = query();
	fresh.max_age_seconds = Some(1);
	assert_eq!(find_commodity(&mut db, &fresh).await?["results"], json!([]));
	let mut stocked = query();
	stocked.min_stock = 56;
	assert_eq!(
		find_commodity(&mut db, &stocked).await?["results"],
		json!([])
	);
	let mut replay = newer.clone();
	replay["header"]["uploaderID"] = json!("other");
	replay["header"]["gatewayTimestamp"] = json!("2030-01-01T00:00:00Z");
	assert!(ingest_eddn(&mut db, &replay, "archive").await?.duplicate);
	let mut legacy = newer.clone();
	legacy["header"]["gameversion"] = json!("3.8.0.1400");
	legacy["message"]["commodities"][0]["stock"] = json!(999);
	ingest_eddn(&mut db, &legacy, "legacy").await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"][0]["stock"],
		55
	);
	// Missing and null list preserve the atomic snapshot. Explicit [] replaces it.
	for list in [None, Some(Value::Null)] {
		ingest_eddn(
			&mut db,
			&commodity("2026-03-01T00:00:00Z", "Sol", list),
			"missing",
		)
		.await?;
		assert_eq!(
			find_commodity(&mut db, &query()).await?["results"][0]["stock"],
			55
		);
	}
	ingest_eddn(
		&mut db,
		&commodity("2026-04-01T00:00:00Z", "Sol", Some(json!([]))),
		"empty",
	)
	.await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"],
		json!([])
	);
	// Omitted commodity in a newer complete observed list is not carried forward.
	ingest_eddn(
		&mut db,
		&commodity(
			"2026-05-01T00:00:00Z",
			"Sol",
			Some(json!([{"name":"silver","stock":10}])),
		),
		"omitted",
	)
	.await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"],
		json!([])
	);
	// Carrier moves invalidate its previous market even when nearby system exists.
	let mut carrier = newer.clone();
	carrier["message"]["timestamp"] = json!("2026-06-01T00:00:00Z");
	carrier["message"]["stationType"] = json!("FleetCarrier");
	ingest_eddn(&mut db, &carrier, "carrier").await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"]
			.as_array()
			.unwrap()
			.len(),
		1
	);
	let mut no_carriers = query();
	no_carriers.include_carriers = false;
	assert_eq!(
		find_commodity(&mut db, &no_carriers).await?["results"],
		json!([])
	);
	let moved = json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0"},"message":{"timestamp":"2026-07-01T00:00:00Z","event":"CarrierJump","SystemAddress":2,"StarSystem":"Alpha","StarPos":[1,0,0],"MarketID":42,"StationName":"Port","StationType":"FleetCarrier"}});
	ingest_eddn(&mut db, &moved, "move").await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"],
		json!([])
	);
	// Unknown exact name cannot pick nearby or similarly named coordinates.
	ingest_eddn(
		&mut db,
		&commodity(
			"2026-08-01T00:00:00Z",
			"Alph",
			Some(json!([{"name":"gold","stock":10}])),
		),
		"unresolved",
	)
	.await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"],
		json!([])
	);
	// Outer rollback proves evidence and projections participate in one atomic unit.
	let before = data(&mut db).await?;
	{
		let mut tx = db.begin().await?;
		let mut changed = base.clone();
		changed["date"] = json!("2026-09-03T00:00:00Z");
		changed["population"] = json!(1000);
		assert!(
			ingest_spansh_system(&mut tx, &changed, "rollback")
				.await?
				.applied
				> 0
		);
		tx.rollback().await?;
	}
	assert_eq!(data(&mut db).await?, before);
	let preview = purge_superseded(&mut db, "2100-01-01T00:00:00Z", 1000, true).await?;
	assert!(preview["eligible"].as_u64().unwrap() > 0);
	let purged = purge_superseded(&mut db, "2100-01-01T00:00:00Z", 1000, false).await?;
	assert_eq!(preview["eligible"], purged["deleted"]);
	assert_eq!(data(&mut db).await?, before);
	let missing: i64=sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.entity e CROSS JOIN LATERAL jsonb_array_elements(e.provenance->'v') p(value) WHERE NOT EXISTS(SELECT 1 FROM edda_galaxy.evidence h WHERE h.hash=p.value->>1 AND h.refs>0)").fetch_one(&mut db).await?;
	assert_eq!(missing, 0);
	// Restricted role can search, cannot write or inspect evidence.
	sqlx::query("CREATE ROLE galaxy_test_reader NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS").execute(&mut db).await?;
	grant_reader(&mut db, "galaxy_test_reader").await?;
	sqlx::query("SET ROLE galaxy_test_reader")
		.execute(&mut db)
		.await?;
	find_commodity(&mut db, &query()).await?;
	assert!(read_system(&mut db, u64::MAX).await?.is_some());
	assert!(read_body(&mut db, u64::MAX, 1).await?.is_some());
	sqlx::query("SELECT 1 FROM edda_galaxy.explorer_generation, edda_galaxy.explorer_tile LIMIT 1")
		.execute(&mut db)
		.await?;
	sqlx::query("SELECT 1 FROM edda_galaxy.body_footfall LIMIT 1")
		.execute(&mut db)
		.await?;
	sqlx::query("SELECT 1 FROM edda_galaxy.body_organic LIMIT 1")
		.execute(&mut db)
		.await?;
	// Worker status names the worker's spool root, and query performance names
	// statements and components; only the dashboard role reads them.
	for table in [
		"edda_galaxy.eddn_worker_status",
		"edda_galaxy.eddn_recent_outcome",
		"edda_galaxy.query_statement",
		"edda_galaxy.query_component",
		"edda_galaxy.query_window",
		"edda_galaxy.query_window_summary",
		"edda_galaxy.query_finding",
		"edda_galaxy.query_collector_status",
	] {
		assert!(
			sqlx::query(&format!("SELECT 1 FROM {table} LIMIT 1"))
				.execute(&mut db)
				.await
				.is_err()
		);
	}
	assert!(
		sqlx::query("DELETE FROM edda_galaxy.entity")
			.execute(&mut db)
			.await
			.is_err()
	);
	assert!(
		sqlx::query("SELECT * FROM edda_galaxy.evidence")
			.execute(&mut db)
			.await
			.is_err()
	);
	sqlx::query("RESET ROLE").execute(&mut db).await?;
	// Concurrent overlapping system/body/station inputs converge and retain exact
	// evidence reference counts. Evidence locks follow entity locks in hash order.
	let mut concurrent = a.connect().await?;
	let mut left = base.clone();
	left["date"] = json!("2026-09-01T00:00:00Z");
	left["population"] = json!(100);
	let mut right = base.clone();
	right["date"] = json!("2026-09-02T00:00:00Z");
	right["population"] = json!(200);
	let (l, r) = tokio::join!(
		ingest_spansh_system(&mut db, &left, "left"),
		ingest_spansh_system(&mut concurrent, &right, "right")
	);
	l?;
	r?;
	drop(concurrent);
	assert_eq!(
		read_system(&mut db, u64::MAX).await?.unwrap()["population"],
		200
	);
	let reference_mismatches:i64=sqlx::query_scalar("WITH actual AS (SELECT h,count(*) n FROM (SELECT DISTINCT e.world,e.kind,e.key,p.value->>1 h FROM edda_galaxy.entity e CROSS JOIN LATERAL jsonb_array_elements(e.provenance->'v') p(value)) refs GROUP BY h) SELECT count(*) FROM edda_galaxy.evidence e LEFT JOIN actual a ON a.h=e.hash WHERE e.refs<>coalesce(a.n,0)").fetch_one(&mut db).await?;
	assert_eq!(reference_mismatches, 0);
	// The dedicated body schema projects signals without erasing known materials.
	let signals = json!({"$schemaRef":"https://eddn.edcd.io/schemas/fssbodysignals/1","header":{"gameversion":"4.0"},"message":{"event":"FSSBodySignals","timestamp":"2026-10-01T00:00:00Z","SystemAddress":18_446_744_073_709_551_615_u64,"StarSystem":"Sol","StarPos":[0,0,0],"BodyID":1,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}]}});
	ingest_eddn(&mut db, &signals, "dedicated").await?;
	let body = read_body(&mut db, u64::MAX, 1).await?.unwrap();
	assert_eq!(
		body["signals"]["signals"],
		json!({"$SAA_SignalType_Biological;":2})
	);
	assert_eq!(body["materials"]["iron"], 10);
	let before = data(&mut db).await?;
	// Both checksum and physical object drift fail closed, without repair.
	{
		let mut tx = db.begin().await?;
		sqlx::query("DELETE FROM edda_galaxy.migration")
			.execute(&mut *tx)
			.await?;
		assert!(
			migrate(&mut tx)
				.await
				.unwrap_err()
				.to_string()
				.contains("untracked galaxy migration")
		);
		tx.rollback().await?;
	}
	{
		let mut tx = db.begin().await?;
		sqlx::query("UPDATE edda_galaxy.migration SET checksum='bad'")
			.execute(&mut *tx)
			.await?;
		assert!(migrate(&mut tx).await.is_err());
		tx.rollback().await?;
	}
	{
		let mut tx = db.begin().await?;
		sqlx::query("DROP INDEX edda_galaxy.galaxy_system_xy")
			.execute(&mut *tx)
			.await?;
		assert!(migrate(&mut tx).await.is_err());
		tx.rollback().await?;
	}
	// Crash with a fully reconciled API input inside an uncommitted outer
	// transaction: recovery preserves committed winners and loses all pending state.
	let raw_before = read_system(&mut db, u64::MAX).await?;
	let mut pending = db.begin().await?;
	let mut uncommitted = base.clone();
	uncommitted["date"] = json!("2026-09-04T00:00:00Z");
	uncommitted["population"] = json!(99999);
	assert!(
		ingest_spansh_system(&mut pending, &uncommitted, "crash-uncommitted")
			.await?
			.applied
			> 0
	);
	pg.crash().await?;
	drop(pending);
	drop(db);
	drop(other);
	pg.start_stopped().await?;
	let mut db = a.connect().await?;
	assert_eq!(data(&mut db).await?, before);
	assert_eq!(read_system(&mut db, u64::MAX).await?, raw_before);
	assert!(status(&mut db).await?["storage_bytes"].as_i64().unwrap() > 0);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL adversarial regression"]
async fn nested_times_exact_identity_and_compact_winners() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	{
		let mut tx = db.begin().await?;
		sqlx::query("CREATE SCHEMA edda_galaxy")
			.execute(&mut *tx)
			.await?;
		assert!(
			migrate(&mut tx)
				.await
				.unwrap_err()
				.to_string()
				.contains("untracked galaxy schema")
		);
		tx.rollback().await?;
	}
	migrate(&mut db).await?;
	let mut base = record();
	base["bodies"][0]["materials"] = json!({"Polonium":1.1});
	base["bodies"][0]["signals"] =
		json!({"updateTime":"2026-01-01T00:00:00Z","signals":{"Biological":1}});
	ingest_spansh_system(&mut db, &base, "base").await?;
	let signals = json!({"$schemaRef":"https://eddn.edcd.io/schemas/fssbodysignals/1","header":{"gameversion":"4.0"},"message":{"event":"FSSBodySignals","timestamp":"2026-03-01T00:00:00Z","SystemAddress":18_446_744_073_709_551_615_u64,"StarSystem":"Sol","StarPos":[0,0,0],"BodyID":1,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":5}]}});
	ingest_eddn(&mut db, &signals, "fresh-signals").await?;
	base["date"] = json!("2026-06-01T00:00:00Z");
	base["bodies"][0]["updateTime"] = json!("2026-06-01T00:00:00Z");
	ingest_spansh_system(&mut db, &base, "fresh-body-stale-signals").await?;
	let row: (Value, Value) =
		sqlx::query_as("SELECT data,provenance FROM edda_galaxy.entity WHERE kind='body'")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(row.0["signals"][0]["Count"], 5);
	assert_eq!(
		read_body(&mut db, u64::MAX, 1).await?.unwrap()["materials"],
		json!({"polonium":1.1})
	);
	let expanded = expand_provenance(&row.1, &row.0)?;
	assert_eq!(expanded["signals"][0], "2026-03-01T00:00:00.000000000Z");
	// Unknown signal time cannot inherit the fresh body's timestamp either.
	base["bodies"][0]["signals"] = json!({"signals":{}});
	ingest_spansh_system(&mut db, &base, "unknown-signals").await?;
	let after: Value = sqlx::query_scalar("SELECT data FROM edda_galaxy.entity WHERE kind='body'")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(after, row.0);
	// Duplicate exact names cannot override an observed stable system identity.
	ingest_spansh_system(
		&mut db,
		&json!({"id64":10,"name":"Sol","coords":[10,0,0],"date":"2026-01-01T00:00:00Z"}),
		"same-name",
	)
	.await?;
	let found = find_commodity(&mut db, &query()).await?;
	assert_eq!(found["results"].as_array().unwrap().len(), 1);
	assert_eq!(
		found["results"][0]["system_address"],
		"18446744073709551615"
	);
	// Name-only commodity evidence stays unresolved while that name is ambiguous.
	ingest_eddn(
		&mut db,
		&commodity(
			"2026-07-01T00:00:00Z",
			"Sol",
			Some(json!([{"name":"gold","stock":5}])),
		),
		"name-only",
	)
	.await?;
	assert_eq!(
		find_commodity(&mut db, &query()).await?["results"],
		json!([])
	);
	let before: Vec<(Value, Value)> =
		sqlx::query_as("SELECT data,provenance FROM edda_galaxy.entity ORDER BY world,kind,key")
			.fetch_all(&mut db)
			.await?;
	purge_superseded(&mut db, "2100-01-01T00:00:00Z", 1000, false).await?;
	let after: Vec<(Value, Value)> =
		sqlx::query_as("SELECT data,provenance FROM edda_galaxy.entity ORDER BY world,kind,key")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(before, after);
	let mismatches: i64 = sqlx::query_scalar("WITH actual AS (SELECT h,count(*) n FROM (SELECT DISTINCT world,kind,key,p.value->>1 h FROM edda_galaxy.entity CROSS JOIN LATERAL jsonb_array_elements(provenance->'v') p(value)) r GROUP BY h) SELECT count(*) FROM actual a FULL JOIN edda_galaxy.evidence e ON e.hash=a.h WHERE coalesce(e.refs,-1)<>coalesce(a.n,0)").fetch_one(&mut db).await?;
	assert_eq!(mismatches, 0);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated compressed record regression"]
async fn compressed_chunks_preserve_facts_partial_updates_and_reclaim_members() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	let mut first = record();
	first["stations"][0]["shipyard"] =
		json!({"updateTime":"2026-01-02T00:00:00Z","ships":[{"name":"Python"}]});
	first["bodies"][0]["stations"] = json!([{"id":77,"name":"Ground","updateTime":"2026-01-02T00:00:00Z","outfitting":{"updateTime":"2026-01-02T00:00:00Z","modules":[{"name":"Laser"}]}}]);
	let second = json!({"id64":2,"name":"Alpha","date":"2026-01-01T00:00:00Z","coords":[1,0,0],"bodies":[{"bodyId":1,"name":"Alpha 1","updateTime":"2026-01-01T00:00:00Z","mass":20}]});
	ingest_spansh_chunk(&mut db, &[first.clone(), second.clone()], "base").await?;
	let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy.system_record_chunk),(SELECT count(*) FROM edda_galaxy.system_record_location),(SELECT count(*) FROM edda_galaxy.entity WHERE kind='body')").fetch_one(&mut db).await?;
	assert_eq!(counts, (1, 2, 0));
	let r = read_system(&mut db, u64::MAX).await?.unwrap();
	assert_eq!(r["stations"][0]["shipyard"]["ships"][0]["name"], "Python");
	assert_eq!(
		r["bodies"][0]["stations"][0]["outfitting"]["modules"][0]["name"],
		"Laser"
	);
	let initial = status(&mut db).await?;
	assert!(
		ingest_spansh_chunk(&mut db, &[second, first], "archive-replay")
			.await?
			.duplicate
	);
	assert_eq!(initial, status(&mut db).await?);
	let partial = json!({"id64":2,"name":"Alpha","date":"2026-03-01T00:00:00Z","bodies":[{"bodyId":1,"updateTime":"2026-03-01T00:00:00Z","mass":null,"name":"Alpha renamed"}]});
	ingest_spansh_chunk(&mut db, &[partial], "partial").await?;
	let body = read_body(&mut db, 2, 1).await?.unwrap();
	assert_eq!(body["mass"], 20);
	assert_eq!(body["name"], "Alpha renamed");
	let refs: (i64, i64, i64) = sqlx::query_as(
		"SELECT count(*),sum(refs)::bigint,sum(entries)::bigint FROM edda_galaxy.system_record_chunk",
	)
	.fetch_one(&mut db)
	.await?;
	// The old shared chunk has been repacked: neither chunk retains dead members.
	assert_eq!(refs, (2, 2, 2));
	let stale = json!({"id64":2,"name":"Alpha","date":"2026-02-01T00:00:00Z","bodies":[{"bodyId":1,"updateTime":"2026-02-01T00:00:00Z","mass":10,"name":"stale"}]});
	ingest_spansh_chunk(&mut db, &[stale], "delayed").await?;
	let body = read_body(&mut db, 2, 1).await?.unwrap();
	assert_eq!(body["mass"], 10); // Per-field: missing mass in March did not refresh January mass.
	assert_eq!(body["name"], "Alpha renamed");
	let before = read_system(&mut db, 2).await?;
	{
		let mut tx = db.begin().await?;
		ingest_spansh_system(
			&mut tx,
			&json!({"id64":2,"name":"rolled back","date":"2026-04-01T00:00:00Z"}),
			"rollback",
		)
		.await?;
		tx.rollback().await?;
	}
	assert_eq!(before, read_system(&mut db, 2).await?);
	assert!(ingest_spansh_chunk(&mut db, &[], "empty").await.is_err());
	assert!(
		ingest_spansh_chunk(&mut db, &vec![json!({}); 65], "too-many")
			.await
			.is_err()
	);
	assert!(
		ingest_spansh_chunk(
			&mut db,
			&[json!({"id64":2,"name":"x","huge":"x".repeat(16*1024*1024)})],
			"too-big"
		)
		.await
		.is_err()
	);
	// Deliberately create more fragments than one ingestion's repair budget.
	for pair in 0..4u64 {
		let systems:Vec<Value>=(0..2u64).map(|offset|json!({"id64":100+pair*2+offset,"name":format!("Fixture {pair} {offset}"),"date":"2026-01-01T00:00:00Z"})).collect();
		ingest_spansh_chunk(&mut db, &systems, "fragment-fixture").await?;
	}
	let updates: Vec<Value> = (0..4u64)
		.map(
			|i| json!({"id64":100+i*2,"name":format!("Updated {i}"),"date":"2026-02-01T00:00:00Z"}),
		)
		.collect();
	ingest_spansh_chunk(&mut db, &updates, "fragment-updates").await?;
	let dry = compact_records(&mut db, 100, true).await?;
	assert_eq!(dry["eligible_fragmented"], 2);
	assert_eq!(dry["repacked"], 0);
	let before = read_system(&mut db, 101).await?;
	assert_eq!(compact_records(&mut db, 100, false).await?["repacked"], 2);
	assert_eq!(
		compact_records(&mut db, 100, true).await?["eligible_fragmented"],
		0
	);
	assert_eq!(before, read_system(&mut db, 101).await?);
	let mismatches:i64=sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.system_record_chunk c WHERE refs<>(SELECT count(*) FROM edda_galaxy.system_record_location s WHERE s.chunk=c.hash)").fetch_one(&mut db).await?;
	assert_eq!(mismatches, 0);
	println!("compressed fixture storage: {}", status(&mut db).await?);
	pg.stop().await?;
	Ok(())
}

const PAD_OBSERVED: &str = "2026-01-01T00:00:00.000000000Z";
const ARRIVAL_OBSERVED: &str = "2026-01-03T00:00:00.000000000Z";

async fn seed_commodity_capabilities(db: &mut sqlx::PgConnection) -> Result<()> {
	for (id, kind, pads, arrival) in [
		(1, "Outpost", json!(null), json!(8)),
		(
			2,
			"Orbis",
			json!({"small":0,"medium":1,"large":0}),
			json!(8),
		),
		(
			3,
			"Orbis",
			json!({"small":0,"medium":0,"large":1}),
			json!(100),
		),
		(4, "Orbis", json!(null), json!(9)),
		(
			5,
			"Orbis",
			json!({"small":0,"medium":0,"large":1}),
			json!(null),
		),
		(
			6,
			"Orbis",
			json!({"small":0,"medium":0,"large":1}),
			json!(12),
		),
	] {
		ingest_spansh_system(
			db,
			&json!({
				"id64":id,"name":format!("System {id}"),"coords":[if id == 6 { 18 } else { id },0,0],"date":PAD_OBSERVED,
				"stations":[{"id":id,"name":"Port","type":kind,"updateTime":PAD_OBSERVED,
					"landingPads":pads,"distanceToArrival":arrival,
					"market":{"updateTime":PAD_OBSERVED,"commodities":[
						{"name":"Gold","symbol":"gold","supply":100,"buyPrice":5}
					]}}]
			}),
			"commodity-filter-fixture",
		)
		.await?;
	}
	ingest_spansh_system(
		db,
		&json!({
			"id64":6,"name":"System 6","coords":[18,0,0],"date":PAD_OBSERVED,
			"stations":[{"id":6,"updateTime":ARRIVAL_OBSERVED,"distanceToArrival":10}]
		}),
		"commodity-filter-arrival-fixture",
	)
	.await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL commodity station capability filters"]
async fn commodity_filters_station_capabilities_before_limiting() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	seed_commodity_capabilities(&mut db).await?;
	let unfiltered = find_commodity(&mut db, &query()).await?;
	assert_eq!(unfiltered["results"].as_array().unwrap().len(), 6);
	// Without capability options, rows keep the original response shape.
	for row in unfiltered["results"].as_array().unwrap() {
		for key in [
			"landing_pads",
			"pad_inferred_from_type",
			"pad_basis",
			"distance_to_arrival_ls",
			"observed_at",
		] {
			assert!(row.get(key).is_none(), "{key} in {row}");
		}
	}
	for sparse in [true, false] {
		if !sparse {
			// Extra indexed markets lacking a resolvable position force the regional
			// strategy without changing the expected results.
			sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data) SELECT 'live','station',n::text,'{\"market\":{\"commodities\":{\"gold\":{\"stock\":100}}}}'::jsonb FROM generate_series(100,228) n")
				.execute(&mut db)
				.await?;
		}
		assert_eq!(find_commodity(&mut db, &query()).await?, unfiltered);
		let mut filtered = CommodityQuery {
			min_pad: Some(edda_domain::query::PadSize::Large),
			max_arrival_ls: Some(10.0),
			limit: 1,
			..query()
		};
		let strict = find_commodity(&mut db, &filtered).await?;
		let observed = &strict["results"][0];
		assert_eq!(observed["market_id"], "6");
		assert_eq!(observed["pad_basis"], "observed");
		assert_eq!(observed["landing_pads"]["large"], 1);
		assert_eq!(observed["distance_to_arrival_ls"], 10);
		assert_eq!(observed["observed_at"]["landing_pads"], PAD_OBSERVED);
		assert_eq!(
			observed["observed_at"]["distance_to_arrival_ls"],
			ARRIVAL_OBSERVED
		);
		filtered.allow_inferred_pads = true;
		let with_inference = find_commodity(&mut db, &filtered).await?;
		let inferred = &with_inference["results"][0];
		assert_eq!(inferred["market_id"], "4");
		assert_eq!(inferred["pad_basis"], "inferred_from_type");
		assert_eq!(inferred["pad_inferred_from_type"], "large");
		assert_eq!(
			inferred["observed_at"]["pad_inferred_from_type"],
			PAD_OBSERVED
		);
		assert!(inferred["landing_pads"].is_null());

		filtered.min_pad = None;
		filtered.allow_inferred_pads = false;
		filtered.limit = 10;
		let distance_only = find_commodity(&mut db, &filtered).await?;
		let ids: Vec<_> = distance_only["results"]
			.as_array()
			.unwrap()
			.iter()
			.map(|row| row["market_id"].as_str().unwrap())
			.collect();
		assert_eq!(ids, ["1", "2", "4", "6"]);
	}
	// The tiered layout has no station capability projection, so it refuses
	// the options instead of ignoring them.
	sqlx::query("SET edda.galaxy_layout='tiered-v1'")
		.execute(&mut db)
		.await?;
	for filtered in [
		CommodityQuery {
			min_pad: Some(edda_domain::query::PadSize::Small),
			..query()
		},
		CommodityQuery {
			allow_inferred_pads: true,
			..query()
		},
		CommodityQuery {
			max_arrival_ls: Some(1000.0),
			..query()
		},
	] {
		let error = find_commodity(&mut db, &filtered).await.unwrap_err();
		assert!(
			error
				.to_string()
				.contains("require the legacy galaxy layout"),
			"{error:#}"
		);
	}
	pg.stop().await?;
	Ok(())
}

async fn seed_sell_markets(db: &mut sqlx::PgConnection) -> Result<()> {
	let recent = chrono::Utc::now().to_rfc3339();
	for (id, distance, price, demand, kind, arrival, stamp) in [
		(1, 2, 30, 100, "Orbis", 5, recent.as_str()),
		(2, 17, 50, 40, "Orbis", 5, recent.as_str()),
		(3, 18, 50, 100, "FleetCarrier", 5, recent.as_str()),
		(4, 3, 99, 0, "Orbis", 5, recent.as_str()),
		(5, 4, 0, 100, "Orbis", 5, recent.as_str()),
		(6, 21, 99, 100, "Orbis", 5, recent.as_str()),
		(7, 5, 99, 100, "Orbis", 5, PAD_OBSERVED),
		(8, 6, 99, 100, "Outpost", 5, recent.as_str()),
		(9, 7, 99, 100, "Orbis", 15, recent.as_str()),
		(10, 8, 25, 100, "Orbis", 5, recent.as_str()),
		(11, 9, 75, 100, "Orbis", 5, recent.as_str()),
		(12, 10, 99, 100, "Orbis", 5, recent.as_str()),
		(13, 11, 99, 100, "Orbis", 5, recent.as_str()),
	] {
		ingest_spansh_system(
			db,
			&json!({
				"id64":id,"name":format!("System {id}"),"coords":[distance,0,0],"date":stamp,
				"stations":[{"id":id,"name":"Port","type":kind,"updateTime":stamp,
					"distanceToArrival":arrival,"landingPads":if id == 11 {
						Value::Null
					} else if id == 8 {
						json!({"small":1,"medium":1,"large":0})
					} else {
						json!({"small":0,"medium":0,"large":1})
					},
					"market":{"updateTime":stamp,"commodities":[
						{"name":"Gold","symbol":"gold","supply":0,
							"sellPrice":if id == 12 { json!("unknown") } else { json!(price) },
							"demand":if id == 13 { json!("unknown") } else { json!(demand) },
							"meanPrice":if id == 2 { Some(20) } else { None }}
					]}}]
			}),
			"sell-fixture",
		)
		.await?;
	}
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL commodity sell search"]
async fn commodity_sell_search_ranks_the_full_radius_after_filters() -> Result<()> {
	use edda_domain::query::{CommoditySide, PadSize};

	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	seed_sell_markets(&mut db).await?;
	for sparse in [true, false] {
		if !sparse {
			sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data) SELECT 'live','station',n::text,'{\"market\":{\"commodities\":{\"gold\":{\"demand\":100,\"sellPrice\":99}}}}'::jsonb FROM generate_series(100,228) n")
				.execute(&mut db)
				.await?;
		}
		let mut sell = CommodityQuery {
			side: CommoditySide::Sell,
			quantity: Some(50),
			max_age_seconds: Some(3600),
			min_pad: Some(PadSize::Large),
			max_arrival_ls: Some(10.0),
			limit: 2,
			..query()
		};
		// The first ring already has two qualifying offers. Both higher-priced
		// offers are outside it, and their prices tie.
		let result = find_commodity(&mut db, &sell).await?;
		let rows = result["results"].as_array().unwrap();
		assert_eq!(rows.len(), 2);
		assert_eq!(rows[0]["market_id"], "2");
		assert_eq!(rows[1]["market_id"], "3");
		assert_eq!(rows[0]["sell_price"], 50);
		assert_eq!(rows[0]["demand"], 40);
		assert_eq!(rows[0]["mean_price"], 20);
		assert_eq!(rows[0]["demand_covers"], false);
		assert_eq!(rows[1]["demand_covers"], true);
		assert!(rows[1].get("mean_price").is_none());
		assert_eq!(rows[0]["distance_ly"].as_f64(), Some(17.0));
		assert!(rows[0]["timestamp"].is_string());
		assert!(rows[0]["provenance"].is_array());
		assert_eq!(rows[0]["pad_basis"], "observed");

		sell.limit = 10;
		let all = find_commodity(&mut db, &sell).await?;
		assert_eq!(all["results"].as_array().unwrap().len(), 4);
		sell.min_demand = 50;
		sell.include_carriers = false;
		sell.quantity = None;
		let filtered = find_commodity(&mut db, &sell).await?;
		let rows = filtered["results"].as_array().unwrap();
		assert_eq!(rows.len(), 2);
		assert_eq!(rows[0]["market_id"], "1");
		assert_eq!(rows[1]["market_id"], "10");
		assert!(rows[0].get("demand_covers").is_none());
		sell.allow_inferred_pads = true;
		let inferred = find_commodity(&mut db, &sell).await?;
		assert_eq!(inferred["results"][0]["market_id"], "11");
		assert_eq!(inferred["results"][0]["pad_basis"], "inferred_from_type");

		sell.commodity = "unknown-fixture-commodity".into();
		assert_eq!(find_commodity(&mut db, &sell).await?["results"], json!([]));
	}
	// Neither side silently ignores an option meant for the other.
	for mismatched in [
		CommodityQuery {
			quantity: Some(300),
			..query()
		},
		CommodityQuery {
			min_demand: 5,
			..query()
		},
		CommodityQuery {
			side: CommoditySide::Sell,
			min_stock: 5,
			..query()
		},
	] {
		let error = find_commodity(&mut db, &mismatched).await.unwrap_err();
		assert!(error.to_string().contains("must match the requested side"));
	}
	sqlx::query("SET edda.galaxy_layout='tiered-v1'")
		.execute(&mut db)
		.await?;
	let error = find_commodity(
		&mut db,
		&CommodityQuery {
			side: CommoditySide::Sell,
			..query()
		},
	)
	.await
	.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("sell search requires the legacy galaxy layout")
	);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL buy response compatibility"]
async fn legacy_buy_response_is_byte_compatible() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let provenance = json!([PAD_OBSERVED, "fixture", "fixture"]);
	let clock = json!({"v":[provenance],"x":{}});
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES ('live','system','1',$1,$3),('live','station','2',$2,$3)")
		.bind(json!({"name":"Fixture","coords":[0,0,0]}))
		.bind(json!({
			"name":"Port","type":"Orbis","position":{"systemAddress":"1","system":"Fixture"},
			"market":{"system":"Fixture","commodities":{"gold":{"stock":50,"buyPrice":100}}}
		}))
		.bind(clock)
		.execute(&mut db)
		.await?;

	let legacy_query = json!({
		"center_ly":[0.0,0.0,0.0],"commodity":"gold","include_carriers":true,"limit":10,
		"max_age_seconds":null,"min_stock":1,"radius_ly":20.0
	});
	let expected = json!({
		"results":[{
			"system_address":"1","system_name":"Fixture","coords":[0,0,0],"distance_ly":0,
			"market_id":"2","station_name":"Port","station_type":"Orbis",
			"commodity":{"stock":50,"buyPrice":100},"stock":50,"timestamp":PAD_OBSERVED,
			"provenance":provenance,"position_provenance":provenance,
			"system_provenance":{"coords":provenance,"name":provenance},"coverage":"partial"
		}],
		"world":"live","coverage":"partial","query":legacy_query,
		"limitations":[
			"Observed public markets only; missing or omitted commodities do not establish availability or illegality.",
			"Unknown/Legacy clients and unresolved or ambiguous exact system names are excluded.",
			"Carrier markets require position confirmation no newer than the market snapshot.",
			"Retained system records remain queryable regardless of age; timestamps describe observations, not guarantees."
		]
	});
	let mut explicit_buy = legacy_query.clone();
	explicit_buy["side"] = json!("buy");
	let expected = serde_json::to_vec(&expected)?;
	for args in [legacy_query, explicit_buy] {
		let args: CommodityQuery = serde_json::from_value(args)?;
		assert_eq!(
			serde_json::to_vec(&find_commodity(&mut db, &args).await?)?,
			expected
		);
	}
	pg.stop().await?;
	Ok(())
}
