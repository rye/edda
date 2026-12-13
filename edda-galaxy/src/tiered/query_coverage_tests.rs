//! Request-level snapshot/exclusion proofs; synthetic receipt control, not a dump.
use super::*;
use crate::test_footprint as footprint;
use crate::tiered::{self, import_protocol as ip};
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use std::time::Duration;

fn input(now: &str, ordinal: u64) -> Result<CanonicalInput> {
	let time = (DateTime::parse_from_rfc3339(now)?
		- TimeDelta::seconds(400 - i64::try_from(ordinal).expect("bounded fixture value") * 100))
	.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let mut raw = json!({"id64":1,"name":"Synthetic","date":time,"coords":{"x":(ordinal-1)*5,"y":0,"z":0},"bodies":[],"population":ordinal});
	if ordinal == 1 {
		raw["stations"] = json!([{"id":101,"name":"Port","market":{"updateTime":time,"commodities":[{"name":"gold","supply":5}]}}]);
	}
	tiered::spansh_record(&raw, World::Live, None)
}
fn binding() -> Result<ip::SourceRunBinding> {
	Ok(ip::SourceRunBinding {
		source: ImportBinding {
			artifact_sha256: "ab".repeat(32),
			contract: VERSION.into(),
			contract_fingerprint: contract_fingerprint()?,
			parser: "strict-array-object-bytes-v2".into(),
			classifier: CLASSIFIER.into(),
			transformation: tiered::SPANSH_TRANSFORMATION.into(),
			world: World::Live,
			index_scope: Scope::DumpWide,
			detail_scope: Scope::Region18,
		},
		stage_contract: ip::VERSION.into(),
		stage_fingerprint: ip::fingerprint()?,
		parser_sha256: tiered::coverage::parser_sha256(),
		adapter_sha256: ip::adapter_fingerprint()?,
		artifact_bytes: 100,
	})
}
async fn publish(
	db: &mut PgConnection,
	input: &CanonicalInput,
	binding: &ip::SourceRunBinding,
	n: u64,
	now: &str,
	charges: &VerifiedCharges,
) -> Result<()> {
	let mut tx = db.begin().await?;
	ingest_tx(&mut tx, &[], now, charges, None).await?;
	let reports =
		tiered::ingest_source_batch_tx(&mut tx, &[tiered::SourceWrite::Details(input)]).await?;
	for observation in &reports[0].pending_commerce {
		ingest_tx(
			&mut tx,
			std::slice::from_ref(observation),
			now,
			charges,
			None,
		)
		.await?;
	}
	let accounting = Accounting {
		scanned_records: n,
		selected_records: n,
		duplicate_records: n - 1,
		index_committed_records: n,
		details_committed_records: n,
		unique_index_systems: 1,
		unique_detail_systems: 1,
		parser_eof: n == 3,
		decompressor_eof: n == 3,
		..Default::default()
	};
	tiered::source_outcomes::validate_committed(&accounting)?;
	let complete = accounting.completed()?;
	let progress = ip::RunProgress {
		accounting,
		markets: ip::MarketAccounting {
			applied: 1,
			..Default::default()
		},
	};
	sqlx::query("INSERT INTO edda_galaxy_v1.import_run VALUES(decode($1,'hex'),$2,$3,$4,$5,$5,$5) ON CONFLICT(binding_hash) DO UPDATE SET progress=EXCLUDED.progress,last_ordinal=EXCLUDED.last_ordinal,parser_eof=EXCLUDED.parser_eof,decompressor_eof=EXCLUDED.decompressor_eof,complete=EXCLUDED.complete")
		.bind(semantic_hash(binding)?).bind(serde_json::to_value(binding)?).bind(serde_json::to_value(progress)?).bind(i64::try_from(n).expect("bounded fixture value")).bind(complete).execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(())
}
async fn wait_market(db: &mut PgConnection, pid: i32) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(5),async {
		loop {
			let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks WHERE pid=$1 AND locktype='advisory' AND objsubid=1 AND ((classid::bigint<<32)|objid::bigint)=$2 AND NOT granted)")
				.bind(pid).bind(MARKET_ADVISORY_LOCK).fetch_one(&mut *db).await?;
			if waiting {return Ok::<_,anyhow::Error>(());}
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	}).await??;
	Ok(())
}
#[tokio::test]
#[ignore = "exact request coverage proof; 3 synthetic records; one owned PG <=256 MiB/180 seconds"]
async fn source_publication_preserves_system_and_commodity_coverage_snapshots() -> Result<()> {
	Box::pin(tokio::time::timeout(Duration::from_secs(180),async {
		let mut pg=IsolatedPostgres::start().await?;
		let monitor=footprint::Monitor::start(pg.root().into(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=proof(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
		println!("{}",json!({"proof":"request_coverage_snapshot","cluster":monitor.summary()}));
		drop(monitor);pg.stop().await?;result
	})).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof(pg: &IsolatedPostgres) -> Result<()> {
	let database = pg.create_database().await?;
	let mut owner = database.connect().await?;
	tiered::migrate_tiered(&mut owner).await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut owner)
		.await?;
	let charges = VerifiedCharges {
		measured_at: now.clone(),
		valid_until: (DateTime::parse_from_rfc3339(&now)? + TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024 + pg.allocated_footprint_bytes()?),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	let binding = binding()?;
	publish(&mut owner, &input(&now, 1)?, &binding, 1, &now, &charges).await?;
	sqlx::raw_sql("CREATE ROLE fixture_snapshot_query LOGIN")
		.execute(&mut owner)
		.await?;
	tiered::grant_query_reader(&mut owner, "fixture_snapshot_query").await?;
	let mut reader =
		PgConnection::connect_with(&database.options().username("fixture_snapshot_query")).await?;
	let key = SystemKey {
		world: World::Live,
		address: SystemAddress::new(1),
	};
	let next = input(&now, 2)?;
	let old = tiered::read::read_boundary(
		&mut reader,
		key,
		publish(&mut owner, &next, &binding, 2, &now, &charges),
	)
	.await?
	.context("old system absent")?;
	ensure!(
		old.position_ly.as_ref().unwrap().value.x == 0.
			&& old
				.details
				.as_ref()
				.unwrap()
				.metadata
				.population
				.as_ref()
				.unwrap()
				.value
				== 1
			&& old.index_coverage.committed_records == 1,
		"system lookup mixed old details with new receipt"
	);
	let fresh = tiered::read(&mut reader, key)
		.await?
		.context("fresh system absent")?;
	ensure!(
		fresh.position_ly.as_ref().unwrap().value.x.to_bits() == (5.0_f64).to_bits()
			&& fresh.index_coverage.committed_records == 2,
		"fresh system did not observe atomic publication"
	);
	let q = CommodityQuery {
		commodity: "gold".into(),
		center_ly: [0.; 3],
		radius_ly: 100.,
		limit: 1,
		min_stock: 1,
		side: edda_domain::query::CommoditySide::Buy,
		min_demand: 1,
		quantity: None,
		max_age_seconds: None,
		include_carriers: true,
		min_pad: None,
		allow_inferred_pads: false,
		max_arrival_ls: None,
	};
	let mut writer = database.connect().await?;
	sqlx::query("SET lock_timeout=0")
		.execute(&mut writer)
		.await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut writer)
		.await?;
	let third = input(&now, 3)?;
	let writer_binding = binding.clone();
	let writer_charges = charges.clone();
	let writer_now = now.clone();
	Box::pin(tokio::task::LocalSet::new().run_until(async {
		let mut actor = None;
		let boundary = async {
			actor = Some(tokio::task::spawn_local(async move {
				publish(
					&mut writer,
					&third,
					&writer_binding,
					3,
					&writer_now,
					&writer_charges,
				)
				.await
			}));
			wait_market(&mut owner, pid).await
		};
		let old = query_page_boundary(&mut reader, World::Live, &q, &charges, boundary).await?;
		ensure!(
			old.matches.len() == 1
				&& old.matches[0].distance_ly.to_bits() == (5.0_f64).to_bits()
				&& old.index_coverage.committed_records == 2
				&& old.index_coverage.status == CoverageStatus::Partial,
			"commodity request mixed source publication"
		);
		actor.context("writer not started")?.await??;
		let fresh = query_page(&mut reader, World::Live, &q, &charges).await?;
		ensure!(
			fresh.matches.len() == 1
				&& fresh.matches[0].distance_ly.to_bits() == (10.0_f64).to_bits()
				&& fresh.index_coverage.committed_records == 3
				&& fresh.index_coverage.status == CoverageStatus::CompleteForArtifact
				&& fresh.detail_coverage.status == CoverageStatus::CompleteForArtifact,
			"fresh commodity request lost data/coverage publication"
		);
		Ok::<_, anyhow::Error>(())
	}))
	.await?;
	reader.close().await?;
	owner.close().await?;
	Ok(())
}
