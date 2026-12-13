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
	assert_eq!(
		c.check(now, 42, Some(OVERALL_CEILING_BYTES))?.total_bytes,
		42
	);
	c.overall_other_bytes = Some(240_000_000_000);
	assert!(c.check(now, 42, Some(OVERALL_CEILING_BYTES)).is_err());
	assert!(c.check(now, 42, Some(300_000_000_000)).is_ok());
	assert!(c.check(now, 42, None).is_ok());
	c = charges(now);
	c.backup_bytes = None;
	assert!(c.check(now, 42, Some(OVERALL_CEILING_BYTES)).is_err());
	c.backup_bytes = Some(MARKET_BUDGET_BYTES - MARKET_IN_FLIGHT_BYTES - 42);
	assert!(c.check(now, 42, Some(OVERALL_CEILING_BYTES)).is_ok());
	assert!(c.check(now, 43, Some(OVERALL_CEILING_BYTES)).is_err());
	c.backup_bytes = Some(0);
	c.valid_until = "2026-10-31T23:59:59Z".into();
	assert!(c.check(now, 0, Some(OVERALL_CEILING_BYTES)).is_err());
	c = charges(now);
	c.overall_other_bytes = None;
	assert!(c.check(now, 0, Some(OVERALL_CEILING_BYTES)).is_err());
	c = charges(now);
	c.free_bytes = None;
	assert!(c.check(now, 0, Some(OVERALL_CEILING_BYTES)).is_err());
	c = charges(now);
	c.staging_bytes = Some(u64::MAX);
	assert!(c.check(now, 42, Some(OVERALL_CEILING_BYTES)).is_err());
	assert_eq!(
		value_codec::decode_value(&value_codec::encode_value(&json!({"numeric":1e10}))?)?,
		json!({"numeric":1e10})
	);
	Ok(())
}

