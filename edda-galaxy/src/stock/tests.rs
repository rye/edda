use super::*;
use crate::{expand_provenance, ingest_eddn, migrate, migrate_online};
use edda_test_support::IsolatedPostgres;
use serde_json::json;

const DAY_1: &str = "2026-10-01T00:00:00Z";
const DAY_2: &str = "2026-10-02T00:00:00Z";
const DAY_3: &str = "2026-10-03T00:00:00Z";

fn message(schema: &str, time: &str, system: &str, list: &Value) -> Value {
	let field = if schema == "shipyard/2" {
		"ships"
	} else {
		"modules"
	};
	json!({
		"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}"),
		"header":{"gameversion":"CAPI-Live-shipyard"},
		"message":{"systemName":system,"stationName":"Port","marketId":42,"timestamp":time,
			"horizons":true,"odyssey":true,(field):list}
	})
}
/// The same list as `outfitting/3` reports it.
fn priced(names: &[&str]) -> Value {
	names
		.iter()
		.map(|name| json!({"id":1,"Name":name,"BuyPrice":100,"BuyMercCoinsPrice":0}))
		.collect()
}
/// Symbols like the game's, enough of them to be stored outside the row.
fn modules(count: usize) -> Value {
	(0..count)
		.map(|n| {
			json!(format!(
				"Int_Fixture{:x}_Size{}_Class{}",
				n * 7919,
				n % 8,
				n % 5
			))
		})
		.collect()
}
type Row = (String, String, String, Vec<String>);
async fn rows(db: &mut PgConnection) -> Result<Vec<Row>> {
	Ok(sqlx::query_as(
		"SELECT market_id,kind,to_char(observed_at AT TIME ZONE 'UTC','YYYY-MM-DD'),symbols
		 FROM edda_galaxy.station_stock WHERE source=3 AND items IS NULL ORDER BY market_id,kind",
	)
	.fetch_all(db)
	.await?)
}
async fn station(db: &mut PgConnection) -> Result<(Value, Value)> {
	let (data, provenance) = sqlx::query_as(
		"SELECT data,provenance FROM edda_galaxy.entity WHERE world='live' AND kind='station' AND key='42'",
	)
	.fetch_one(db)
	.await?;
	let provenance = expand_provenance(&provenance, &data)?;
	Ok((data, provenance))
}
async fn versions_without_stock(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT concat_ws(' ',key,ctid,xmin) FROM edda_galaxy.entity
		 UNION ALL SELECT concat_ws(' ',hash,ctid,xmin) FROM edda_galaxy.evidence ORDER BY 1",
	)
	.fetch_all(db)
	.await?)
}
/// Physical row versions of everything a message may write.
async fn versions(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT concat_ws(' ',key,ctid,xmin) FROM edda_galaxy.entity
		 UNION ALL SELECT concat_ws(' ',hash,ctid,xmin) FROM edda_galaxy.evidence
		 UNION ALL SELECT concat_ws(' ',market_id,kind,ctid,xmin) FROM edda_galaxy.station_stock
		 ORDER BY 1",
	)
	.fetch_all(db)
	.await?)
}

