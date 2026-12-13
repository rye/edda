use anyhow::Result;
use edda_galaxy_contract::*;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Connection;
use std::time::Duration;
mod common;

#[tokio::test]
#[ignore = "explicit owned PostgreSQL single-market-view and restricted-role contract; 256 MiB/90 seconds"]
async fn single_market_view_and_grants() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(90), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("CREATE EXTENSION cube WITH SCHEMA public")
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(include_str!("common/legacy-projection.sql"))
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(include_str!("../sql/details.sql"))
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(include_str!("../sql/markets.sql"))
		.execute(&mut db)
		.await?;
	let mut f: Value = serde_json::from_str(include_str!("fixtures/market-reconciliation.json"))?;
	// The pure kernel uses literal Oct18/Nov1 dates. Here keep their exact
	// intervals while testing the production age views against the database clock.
	let database_now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut db)
	.await?;
	let offset = chrono::DateTime::parse_from_rfc3339(&database_now)?
		- chrono::DateTime::parse_from_rfc3339(f["clock"].as_str().unwrap())?;
	for case in f["cases"].as_array_mut().unwrap() {
		for key in ["older", "newer"] {
			let shifted =
				chrono::DateTime::parse_from_rfc3339(case[key]["at"].as_str().unwrap())? + offset;
			case[key]["at"] = json!(shifted.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true));
		}
	}
	f["clock"] = json!(database_now);
	let clock = MarketClock::new(f["clock"].as_str().unwrap())?;
	let cutoff = (chrono::DateTime::parse_from_rfc3339(&clock.high_water)?
		- chrono::TimeDelta::days(30))
	.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
	sqlx::query("INSERT INTO edda_market.control VALUES(true,1073741824,$1,0)")
		.bind(&clock.high_water)
		.execute(&mut db)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.system_index VALUES('live',$1,'Synthetic',0,0,0)")
		.bind(f["system_address"].as_str().unwrap())
		.execute(&mut db)
		.await?;
	for case in f["cases"].as_array().unwrap() {
		sqlx::raw_sql("TRUNCATE edda_market.identity CASCADE")
			.execute(&mut db)
			.await?;
		sqlx::raw_sql("UPDATE edda_market.control SET head_count=0")
			.execute(&mut db)
			.await?;
		let old = common::observation(&f, &case["older"])?;
		let new = common::observation(&f, &case["newer"])?;
		sqlx::query("INSERT INTO edda_market.identity VALUES('live',$1)")
			.bind(new.key.market_id.to_string())
			.execute(&mut db)
			.await?;
		for observation in [&old, &new] {
			let time = normalized_time(observation.snapshot.observed_at.as_deref())?.unwrap();
			let hash = observation.payload_digest()?;
			sqlx::query("INSERT INTO edda_market.observation VALUES('live',$1,'commodity',$2,decode($3,'hex'),$4,$5,$6,$7)")
				.bind(observation.key.market_id.to_string()).bind(time).bind(hash)
				.bind(observation.location.address.to_string())
				.bind(serde_json::to_value(&observation.snapshot.value)?).bind(i32::try_from(encoded_bytes(&observation.snapshot.value,MARKET_MAX_SNAPSHOT_BYTES)?).expect("bounded fixture value"))
				.bind(serde_json::to_value(&observation.snapshot.support)?).execute(&mut db).await?;
		}
		let time = normalized_time(new.snapshot.observed_at.as_deref())?.unwrap();
		let hash = new.payload_digest()?;
		sqlx::query("INSERT INTO edda_market.head(world,market_id,kind,observed_at,digest,payload_time,payload_digest) VALUES('live',$1,'commodity',$2,decode($3,'hex'),$2,decode($3,'hex'))")
			.bind(new.key.market_id.to_string()).bind(&time).bind(&hash).execute(&mut db).await?;
		sqlx::query(
			"INSERT INTO edda_market.position VALUES('live',$1,$2,$3,decode($4,'hex'),'[]')",
		)
		.bind(new.key.market_id.to_string())
		.bind(new.location.address.to_string())
		.bind(&time)
		.bind(&hash)
		.execute(&mut db)
		.await?;
		sqlx::query("INSERT INTO edda_market.access VALUES('live',$1,$2)")
			.bind(new.key.market_id.to_string())
			.bind(&time)
			.execute(&mut db)
			.await?;
		let stock: Option<Value> = sqlx::query_scalar(
			"SELECT payload->'commodities'->'gold'->'stock' FROM edda_market.current WHERE world='live'",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(json!(stock), case["expected_stock"]);
		let matches:i64=sqlx::query_scalar("SELECT count(*) FROM edda_market.current WHERE world='live' AND observed_at COLLATE \"C\">$1 COLLATE \"C\" AND observed_at COLLATE \"C\"<=$2 COLLATE \"C\" AND (payload->'commodities'->'gold'->>'stock')::numeric>=1")
			.bind(&cutoff).bind(&clock.high_water).fetch_one(&mut db).await?;
		assert_eq!(
			matches > 0,
			case["expected_positive_result"].as_bool().unwrap()
		);
		let history: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.observation")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(history, 2);
		// Display metadata is external to inventory identity/history. Changing or
		// omitting it cannot create a new snapshot, head rank or replay capability.
		let no_snapshot_name: i64 = sqlx::query_scalar("SELECT count(*) FROM information_schema.columns WHERE table_schema='edda_market' AND table_name='observation' AND column_name='station_name'")
			.fetch_one(&mut db).await?;
		assert_eq!(no_snapshot_name, 0);
		for name in [Some("Synthetic Port"), None, Some("Renamed Port")] {
			let context_name = name.map(|name| Fact {
				value: name.to_owned(),
				observed_at: Some(time.clone()),
				support: new.snapshot.support.clone(),
			});
			sqlx::query("INSERT INTO edda_market.station_context(world,market_id,name) VALUES('live',$1,$2) ON CONFLICT(world,market_id) DO UPDATE SET name=excluded.name")
				.bind(new.key.market_id.to_string()).bind(serde_json::to_value(&context_name)?).execute(&mut db).await?;
			let displayed: Option<String> =
				sqlx::query_scalar("SELECT station_name FROM edda_market.current")
					.fetch_one(&mut db)
					.await?;
			assert_eq!(displayed.as_deref(), name);
			let unchanged: String =
				sqlx::query_scalar("SELECT encode(digest,'hex') FROM edda_market.head")
					.fetch_one(&mut db)
					.await?;
			assert_eq!(unchanged, hash);
		}
		// The head's marker survives eviction; old positive history cannot serve as
		// current stock through the sole current view.
		sqlx::raw_sql("UPDATE edda_market.head SET payload_time=NULL,payload_digest=NULL")
			.execute(&mut db)
			.await?;
		let current: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.current")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(current, 0);
		sqlx::raw_sql(
			"UPDATE edda_market.station_context SET name=jsonb_build_object('value','Name after eviction')",
		)
		.execute(&mut db)
		.await?;
		let current: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.current")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(current, 0);
	}
	// A query role reads all market sources identically and can touch only the
	// approved bookkeeping columns. Non-market companion/commander data is denied.
	sqlx::raw_sql("CREATE ROLE fixture_market_query NOLOGIN; GRANT USAGE ON SCHEMA edda_market,edda_galaxy_v1 TO fixture_market_query; GRANT SELECT ON edda_market.current,edda_market.retained_history,edda_market.head,edda_market.position,edda_market.identity,edda_market.access,edda_market.station_context,edda_market.control TO fixture_market_query; GRANT EXECUTE ON FUNCTION edda_market.effective_now(),edda_market.age_cutoff() TO fixture_market_query; GRANT SELECT ON edda_galaxy_v1.system_index,edda_galaxy_v1.legacy_overlay TO fixture_market_query; GRANT UPDATE(last_access) ON edda_market.access TO fixture_market_query; GRANT UPDATE(clock_high_water) ON edda_market.control TO fixture_market_query; CREATE SCHEMA personal_fixture; CREATE TABLE personal_fixture.nonmarket_companion(value text); SET ROLE fixture_market_query").execute(&mut db).await?;
	assert!(
		sqlx::raw_sql("SELECT * FROM edda_market.current")
			.execute(&mut db)
			.await
			.is_ok()
	);
	assert!(
		sqlx::raw_sql("UPDATE edda_market.access SET last_access=last_access")
			.execute(&mut db)
			.await
			.is_ok()
	);
	assert!(
		sqlx::raw_sql("SELECT payload FROM edda_market.observation")
			.execute(&mut db)
			.await
			.is_err()
	);
	assert!(
		sqlx::raw_sql("UPDATE edda_market.control SET clock_high_water=clock_high_water")
			.execute(&mut db)
			.await
			.is_ok()
	);
	let history: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.retained_history")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(history, 2);
	let backwards = sqlx::query("UPDATE edda_market.control SET clock_high_water=$1")
		.bind(&cutoff)
		.execute(&mut db)
		.await
		.unwrap_err();
	assert_eq!(
		backwards
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("P0001")
	);
	assert!(
		sqlx::raw_sql("UPDATE edda_market.observation SET payload='{}'")
			.execute(&mut db)
			.await
			.is_err()
	);
	assert!(
		sqlx::raw_sql("UPDATE edda_market.access SET market_id=market_id")
			.execute(&mut db)
			.await
			.is_err()
	);
	assert!(
		sqlx::raw_sql("UPDATE edda_market.control SET head_count=0")
			.execute(&mut db)
			.await
			.is_err()
	);
	assert!(
		sqlx::raw_sql("SELECT * FROM personal_fixture.nonmarket_companion")
			.execute(&mut db)
			.await
			.is_err()
	);
	let leaked: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy_v1.legacy_overlay WHERE data ? 'market'",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(leaked, 0);
	assert!(
		sqlx::raw_sql("SELECT data FROM edda_galaxy.entity")
			.execute(&mut db)
			.await
			.is_err()
	);
	sqlx::raw_sql("RESET ROLE").execute(&mut db).await?;
	let last = normalized_time(f["cases"][2]["newer"]["at"].as_str())?.unwrap();
	let deadline = (chrono::DateTime::parse_from_rfc3339(&last)? + chrono::TimeDelta::days(30))
		.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
	sqlx::query("UPDATE edda_market.control SET clock_high_water=$1")
		.bind(deadline)
		.execute(&mut db)
		.await?;
	let expired: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.retained_history")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(expired, 0);
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"contract_proof":"single_market_view_and_grants","cases":f["cases"].as_array().unwrap().len(),"name_context_independent_of_head":true,"newer_zero_and_empty_hide_old_stock":true,"history_not_current_fallback":true,"bookkeeping_only_writes":true,"nonmarket_personal_data_denied":true,"cluster_logical_file_bytes":pg.footprint_bytes()?,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