#[test]
fn market_value_codec_fails_closed_without_exposing_wrappers() -> Result<()> {
	for invalid in [
		json!({"encoding":"source-json-v2","value":"1"}),
		json!({"encoding":"source-json-v1","value":1}),
		json!({"encoding":"source-json-v1","value":"{"}),
		json!({"encoding":"source-json-v1","value":"1","extra":true}),
	] {
		assert!(value_codec::decode_value(&invalid).is_err());
	}
	let source = json!({"encoding":"source-json-v1","value":"source data, not a physical wrapper"});
	assert_eq!(
		value_codec::decode_value(&value_codec::encode_value(&source)?)?,
		source
	);
	let mut deep = Value::Null;
	for _ in 0..200 {
		deep = json!([deep]);
	}
	assert!(value_codec::encode_value(&deep).is_err());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit single owned synthetic PostgreSQL fixture; 256 MiB / 180 seconds"]
async fn market_lifecycle_postgres() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), proof()).await??;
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
	let mut fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/market-reconciliation.json"
	))?;
	let database_now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut db)
	.await?;
	let shift = DateTime::parse_from_rfc3339(&database_now)?
		- DateTime::parse_from_rfc3339(fixture["clock"].as_str().unwrap())?;
	for case in fixture["cases"].as_array_mut().unwrap() {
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
		let mut o = common::observation(&fixture, &fixture["cases"][0]["newer"])?;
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

	let (entry, evidence) = crate::tiered::spansh_directory(
		&json!({"id64":fixture["system_address"],"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":database_now}),
		World::Live,
		None,
	)?;
	crate::tiered::ingest_index(&mut db, &entry, &evidence).await?;
	let q = CommodityQuery {
		commodity: "gold".into(),
		center_ly: [0.0; 3],
		radius_ly: 100.0,
		limit: 10,
		min_stock: 1,
		max_age_seconds: None,
		include_carriers: true,
	};
	for case in fixture["cases"].as_array().unwrap() {
		sqlx::raw_sql(
			"TRUNCATE edda_market.identity CASCADE; UPDATE edda_market.control SET head_count=0",
		)
		.execute(&mut db)
		.await?;
		let old = common::observation(&fixture, &case["older"])?;
		let new = common::observation(&fixture, &case["newer"])?;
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
		assert_eq!(
			h.observations,
			[] as [edda_galaxy_contract::MarketObservation; 0]
		);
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
	let template = common::observation(&fixture, &fixture["cases"][0]["newer"])?;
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
		maintain(
			&mut db,
			&database_now,
			&c,
			u64::try_from(retained).expect("bounded fixture value") - 1
		)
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
	sqlx::raw_sql("CREATE ROLE fixture_market_backend_reader NOLOGIN; GRANT USAGE ON SCHEMA edda_market,edda_galaxy_v1 TO fixture_market_backend_reader; GRANT SELECT ON edda_market.current,edda_market.retained_history,edda_market.head,edda_market.control,edda_market.access,edda_market.position TO fixture_market_backend_reader; GRANT SELECT ON edda_galaxy_v1.system_index,edda_galaxy_v1.directory_evidence,edda_galaxy_v1.source_descriptor,edda_galaxy_v1.legacy_overlay TO fixture_market_backend_reader; GRANT EXECUTE ON FUNCTION edda_market.effective_now(),edda_market.age_cutoff() TO fixture_market_backend_reader; GRANT UPDATE(last_access) ON edda_market.access TO fixture_market_backend_reader; GRANT UPDATE(clock_high_water) ON edda_market.control TO fixture_market_backend_reader; CREATE SCHEMA synthetic_personal; CREATE TABLE synthetic_personal.commander(value text); SET ROLE fixture_market_backend_reader").execute(&mut db).await?;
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
	m2_proof(&mut db, &fixture, &c, &mut pg).await?;
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

fn timestamp(base: &str, seconds: i64) -> String {
	(DateTime::parse_from_rfc3339(base).unwrap() + TimeDelta::seconds(seconds))
		.to_rfc3339_opts(SecondsFormat::Nanos, true)
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn m2_proof(
	db: &mut PgConnection,
	fixture: &Value,
	c: &VerifiedCharges,
	pg: &mut IsolatedPostgres,
) -> Result<()> {
	sqlx::raw_sql(
		"TRUNCATE edda_market.identity CASCADE; UPDATE edda_market.control SET head_count=0",
	)
	.execute(&mut *db)
	.await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut *db)
		.await?;
	let numeric: Value = serde_json::from_str(
		r#"{"ordinary_decimal":0.000007,"exponent":1e+40,"precision":0.123456789012345678901234567890123456789,"nested":[-4.2e-81,{"encoding":"source-json-v1","value":9.998877665544332211e+19}]}"#,
	)?;
	let mut commodity = common::observation(fixture, &fixture["cases"][0]["newer"])?;
	commodity.snapshot.observed_at = Some(timestamp(&now, -3600));
	commodity
		.snapshot
		.value
		.extensions
		.insert("synthetic".into(), numeric.clone());
	commodity
		.snapshot
		.value
		.commodities
		.get_mut("gold")
		.unwrap()
		.extensions
		.insert("synthetic".into(), numeric.clone());
	let make_aux = |kind| AuxiliaryMarketObservation {
		key: commodity.key,
		location: commodity.location,
		kind,
		snapshot: Fact {
			value: numeric.clone(),
			observed_at: commodity.snapshot.observed_at.clone(),
			support: commodity.snapshot.support.clone(),
		},
	};
	let shipyard = make_aux(AuxiliaryMarketKind::Shipyard);
	let outfitting = make_aux(AuxiliaryMarketKind::Outfitting);
	let inputs = vec![
		CommerceObservation::Commodity(commodity.clone()),
		CommerceObservation::Auxiliary(shipyard.clone()),
		CommerceObservation::Auxiliary(outfitting.clone()),
	];
	let source = commodity
		.snapshot
		.support
		.iter()
		.next()
		.unwrap()
		.record_sha256
		.clone();
	let original = ReceiptClocks {
		captured_at: Some(timestamp(&now, -3500)),
		received_at: Some(timestamp(&now, -3400)),
	};
	let mut supplied = original.clone();
	supplied.captured_at = supplied.captured_at.map(|t| t.replace('Z', "+00:00"));
	let mut clocks = BTreeMap::from([(source.clone(), supplied)]);
	let r = ingest_with_receipts(db, &inputs, &now, c, Some(&clocks)).await?;
	assert!(
		r.dispositions
			.iter()
			.all(|d| *d == MarketDisposition::Applied)
	);
	// First database read is compared to source, before any replay can repair it.
	let first = history(db, commodity.key, 256).await?;
	assert_eq!(
		serde_json::to_string(&first.observations[0])?,
		serde_json::to_string(&commodity)?
	);
	assert_eq!(first.auxiliary.len(), 2);
	assert!(first.auxiliary.contains(&shipyard) && first.auxiliary.contains(&outfitting));
	for aux in &first.auxiliary {
		assert_eq!(
			serde_json::to_string(&aux.snapshot.value)?,
			serde_json::to_string(&numeric)?
		);
	}
	let q = CommodityQuery {
		commodity: "gold".into(),
		center_ly: [0.0; 3],
		radius_ly: 10.0,
		limit: 10,
		min_stock: 1,
		max_age_seconds: None,
		include_carriers: true,
	};
	let matches = query(db, World::Live, &q, c).await?;
	assert_eq!(matches.len(), 1);
	assert_eq!(
		matches[0].values,
		commodity.snapshot.value.commodities["gold"]
	);
	let physical: Value =
		sqlx::query_scalar("SELECT payload FROM edda_market.observation WHERE kind='commodity'")
			.fetch_one(&mut *db)
			.await?;
	assert_eq!(physical["commodities"]["gold"]["stock"], json!(9));
	assert_eq!(
		physical["extensions"]["synthetic"]["encoding"],
		"source-json-v1"
	);
	assert_eq!(
		serde_json::from_str::<Value>(
			physical["extensions"]["synthetic"]["value"]
				.as_str()
				.unwrap()
		)?,
		numeric
	);
	// Every kind has its own head, shares support semantics, and preserves clocks.
	let mut supported = inputs.clone();
	for input in &mut supported {
		let support = match input {
			CommerceObservation::Commodity(o) => &mut o.snapshot.support,
			CommerceObservation::Auxiliary(o) => &mut o.snapshot.support,
			CommerceObservation::Context(_) => unreachable!(),
		};
		let mut extra = support.iter().next().unwrap().clone();
		extra.source = "second-source".into();
		extra.record_sha256 = "b".repeat(64);
		support.insert(extra);
	}
	clocks.insert(
		source.clone(),
		ReceiptClocks {
			captured_at: Some(timestamp(&now, -3300)),
			received_at: Some(timestamp(&now, -3200)),
		},
	);
	let equivalent = ingest_with_receipts(db, &supported, &now, c, Some(&clocks)).await?;
	assert!(
		equivalent
			.dispositions
			.iter()
			.all(|d| *d == MarketDisposition::Equivalent)
	);
	ingest(db, &supported, &now, c).await?;
	let h = history(db, commodity.key, 256).await?;
	assert_eq!(h.observations[0].snapshot.support.len(), 2);
	assert!(h.auxiliary.iter().all(|o| o.snapshot.support.len() == 2));
	let stored:Vec<(String,Option<String>,Option<String>)>=sqlx::query_as("SELECT kind,captured_at::text,received_at::text FROM edda_market.receipt WHERE source_digest=decode($1,'hex') ORDER BY kind").bind(&source).fetch_all(&mut *db).await?;
	assert_eq!(stored.len(), 3);
	for (_, capture, received) in stored {
		assert_eq!(capture, original.captured_at);
		assert_eq!(received, original.received_at);
	}
	let missing:i64=sqlx::query_scalar("SELECT count(*) FROM edda_market.receipt WHERE source_digest=decode($1,'hex') AND captured_at IS NULL AND received_at IS NULL").bind("b".repeat(64)).fetch_one(&mut *db).await?;
	assert_eq!(missing, 3);
	// A later delivery may bring earlier original evidence, which is retained.
	clocks.insert(
		source.clone(),
		ReceiptClocks {
			captured_at: None,
			received_at: Some(timestamp(&now, -3450)),
		},
	);
	ingest_with_receipts(db, &inputs, &now, c, Some(&clocks)).await?;
	let earlier:Option<String>=sqlx::query_scalar("SELECT received_at::text FROM edda_market.receipt WHERE kind='shipyard' AND source_digest=decode($1,'hex')").bind(&source).fetch_one(&mut *db).await?;
	assert_eq!(earlier, Some(timestamp(&now, -3450)));
	let observation_count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.observation")
		.fetch_one(&mut *db)
		.await?;
	assert_eq!(observation_count, 3);
	// Same-instant auxiliary conflicts use the shared semantic-hash tie rule.
	let mut tied = outfitting.clone();
	tied.snapshot.value = json!({"alternate":numeric.clone()});
	let current_hash = semantic_hash(&(outfitting.location, &outfitting.snapshot.value))?;
	for i in 0..1000 {
		tied.snapshot.value = json!({"alternate":numeric.clone(),"tie":i});
		if semantic_hash(&(tied.location, &tied.snapshot.value))? < current_hash {
			break;
		}
	}
	let incoming_hash = semantic_hash(&(tied.location, &tied.snapshot.value))?;
	let current_hash = semantic_hash(&(outfitting.location, &outfitting.snapshot.value))?;
	let expected = if compare_observation_rank(
		outfitting.snapshot.observed_at.as_deref(),
		&current_hash,
		tied.snapshot.observed_at.as_deref(),
		&incoming_hash,
	)?
	.is_gt()
	{
		MarketDisposition::Applied
	} else {
		MarketDisposition::Older
	};
	assert_eq!(
		ingest(db, &[CommerceObservation::Auxiliary(tied.clone())], &now, c)
			.await?
			.dispositions[0],
		expected
	);
	assert_eq!(expected, MarketDisposition::Older);
	let before_clock = load_position(db, commodity.key).await?.unwrap().observed_at;
	assert_eq!(before_clock, commodity.snapshot.observed_at);
	// Empty auxiliary inventories are valid; null and absent payloads defer.
	let mut empty = shipyard.clone();
	empty.snapshot.observed_at = Some(timestamp(&now, -1800));
	empty.snapshot.value = json!([]);
	assert_eq!(
		ingest(
			db,
			&[CommerceObservation::Auxiliary(empty.clone())],
			&now,
			c
		)
		.await?
		.dispositions[0],
		MarketDisposition::Applied
	);
	let mut null = empty.clone();
	null.snapshot.value = Value::Null;
	assert!(
		ingest(db, &[CommerceObservation::Auxiliary(null)], &now, c)
			.await
			.is_err()
	);
	let mut absent = serde_json::to_value(&empty)?;
	absent["snapshot"].as_object_mut().unwrap().remove("value");
	assert!(serde_json::from_value::<AuxiliaryMarketObservation>(absent).is_err());
	for (time, expected) in [
		(None, MarketDisposition::UnknownTime),
		(Some(timestamp(&now, 1)), MarketDisposition::Future),
		(
			Some(timestamp(&now, -MARKET_MAX_AGE_SECONDS)),
			MarketDisposition::Expired,
		),
	] {
		let mut candidate = outfitting.clone();
		candidate.snapshot.observed_at = time;
		assert_eq!(
			ingest(db, &[CommerceObservation::Auxiliary(candidate)], &now, c)
				.await?
				.dispositions[0],
			expected
		);
	}
	// Overflowing an auxiliary support union is atomic.
	let mut overflow = outfitting.clone();
	for i in 0..255 {
		let mut witness = overflow.snapshot.support.iter().next().unwrap().clone();
		witness.source = format!("overflow-{i}");
		overflow.snapshot.support.insert(witness);
	}
	assert!(
		ingest(db, &[CommerceObservation::Auxiliary(overflow)], &now, c)
			.await
			.is_err()
	);
	assert_eq!(
		history(db, commodity.key, 256)
			.await?
			.auxiliary
			.iter()
			.find(|o| o.kind == AuxiliaryMarketKind::Outfitting)
			.unwrap()
			.snapshot
			.support
			.len(),
		2
	);
	// Market-unit LRU clears every retained kind and returns file selectors.
	let eviction = maintain(db, &now, c, 0).await?;
	assert_eq!(eviction.evicted_markets, 1);
	assert_eq!(eviction.cleanup.len(), 2);
	assert_eq!(eviction.cleanup[1].market, Some(commodity.key));
	assert!(eviction.payload_target_reached);
	let mut latest = inputs.clone();
	latest[1] = CommerceObservation::Auxiliary(empty);
	assert!(
		ingest(db, &latest, &now, c)
			.await?
			.dispositions
			.iter()
			.all(|d| *d == MarketDisposition::EvictedReplay)
	);
	let old = ingest(db, &inputs, &now, c).await?;
	assert_eq!(old.dispositions[1], MarketDisposition::Older);
	assert!(query(db, World::Live, &q, c).await?.is_empty());
	let h = history(db, commodity.key, 256).await?;
	assert!(h.observations.is_empty() && h.auxiliary.is_empty());
	assert_eq!(h.gaps.len(), 3);
	pg.assert_storage_bound()?;
	// Same market number in another world cannot inherit the evicted marker.
	sqlx::query(
		"INSERT INTO edda_galaxy_v1.system_index VALUES('legacy',$1,'Synthetic Legacy',0,0,0)",
	)
	.bind(commodity.location.address.to_string())
	.execute(&mut *db)
	.await?;
	let mut legacy = outfitting.clone();
	legacy.key.world = World::Legacy;
	legacy.location.world = World::Legacy;
	assert_eq!(
		ingest(
			db,
			&[CommerceObservation::Auxiliary(legacy.clone())],
			&now,
			c
		)
		.await?
		.dispositions[0],
		MarketDisposition::Applied
	);
	assert_eq!(history(db, legacy.key, 256).await?.auxiliary, vec![legacy]);
	// Count escaping overhead, for single snapshots and aggregate batches.
	let mut oversized = outfitting.clone();
	oversized.key.market_id = SystemAddress::new(999);
	oversized.snapshot.value = json!({"source":"\\".repeat(600_000)});
	let logical = CommerceObservation::Auxiliary(oversized.clone());
	assert!(encoded_bytes(&logical, MARKET_MAX_SNAPSHOT_BYTES).is_ok());
	assert!(encoded_bytes(&physical_input(&logical)?, MARKET_MAX_SNAPSHOT_BYTES).is_err());
	assert!(ingest(db, &[logical], &now, c).await.is_err());
	oversized.snapshot.value = json!({"source":"\\".repeat(250_000)});
	let one = CommerceObservation::Auxiliary(oversized);
	let batch = vec![one; 9];
	let logical_batch: usize = batch
		.iter()
		.map(|o| encoded_bytes(o, MARKET_MAX_SNAPSHOT_BYTES).unwrap())
		.sum();
	assert!(logical_batch < MARKET_MAX_BATCH_BYTES);
	assert!(ingest(db, &batch, &now, c).await.is_err());
	pg.assert_storage_bound()?;
	// Position Nov2, inventory Nov1: even after inventory's marker expires,
	// Nov1.5 inventory must remain hidden until the Nov2 position itself ages out.
	sqlx::raw_sql(
		"TRUNCATE edda_market.identity CASCADE; UPDATE edda_market.control SET head_count=0",
	)
	.execute(&mut *db)
	.await?;
	let day = 86400;
	let nov1 = timestamp(&now, -2 * day);
	let mut inventory = commodity.clone();
	inventory.snapshot.observed_at = Some(nov1.clone());
	ingest(
		db,
		&[CommerceObservation::Commodity(inventory.clone())],
		&now,
		c,
	)
	.await?;
	let position = MarketContext {
		key: inventory.key,
		name: None,
		station_type: None,
		carrier_docking_access: None,
		location: Some(Fact {
			value: inventory.location,
			observed_at: Some(timestamp(&nov1, day)),
			support: inventory.snapshot.support.clone(),
		}),
	};
	ingest(db, &[CommerceObservation::Context(position)], &now, c).await?;
	maintain(db, &now, c, 0).await?;
	// Exercise the stale-access cleanup branch independently of position age.
	sqlx::query("UPDATE edda_market.access SET last_access=$1")
		.bind(timestamp(&nov1, -day))
		.execute(&mut *db)
		.await?;
	let deadline = timestamp(&nov1, 30 * day);
	let expired = maintain(db, &deadline, c, 0).await?;
	assert_eq!(expired.expired_heads, 1);
	assert_eq!(expired.cleanup[0].observed_through, nov1);
	assert!(load_position(db, inventory.key).await?.is_some());
	inventory.snapshot.observed_at = Some(timestamp(&nov1, day / 2));
	assert_eq!(
		ingest(
			db,
			&[CommerceObservation::Commodity(inventory.clone())],
			&deadline,
			c
		)
		.await?
		.dispositions[0],
		MarketDisposition::Applied
	);
	assert!(query(db, World::Live, &q, c).await?.is_empty());
	assert!(
		load_head(db, inventory.key)
			.await?
			.unwrap()
			.payload
			.is_some()
	);
	// Own-age deadline plus stale access eventually permits bounded cleanup.
	let cleanup = timestamp(&nov1, 61 * day);
	maintain(db, &cleanup, c, 0).await?;
	assert!(load_position(db, inventory.key).await?.is_none());
	let identities: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.identity")
		.fetch_one(&mut *db)
		.await?;
	assert_eq!(identities, 0);
	pg.assert_storage_bound()?;
	println!(
		"M2 all_kinds_numeric_codec_receipts_position_guard=true cluster_allocated_bytes={} relation_bytes={}",
		pg.allocated_footprint_bytes()?,
		allocated_bytes(db).await?
	);
	Ok(())
}