#[test]
fn every_schema_gives_one_normalized_list() -> Result<()> {
	for (kind, message, expected) in [
		(
			Kind::Module,
			json!({"modules":["Hpt_Cannon_Fixed_Small","int_engine_size3_class5_fast","hpt_cannon_fixed_small"]}),
			Some(vec![
				"hpt_cannon_fixed_small",
				"int_engine_size3_class5_fast",
			]),
		),
		(
			Kind::Module,
			json!({"modules":priced(&["$Int_Engine_Size3_Class5_Fast_name;","Hpt_Cannon_Fixed_Small"])}),
			Some(vec![
				"hpt_cannon_fixed_small",
				"int_engine_size3_class5_fast",
			]),
		),
		(
			Kind::Ship,
			json!({"ships":["TypeX_3","Anaconda"],"allowCobraMkIV":true}),
			Some(vec!["anaconda", "typex_3"]),
		),
		(Kind::Module, json!({"modules":[]}), Some(vec![])),
		(Kind::Ship, json!({"ships":[]}), Some(vec![])),
		(Kind::Module, json!({"modules":null}), None),
		(Kind::Ship, json!({"modules":["a"]}), None),
	] {
		let list = kind.list(&message)?;
		assert_eq!(
			list.map(|list| list.symbols).as_deref(),
			expected
				.map(|list| list.into_iter().map(str::to_owned).collect::<Vec<_>>())
				.as_deref(),
			"{message}"
		);
	}
	assert_eq!(symbol("Int_\u{e9}\0A Size\u{200b}1"), "int_asize1");
	for list in [
		json!("a"),
		json!(["\u{e9}\0"]),
		json!({"a":1}),
		json!([1]),
		json!([{"id":1}]),
		json!([""]),
		json!(["$;"]),
	] {
		assert!(
			Kind::Module.list(&json!({"modules":list})).is_err(),
			"{list}"
		);
	}
	for (list, what) in [
		(json!(["a".repeat(129)]), "symbol length"),
		(json!(vec!["a"; 4_097]), "list length"),
	] {
		let error = Kind::Ship.list(&json!({"ships":list})).unwrap_err();
		assert!(error.is::<crate::Implausible>());
		assert_eq!(error.to_string(), format!("implausible {what}"));
	}
	Ok(())
}

