//! Explicit, bounded prototype measurement; never accepts connection settings.
use anyhow::{Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Connection;
use std::time::{Duration, Instant};

#[tokio::test]
#[ignore = "explicit owned PostgreSQL prototype physical measurement; <=256 MiB fixture, 120 seconds"]
async fn candidate_contract_storage() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120), measure()).await??;
	Ok(())
}

#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn measure() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql(include_str!("contracts/measurement.sql"))
		.execute(&mut db)
		.await?;
	let compression: (String, String) = sqlx::query_as("SELECT attcompression::text,attstorage::text FROM pg_attribute WHERE attrelid='contract_measurement.market_observation'::regclass AND attname='payload'").fetch_one(&mut db).await?;
	ensure!(
		compression == ("l".into(), "x".into()),
		"LZ4/EXTENDED support audit failed"
	);
	for bad in ["00", "0001", "-1", "18446744073709551616"] {
		ensure!(
			sqlx::query_scalar::<_, String>("SELECT $1::text::contract_measurement.game_id::text")
				.bind(bad)
				.fetch_one(&mut db)
				.await
				.is_err(),
			"SQL accepted invalid identity {bad}"
		);
	}
	let max: String =
		sqlx::query_scalar("SELECT '18446744073709551615'::contract_measurement.game_id::text")
			.fetch_one(&mut db)
			.await?;
	ensure!(max == "18446744073709551615", "unsigned identity changed");
	let started = Instant::now();
	let mut source_bytes = 0usize;
	let start_lsn: String = sqlx::query_scalar("SELECT pg_current_wal_insert_lsn()::text")
		.fetch_one(&mut db)
		.await?;
	for n in 0..1000i64 {
		// 366 distinct synthetic commodity names and mixed zero/positive stocks.
		// Deliberately compressible shape; this is NOT a representative dump sample.
		let payload = json!({"commodities":(0..366).map(|i| json!({"symbol":format!("synthetic_{i}"),"stock":if i % 7 == 0 {0} else {n*100+i},"buy_price":1000+i,"sell_price":900+i})).collect::<Vec<_>>()});
		source_bytes += serde_json::to_vec(&payload)?.len();
		let address = (u64::MAX - u64::try_from(n).expect("bounded fixture value")).to_string();
		let market =
			(4_374_738_435_u64 + u64::try_from(n).expect("bounded fixture value")).to_string();
		let digest = format!("{n:064x}");
		let scope = if n % 2 == 0 {
			"public"
		} else {
			"private-synthetic"
		};
		let mut tx = db.begin().await?;
		sqlx::query("INSERT INTO contract_measurement.directory VALUES('live',$1,$2,$3,$4,$5)")
			.bind(&address)
			.bind(format!("Synthetic {n}"))
			.bind(f64::from(i32::try_from(n).expect("bounded fixture value")))
			.bind(2. * f64::from(i32::try_from(n).expect("bounded fixture value")))
			.bind(-3. * f64::from(i32::try_from(n).expect("bounded fixture value")))
			.execute(&mut *tx)
			.await?;
		sqlx::query("INSERT INTO contract_measurement.market_identity VALUES($1,'live',$2)")
			.bind(scope)
			.bind(&market)
			.execute(&mut *tx)
			.await?;
		sqlx::query("INSERT INTO contract_measurement.market_observation VALUES($1,'live',$2,$3,'2026-11-01T19:13:24Z',$4,$5)").bind(scope).bind(&market).bind(&digest).bind(&address).bind(&payload).execute(&mut *tx).await?;
		sqlx::query("INSERT INTO contract_measurement.market_support VALUES($1,'live',$2,$3,$3,$4)").bind(scope).bind(&market).bind(&digest).bind(json!({"source":"synthetic","schema":"measurement-v1","transformation":"draft","original_time":"2026-11-01T19:13:24Z"})).execute(&mut *tx).await?;
		sqlx::query("INSERT INTO contract_measurement.market_current VALUES($1,'live',$2,$3,'2026-11-01T19:13:24Z','payload','{\"complete_snapshot\":true}')").bind(scope).bind(&market).bind(&digest).execute(&mut *tx).await?;
		sqlx::query(
			"INSERT INTO contract_measurement.market_access VALUES($1,'live',$2,'2026-11-01T19:13:24Z')",
		)
		.bind(scope)
		.bind(&market)
		.execute(&mut *tx)
		.await?;
		// Ten replacement payloads remain in staging at each sample checkpoint.
		if n < 10 {
			sqlx::query("INSERT INTO contract_measurement.market_staging VALUES($1,'live',$2,$3)")
				.bind(scope)
				.bind(&market)
				.bind(&payload)
				.execute(&mut *tx)
				.await?;
		}
		tx.commit().await?;
		if (n + 1) % 100 == 0 {
			pg.assert_storage_bound()?;
		}
		if n == 99 || n == 999 {
			let relations: Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('relation',c.relname,'heap_bytes',pg_relation_size(c.oid),'toast_including_indexes_bytes',CASE WHEN c.reltoastrelid=0 THEN 0 ELSE pg_total_relation_size(c.reltoastrelid) END,'index_bytes',pg_indexes_size(c.oid),'total_bytes',pg_total_relation_size(c.oid)) FROM pg_class c JOIN pg_namespace ns ON ns.oid=c.relnamespace WHERE ns.nspname='contract_measurement' AND c.relkind='r' ORDER BY c.relname").fetch_all(&mut db).await?;
			let wal: i64 = sqlx::query_scalar(
				"SELECT pg_wal_lsn_diff(pg_current_wal_insert_lsn(),$1::pg_lsn)::bigint",
			)
			.bind(&start_lsn)
			.fetch_one(&mut db)
			.await?;
			let version: String = sqlx::query_scalar("SELECT version()")
				.fetch_one(&mut db)
				.await?;
			let indexes: Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('index',c.relname,'bytes',pg_relation_size(c.oid)) FROM pg_class c JOIN pg_namespace ns ON ns.oid=c.relnamespace WHERE ns.nspname='contract_measurement' AND c.relkind='i' ORDER BY c.relname").fetch_all(&mut db).await?;
			println!(
				"{}",
				json!({"prototype_schema_not_accepted":true,"synthetic_only":true,"records":n+1,"commodities_per_snapshot":366,"replacement_snapshots":10,"source_json_bytes":source_bytes,"seconds":started.elapsed().as_secs_f64(),"wal_generated_bytes":wal,"cluster_logical_file_bytes":pg.footprint_bytes()?,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?,"relations":relations,"indexes":indexes,"server_version":version,"toast_settings":{"compression":compression.0,"storage":compression.1},"excludes":["real distribution","all canonical detail tables","authorization/retention implementation","existing private latest/history files","production WAL retention and backup overlap"]})
			);
		}
	}
	let before: i64 =
		sqlx::query_scalar("SELECT pg_relation_size('contract_measurement.directory_xyz')")
			.fetch_one(&mut db)
			.await?;
	// Diagnose insertion-history amplification without discarding original sizes.
	// Only the self-owned fixture index is rebuilt.
	sqlx::raw_sql("REINDEX INDEX contract_measurement.directory_xyz")
		.execute(&mut db)
		.await?;
	let after: i64 =
		sqlx::query_scalar("SELECT pg_relation_size('contract_measurement.directory_xyz')")
			.fetch_one(&mut db)
			.await?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"prototype_schema_not_accepted":true,"synthetic_only":true,"stage":"fixture_directory_reindex","records":1000,"before_index_bytes":before,"after_index_bytes":after,"cluster_logical_file_bytes":pg.footprint_bytes()?,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?,"note":"Collinear insertion-history diagnostic only; neither result is a galaxy-scale estimate."})
	);
	// The owned database and cluster are disposed; no source or live SQL touched.
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
