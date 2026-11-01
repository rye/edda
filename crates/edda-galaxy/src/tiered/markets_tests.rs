use super::*;
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use std::time::Duration;

#[path = "../../../edda-galaxy-contract/tests/common/mod.rs"]
mod common;

fn charges(now: &str) -> VerifiedCharges {
	VerifiedCharges {
		measured_at: now.into(),
		valid_until: (DateTime::parse_from_rfc3339(now).unwrap() + TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	}
}
#[test]
fn admission_is_fail_closed_and_counts_reserve() -> Result<()> {
	let now = "2026-11-01T00:00:00.000000000Z";
	let mut c = charges(now);
	assert_eq!(c.check(now, 42)?.total_bytes, 42);
	c.backup_bytes = None;
	assert!(c.check(now, 42).is_err());
	c.backup_bytes = Some(MARKET_BUDGET_BYTES - MARKET_IN_FLIGHT_BYTES - 42);
	assert!(c.check(now, 42).is_ok());
	assert!(c.check(now, 43).is_err());
	c.backup_bytes = Some(0);
	c.valid_until = "2026-10-31T23:59:59Z".into();
	assert!(c.check(now, 0).is_err());
	c = charges(now);
	c.overall_other_bytes = None;
	assert!(c.check(now, 0).is_err());
	c = charges(now);
	c.free_bytes = None;
	assert!(c.check(now, 0).is_err());
	c = charges(now);
	c.staging_bytes = Some(u64::MAX);
	assert!(c.check(now, 42).is_err());
	assert!(safe_json(&json!({"numeric":1e10})).is_err());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit single owned synthetic PostgreSQL fixture; 256 MiB / 180 seconds"]
async fn market_lifecycle_postgres() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), proof()).await??;
	Ok(())
}
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("CREATE EXTENSION cube WITH SCHEMA public")
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(include_str!(
		"../../../edda-galaxy-contract/tests/common/legacy-projection.sql"
	))
	.execute(&mut db)
	.await?;
	sqlx::raw_sql(include_str!(
		"../../../edda-galaxy-contract/sql/details.sql"
	))
	.execute(&mut db)
	.await?;
	sqlx::raw_sql(include_str!(
		"../../../edda-galaxy-contract/sql/markets.sql"
	))
	.execute(&mut db)
	.await?;
	let mut f: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/market-reconciliation.json"
	))?;
	let database_now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut db)
	.await?;
	let shift = DateTime::parse_from_rfc3339(&database_now)?
		- DateTime::parse_from_rfc3339(f["clock"].as_str().unwrap())?;
	for case in f["cases"].as_array_mut().unwrap() {
		for k in ["older", "newer"] {
			case[k]["at"] = json!(
				(DateTime::parse_from_rfc3339(case[k]["at"].as_str().unwrap())? + shift)
					.to_rfc3339_opts(SecondsFormat::Nanos, true)
			);
		}
	}
	let c = charges(&database_now);
	// Future/unknown clocks defer without creating an empty or current head.
	for time in [None, Some("9999-01-01T00:00:00Z".into())] {
		let mut o = common::observation(&f, &f["cases"][0]["newer"])?;
		o.snapshot.observed_at = time.clone();
		let r = ingest(
			&mut db,
			&[CommerceObservation::Commodity(o)],
			&database_now,
			&c,
		)
		.await?;
		assert_eq!(
			r.dispositions[0],
			if time.is_none() {
				MarketDisposition::UnknownTime
			} else {
				MarketDisposition::Future
			}
		);
	}

	sqlx::query("INSERT INTO edda_galaxy_v1.system_index VALUES('live',$1,'Synthetic',0,0,0)")
		.bind(f["system_address"].as_str().unwrap())
		.execute(&mut db)
		.await?;
	let q = CommodityQuery {
		commodity: "gold".into(),
		center_ly: [0.0; 3],
		radius_ly: 100.0,
		limit: 10,
		min_stock: 1,
		max_age_seconds: None,
		include_carriers: true,
	};
	for case in f["cases"].as_array().unwrap() {
		sqlx::raw_sql(
			"TRUNCATE edda_market.identity CASCADE; UPDATE edda_market.control SET head_count=0",
		)
		.execute(&mut db)
		.await?;
		let old = common::observation(&f, &case["older"])?;
		let new = common::observation(&f, &case["newer"])?;
		for input in [&old, &new, &old, &new] {
			ingest(
				&mut db,
				&[CommerceObservation::Commodity(input.clone())],
				&database_now,
				&c,
			)
			.await?;
			pg.assert_storage_bound()?;
		}
		let hits = query(&mut db, World::Live, &q, &c).await?;
		assert_eq!(
			!hits.is_empty(),
			case["expected_positive_result"].as_bool().unwrap()
		);
		let h = history(&mut db, new.key, 256).await?;
		assert_eq!(h.observations.len(), 2);
		assert!(!h.complete);
		for name in [Some("First"), None, Some("Renamed")] {
			let ctx = MarketContext {
				key: new.key,
				name: name.map(|s| Fact {
					value: s.into(),
					observed_at: new.snapshot.observed_at.clone(),
					support: new.snapshot.support.clone(),
				}),
				station_type: None,
				carrier_docking_access: None,
				location: None,
			};
			ingest(
				&mut db,
				&[CommerceObservation::Context(ctx)],
				&database_now,
				&c,
			)
			.await?;
		}
		assert_eq!(history(&mut db, new.key, 256).await?.observations.len(), 2);
		let before = allocated_bytes(&mut db).await?;
		let m = maintain(&mut db, &database_now, &c, 0).await?;
		assert_eq!(m.evicted_markets, 1);
		assert!(query(&mut db, World::Live, &q, &c).await?.is_empty());
		let replay = ingest(
			&mut db,
			&[CommerceObservation::Commodity(new.clone())],
			&database_now,
			&c,
		)
		.await?;
		assert_eq!(replay.dispositions[0], MarketDisposition::EvictedReplay);
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(old)],
			&database_now,
			&c,
		)
		.await?;
		let h = history(&mut db, new.key, 256).await?;
		assert!(h.observations.is_empty());
		assert_eq!(h.gaps.len(), 1);
		assert!(
			allocated_bytes(&mut db).await? >= before,
			"deletion did not reclaim physical allocation"
		);
	}
	// Synthetic churn and exhaustive resolver oracle, with latest empty and zero
	// eliminating markets before distance/LIMIT. Deliberately use reverse order.
	sqlx::raw_sql(
		"TRUNCATE edda_market.identity CASCADE; UPDATE edda_market.control SET head_count=0",
	)
	.execute(&mut db)
	.await?;
	let template = common::observation(&f, &f["cases"][0]["newer"])?;
	let mut oracle = Vec::new();
	for id in (1..=40).rev() {
		let mut o = template.clone();
		o.key.market_id = SystemAddress::new(id);
		o.snapshot.value.commodities.get_mut("gold").unwrap().stock = Some(id % 3);
		if id % 5 == 0 {
			o.snapshot.value.commodities.clear();
		}
		if o.snapshot
			.value
			.commodities
			.get("gold")
			.and_then(|v| v.stock)
			.is_some_and(|v| v >= 1)
		{
			oracle.push(id.to_string());
		}
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(o)],
			&database_now,
			&c,
		)
		.await?;
		pg.assert_storage_bound()?;
	}
	oracle.sort();
	oracle.truncate(10);
	assert_eq!(
		query(&mut db, World::Live, &q, &c)
			.await?
			.iter()
			.map(|r| r.key.market_id.to_string())
			.collect::<Vec<_>>(),
		oracle
	);
	assert!(query(&mut db, World::Legacy, &q, &c).await?.is_empty());
	// A later position stamp invalidates otherwise positive inventory.
	let mut pos = template.clone();
	pos.key.market_id = SystemAddress::new(1);
	let later = (DateTime::parse_from_rfc3339(pos.snapshot.observed_at.as_ref().unwrap())?
		+ TimeDelta::seconds(1))
	.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let ctx = MarketContext {
		key: pos.key,
		name: None,
		station_type: None,
		carrier_docking_access: None,
		location: Some(Fact {
			value: pos.location,
			observed_at: Some(later),
			support: pos.snapshot.support.clone(),
		}),
	};
	ingest(
		&mut db,
		&[CommerceObservation::Context(ctx)],
		&database_now,
		&c,
	)
	.await?;
	assert!(
		query(&mut db, World::Live, &q, &c)
			.await?
			.iter()
			.all(|r| r.key.market_id.get() != 1)
	);

	// Equivalent witnesses union once; overflow is atomic and cannot silently truncate.
	let mut equal = history(&mut db, pos.key, 256).await?.observations[0].clone();
	let mut witness = equal.snapshot.support.iter().next().unwrap().clone();
	witness.source = "second-normalized-source".into();
	equal.snapshot.support.insert(witness.clone());
	ingest(
		&mut db,
		&[CommerceObservation::Commodity(equal.clone())],
		&database_now,
		&c,
	)
	.await?;
	assert_eq!(
		history(&mut db, equal.key, 256).await?.observations[0]
			.snapshot
			.support
			.len(),
		2
	);
	for i in 0..256 {
		let mut w = witness.clone();
		w.source = format!("synthetic-{i}");
		equal.snapshot.support.insert(w);
	}
	assert!(
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(equal)],
			&database_now,
			&c
		)
		.await
		.is_err()
	);
	assert_eq!(
		history(&mut db, pos.key, 256).await?.observations[0]
			.snapshot
			.support
			.len(),
		2
	);
	// SQL owns head-count enforcement. Exhaustion rejects a new head atomically.
	sqlx::raw_sql("UPDATE edda_market.control SET head_count=1000000")
		.execute(&mut db)
		.await?;
	let mut extra = pos.clone();
	extra.key.market_id = SystemAddress::new(100);
	assert!(
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(extra)],
			&database_now,
			&c
		)
		.await
		.is_err()
	);
	sqlx::raw_sql(
		"UPDATE edda_market.control SET head_count=(SELECT count(*) FROM edda_market.head)",
	)
	.execute(&mut db)
	.await?;
	// Earlier LRU is the whole market. The marker remains and no physical
	// reclamation is inferred from removing its history/receipt payloads.
	let victim: String=sqlx::query_scalar("SELECT market_id::text FROM edda_market.access ORDER BY last_access COLLATE \"C\",world,market_id LIMIT 1").fetch_one(&mut db).await?;
	let retained: i64 =
		sqlx::query_scalar("SELECT sum(canonical_bytes)::bigint FROM edda_market.observation")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(
		maintain(&mut db, &database_now, &c, retained as u64 - 1)
			.await?
			.evicted_markets,
		1
	);
	let payloads: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_market.observation WHERE market_id=$1")
			.bind(victim)
			.fetch_one(&mut db)
			.await?;
	assert_eq!(payloads, 0);
	// Only bookkeeping updates are granted to an owned fixture query role.
	sqlx::raw_sql("CREATE ROLE fixture_market_backend_reader NOLOGIN; GRANT USAGE ON SCHEMA edda_market,edda_galaxy_v1 TO fixture_market_backend_reader; GRANT SELECT ON edda_market.current,edda_market.retained_history,edda_market.head,edda_market.control,edda_market.access TO fixture_market_backend_reader; GRANT SELECT ON edda_galaxy_v1.system_index TO fixture_market_backend_reader; GRANT EXECUTE ON FUNCTION edda_market.effective_now(),edda_market.age_cutoff() TO fixture_market_backend_reader; GRANT UPDATE(last_access) ON edda_market.access TO fixture_market_backend_reader; GRANT UPDATE(clock_high_water) ON edda_market.control TO fixture_market_backend_reader; CREATE SCHEMA synthetic_personal; CREATE TABLE synthetic_personal.commander(value text); SET ROLE fixture_market_backend_reader").execute(&mut db).await?;
	query(&mut db, World::Live, &q, &c).await?;
	for denied in [
		"SELECT payload FROM edda_market.observation",
		"UPDATE edda_market.control SET head_count=0",
		"UPDATE edda_market.access SET market_id=market_id",
		"SELECT * FROM synthetic_personal.commander",
	] {
		assert!(
			sqlx::raw_sql(denied).execute(&mut db).await.is_err(),
			"{denied}"
		);
	}
	sqlx::raw_sql("RESET ROLE").execute(&mut db).await?;
	// Refusal rolls back logical work; allocated pages are still charged.
	let mut bad = c.clone();
	bad.latest_history_bytes = Some(MARKET_BUDGET_BYTES);
	assert!(
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(template.clone())],
			&database_now,
			&bad
		)
		.await
		.is_err()
	);

	// Postcheck failure rolls back logical admission while keeping allocated
	// pages charged. Incompressible synthetic source strings force TOAST growth.
	let before = allocated_bytes(&mut db).await?;
	let mut tight = c.clone();
	tight.backup_bytes = Some(MARKET_BUDGET_BYTES - MARKET_IN_FLIGHT_BYTES - before);
	let mut large = template.clone();
	large.key.market_id = SystemAddress::new(101);
	let mut noise = String::new();
	for i in 0..8192 {
		noise.push_str(&semantic_hash(&i)?);
	}
	large
		.snapshot
		.value
		.extensions
		.insert("synthetic".into(), Value::String(noise));
	assert!(
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(large)],
			&database_now,
			&tight
		)
		.await
		.is_err()
	);
	let logical: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_market.identity WHERE market_id='101'")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(logical, 0);
	let after = allocated_bytes(&mut db).await?;
	assert!(
		after > before,
		"rollback left allocated blocks that must still be charged"
	);
	println!("postcheck before_relation_bytes={before} after_rollback_relation_bytes={after}");
	pg.assert_storage_bound()?;
	// Exact deadline clears markers; rollback of caller clock cannot resurrect.
	let deadline = (DateTime::parse_from_rfc3339(template.snapshot.observed_at.as_ref().unwrap())?
		+ TimeDelta::days(30))
	.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let m = maintain(&mut db, &deadline, &c, 0).await?;
	assert_eq!(m.expired_heads, 40);
	assert_eq!(
		ingest(
			&mut db,
			&[CommerceObservation::Commodity(template)],
			&database_now,
			&c
		)
		.await?
		.dispositions[0],
		MarketDisposition::Expired
	);
	let count: i64 = sqlx::query_scalar("SELECT head_count FROM edda_market.control")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(count, 0);
	pg.assert_storage_bound()?;
	println!(
		"market fixture allocated_cluster_bytes={} relation_bytes={}",
		pg.allocated_footprint_bytes()?,
		allocated_bytes(&mut db).await?
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