fn v2(time: &str, list: &Value) -> Value {
	message("outfitting/2", time, "Home", list)
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn the_newest_list_wins_in_every_order() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let v3 = |time, list: &[&str]| message("outfitting/3", time, "Home", &priced(list));
	for (messages, day, expected) in [
		// Versions 2 and 3 compete on time alone.
		(
			[
				v2(DAY_1, &json!(["old"])),
				v3(DAY_2, &["New"]),
				v2(DAY_1, &json!(["new", "old"])),
			],
			"2026-10-02",
			vec!["new"],
		),
		// An empty list is an observation. A missing one is not.
		(
			[
				v2(DAY_1, &json!(["old"])),
				v2(DAY_2, &json!([])),
				v2(DAY_3, &Value::Null),
			],
			"2026-10-02",
			vec![],
		),
		// Equal times: the longer list, then the one that sorts last.
		(
			[
				v2(DAY_1, &json!(["b"])),
				v3(DAY_1, &["a", "c"]),
				v2(DAY_1, &json!(["a", "b"])),
			],
			"2026-10-01",
			vec!["a", "c"],
		),
		// A repeated list moves only the time.
		(
			[
				v2(DAY_1, &json!(["a"])),
				v3(DAY_3, &["A"]),
				v2(DAY_2, &json!(["a"])),
			],
			"2026-10-03",
			vec!["a"],
		),
	] {
		for order in [
			[0, 1, 2],
			[0, 2, 1],
			[1, 0, 2],
			[1, 2, 0],
			[2, 0, 1],
			[2, 1, 0],
		] {
			let mut tx = db.begin().await?;
			for i in order {
				ingest_eddn(&mut tx, &messages[i], "eddn").await?;
			}
			let stored = rows(&mut tx).await?;
			assert_eq!(
				stored,
				[(
					"42".into(),
					"module".into(),
					day.into(),
					expected.iter().map(|&s| s.to_owned()).collect()
				)],
				"{order:?}"
			);
			let before = versions(&mut tx).await?;
			for message in &messages {
				assert!(ingest_eddn(&mut tx, message, "replay").await?.ignored);
			}
			assert_eq!(versions(&mut tx).await?, before, "{order:?}");
			tx.rollback().await?;
		}
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn kinds_are_separate_and_only_live_messages_count() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let ships = message("shipyard/2", DAY_2, "Home", &json!(["Anaconda"]));
	let report = ingest_eddn(&mut db, &ships, "eddn").await?;
	assert_eq!((report.classification, report.applied), ("applied", 3));
	ingest_eddn(&mut db, &v2(DAY_2, &json!(["a"])), "eddn").await?;
	assert_eq!(rows(&mut db).await?.len(), 2);
	for (time, reason) in [
		(DAY_2, "unchanged"),
		(DAY_1, "older_observation"),
		("2099-01-01T00:00:00Z", "future_observation"),
	] {
		let report = ingest_eddn(&mut db, &v2(time, &json!(["a"])), "eddn").await?;
		assert_eq!(
			(report.classification, report.reason),
			("ignored", Some(reason))
		);
	}
	// Other worlds keep their identity rows and never reach the Live table.
	for version in ["CAPI-Legacy-shipyard", "3.8.0.2100", "", "CAPI-shipyard"] {
		let mut other = v2(DAY_3, &json!(["legacy"]));
		other["header"]["gameversion"] = json!(version);
		ingest_eddn(&mut db, &other, "eddn").await?;
	}
	let stock = read_station_stock(&mut db, 42).await?.unwrap();
	assert_eq!(
		stock,
		json!({"market_id":"42","station_name":"Port","station_type":null,
			"system_name":"Home","system_address":null,"stock":{
			"module":{"symbols":["a"],"observed_at":"2026-10-02T00:00:00.000000Z"},
			"ship":{"symbols":["anaconda"],"observed_at":"2026-10-02T00:00:00.000000Z"}}})
	);
	assert_eq!(read_station_stock(&mut db, 43).await?, None);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn a_list_moves_its_station_only_forward_and_keeps_its_row() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let docked = |time: &str, system: &str, address: u64| {
		json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0"},
			"message":{"event":"Docked","timestamp":time,"StarSystem":system,"SystemAddress":address,
				"StarPos":[address,0,0],"MarketID":42,"StationName":"Port","StationType":"FleetCarrier"}
		})
	};
	ingest_eddn(&mut db, &docked(DAY_2, "Home", 1), "eddn").await?;
	let (docked_data, _) = station(&mut db).await?;
	let outfitting =
		|time: &str, system: &str| message("outfitting/2", time, system, &modules(900));

	// An older list is news, but the carrier has moved since.
	let report = ingest_eddn(&mut db, &outfitting(DAY_1, "Before"), "eddn").await?;
	assert_eq!((report.classification, report.applied), ("applied", 1));
	assert_eq!(station(&mut db).await?.0, docked_data);

	// Confirming the system keeps its address and moves only the times.
	let state = "SELECT pg_column_toast_chunk_id(symbols)::bigint FROM edda_galaxy.station_stock";
	let list: Option<i64> = sqlx::query_scalar(state).fetch_one(&mut db).await?;
	assert!(list.is_some(), "fixture list must be stored out of line");
	ingest_eddn(&mut db, &outfitting(DAY_3, "Home"), "eddn").await?;
	let (data, provenance) = station(&mut db).await?;
	assert_eq!(data, docked_data);
	assert_eq!(data["position"]["systemAddress"], "1");
	assert_eq!(provenance["position"][0], "2026-10-03T00:00:00.000000000Z");
	assert_eq!(provenance["type"][0], "2026-10-02T00:00:00.000000000Z");
	let kept: Option<i64> = sqlx::query_scalar(state).fetch_one(&mut db).await?;
	assert_eq!(kept, list, "an unchanged list is not written again");

	// A newer report moves the station, as a commodity report does.
	ingest_eddn(
		&mut db,
		&outfitting("2026-10-04T00:00:00Z", "After"),
		"eddn",
	)
	.await?;
	let (data, _) = station(&mut db).await?;
	assert_eq!(data["position"], json!({"system":"After"}));
	ingest_eddn(&mut db, &docked("2026-10-05T00:00:00Z", "After", 3), "eddn").await?;
	ingest_eddn(&mut db, &outfitting(DAY_3, "Home"), "eddn").await?;
	assert_eq!(
		station(&mut db).await?.0["position"],
		json!({"system":"After","systemAddress":"3"})
	);

	// Repeats are heap-only updates, so the symbol index does not grow.
	let index = "SELECT pg_relation_size('edda_galaxy.galaxy_station_stock_symbols')";
	let before: i64 = sqlx::query_scalar(index).fetch_one(&mut db).await?;
	for minute in 0..60 {
		let time = format!("2026-10-06T00:{minute:02}:00Z");
		ingest_eddn(&mut db, &outfitting(&time, "After"), "eddn").await?;
	}
	sqlx::query("SELECT pg_stat_force_next_flush()")
		.execute(&mut db)
		.await?;
	let (updates, hot): (i64, i64) = sqlx::query_as(
		"SELECT n_tup_upd,n_tup_hot_upd FROM pg_stat_user_tables WHERE relname='station_stock'",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(updates >= 60 && hot == updates, "{hot} of {updates}");
	let after: i64 = sqlx::query_scalar(index).fetch_one(&mut db).await?;
	assert_eq!(after, before);
	pg.stop().await?;
	Ok(())
}

type Search<'q, T> = sqlx::query::QueryScalar<'q, sqlx::Postgres, T, sqlx::postgres::PgArguments>;
fn search<T>(sql: &str, sparse: bool) -> Search<'_, T>
where
	(T,): for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow>,
{
	sqlx::query_scalar(sql)
		.bind("module")
		.bind("int_rare")
		.bind(0.0)
		.bind(0.0)
		.bind(0.0)
		.bind(100.0)
		.bind(20_i64)
		.bind(sparse)
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn searches_start_from_stations_or_systems_and_agree() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	sqlx::query("SET statement_timeout='60s'")
		.execute(&mut db)
		.await?;
	// Station 1000+n is n light years away. Every third has no system address.
	// The systems of stations 1010 and 1011 share a name.
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance)
		 SELECT 'live','system',n::text,jsonb_build_object(
			'name','System '||CASE n WHEN 11 THEN 10 ELSE n END,'coords',jsonb_build_array(n,0,0)),'{}'
		 FROM generate_series(1,2000) n;
		 INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance)
		 SELECT 'live','station',(1000+n)::text,jsonb_build_object('name','Port '||n,'position',
			jsonb_build_object('system','System '||CASE n WHEN 11 THEN 10 ELSE n END)
			|| CASE WHEN n%3=2 THEN '{}' ELSE jsonb_build_object('systemAddress',n::text) END),'{}'
		 FROM generate_series(1,2000) n;
		 INSERT INTO edda_galaxy.station_stock(observed_at,source,market_id,kind,symbols)
		 SELECT '2026-10-01T00:00:00Z',3,(1000+n)::text,'module',
			ARRAY(SELECT 'int_fixture'||s FROM generate_series(1,40) s)
				|| CASE WHEN n%2=1 THEN ARRAY['int_half'] ELSE '{}' END
				|| CASE WHEN n%40=5 THEN ARRAY['int_rare'] ELSE '{}' END
		 FROM generate_series(1,2000) n",
	)
	.execute(&mut db)
	.await?;
	sqlx::query("VACUUM ANALYZE edda_galaxy.entity,edda_galaxy.station_stock")
		.execute(&mut db)
		.await?;
	let markets = |rows: Vec<Value>| -> Vec<u64> {
		rows.iter()
			.map(|row| row["market_id"].as_str().unwrap().parse().unwrap())
			.collect()
	};
	let origin = [0.0; 3];
	let half = find_stock(&mut db, Kind::Module, "Int_Half", origin, 100.0, 7).await?;
	assert_eq!(
		half[0],
		json!({"market_id":"1001","station_name":"Port 1","station_type":null,"system_address":"1",
			"system_name":"System 1","coords":[1,0,0],"distance_ly":1,
			"observed_at":"2026-10-01T00:00:00.000000Z"})
	);
	// Station 1011 has only a name that two systems share.
	assert_eq!(markets(half), [1001, 1003, 1005, 1007, 1009, 1013, 1015]);
	let rare = find_stock(&mut db, Kind::Module, "$int_rare_name;", origin, 100.0, 9).await?;
	assert_eq!(markets(rare), [1005, 1045, 1085]);
	for (kind, name) in [(Kind::Module, "int_none"), (Kind::Ship, "int_half")] {
		let rows = find_stock(&mut db, kind, name, origin, 50.0, 9).await?;
		assert_eq!(rows, [] as [Value; 0]);
	}
	assert!(
		find_stock(&mut db, Kind::Ship, "a", origin, 100.1, 9)
			.await
			.is_err()
	);

	// Either start finds the same stations, through its own indexes.
	let sql = include_str!("../stock_search.sql");
	let mut found = Vec::new();
	for (sparse, indexes) in [
		(
			true,
			[
				"galaxy_station_stock_symbols",
				"entity_pkey",
				"galaxy_system_name",
			],
		),
		(
			false,
			[
				"galaxy_system_xz",
				"galaxy_station_address",
				"galaxy_station_system",
			],
		),
	] {
		let explain = format!("EXPLAIN {sql}");
		let plan: Vec<String> = search(&explain, sparse).fetch_all(&mut db).await?;
		let plan = plan.join("\n");
		for index in indexes {
			assert!(plan.contains(index), "{sparse} {index}: {plan}");
		}
		assert!(!plan.contains("Seq Scan on entity"), "{plan}");
		let rows: Vec<Value> = search(sql, sparse).fetch_all(&mut db).await?;
		found.push(rows);
	}
	assert_eq!(found[0].len(), 3);
	assert_eq!(found[0], found[1]);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn the_table_is_added_after_later_migrations() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let history = "SELECT jsonb_agg(to_jsonb(m) ORDER BY version) FROM edda_galaxy.migration m WHERE version<>63";
	let later: Value = sqlx::query_scalar(history).fetch_one(&mut db).await?;
	// A store that already has migrations 64 to 67. It is also the documented
	// way back to an earlier build.
	sqlx::raw_sql(
		"BEGIN; DROP TABLE edda_galaxy.station_stock;
		 DELETE FROM edda_galaxy.migration WHERE version=63; COMMIT",
	)
	.execute(&mut db)
	.await?;
	let outfitting = message("outfitting/2", DAY_1, "Home", &json!(["a"]));
	// Held like an unsupported schema: nothing is written, not even the station.
	let before = versions_without_stock(&mut db).await?;
	let report = ingest_eddn(&mut db, &outfitting, "before upgrade").await?;
	assert_eq!((report.classification, report.applied), (UNSUPPORTED, 0));
	assert_eq!(versions_without_stock(&mut db).await?, before);

	migrate_online(&mut db).await?;
	migrate(&mut db).await?;
	let history: Value = sqlx::query_scalar(history).fetch_one(&mut db).await?;
	assert_eq!(history, later);
	let versions: Vec<i32> = sqlx::query_scalar(
		"SELECT version FROM edda_galaxy.migration WHERE version>=62 ORDER BY version",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(versions, [62, 63, 64, 65, 66, 67]);
	// The same connection starts projecting, also from a replay.
	let report = ingest_eddn(&mut db, &outfitting, "replay").await?;
	assert_eq!((report.classification, report.applied), ("applied", 3));
	assert_eq!(rows(&mut db).await?.len(), 1);
	pg.stop().await?;
	Ok(())
}

/// A visit commits an address after the message read a position without one.
#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn a_concurrent_visit_keeps_its_system_address() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let list = json!(["a"]);
	ingest_eddn(
		&mut db,
		&message("outfitting/2", DAY_1, "Home", &list),
		"eddn",
	)
	.await?;
	let docked = json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0"},
		"message":{"event":"Docked","timestamp":DAY_2,"StarSystem":"Home","SystemAddress":7,
			"StarPos":[0,0,0],"MarketID":42,"StationName":"Port","StationType":"Outpost"}
	});
	let mut visit = db.begin().await?;
	ingest_eddn(&mut visit, &docked, "eddn").await?;

	let mut other = database.connect().await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut other)
		.await?;
	let later = message("outfitting/2", DAY_3, "Home", &list);
	let writer = tokio::spawn(async move { ingest_eddn(&mut other, &later, "eddn").await });
	let mut watch = database.connect().await?;
	tokio::time::timeout(std::time::Duration::from_secs(10), async {
		while !sqlx::query_scalar::<_, bool>("SELECT cardinality(pg_blocking_pids($1))>0")
			.bind(pid)
			.fetch_one(&mut watch)
			.await?
		{
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		anyhow::Ok(())
	})
	.await??;
	visit.commit().await?;
	writer.await??;

	let (data, provenance) = station(&mut watch).await?;
	assert_eq!(
		data["position"],
		json!({"system":"Home","systemAddress":"7"})
	);
	assert_eq!(provenance["position"][0], "2026-10-03T00:00:00.000000000Z");
	drop((db, watch));
	pg.stop().await?;
	Ok(())
}
