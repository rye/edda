use super::*;
use crate::{Credentials, Store};
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use edda_domain::CommanderId;
use edda_events::Hub;
use edda_galaxy_contract::*;
use edda_journal_protocol::{JournalBatch, JournalRecord, event_id};
use edda_test_support::IsolatedPostgres;
use sqlx::Connection;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

async fn call(router: &Router, body: Value, token: &str) -> anyhow::Result<(StatusCode, Value)> {
	let response = router
		.clone()
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header("authorization", format!("Bearer {token}"))
				.body(Body::from(serde_json::to_vec(&body)?))?,
		)
		.await?;
	let status = response.status();
	let bytes = to_bytes(response.into_body(), 65536).await?;
	let value = if bytes.is_empty() {
		Value::Null
	} else {
		serde_json::from_slice(&bytes)?
	};
	Ok((status, value))
}
#[tokio::test]
#[ignore = "explicit owned PostgreSQL in-process tiered HTTP proof; no Edda server; 256 MiB/120 seconds"]
async fn tiered_route_uses_one_commander_query_and_fresh_ledger() -> anyhow::Result<()> {
	tokio::time::timeout(Duration::from_secs(120), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn proof() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut owner = database.connect().await?;
	edda_galaxy::tiered::migrate_tiered(&mut owner).await?;
	sqlx::raw_sql(
		"REVOKE CREATE ON SCHEMA public FROM PUBLIC; CREATE ROLE fixture_http_query LOGIN; ALTER ROLE fixture_http_query SET temp_file_limit='64MB'",
	)
	.execute(&mut owner)
	.await?;
	edda_galaxy::tiered::grant_query_reader(&mut owner, "fixture_http_query").await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut owner)
		.await?;
	let until:String=sqlx::query_scalar("SELECT to_char(($1::text::timestamptz+interval '60 seconds') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'")
		.bind(&now).fetch_one(&mut owner).await?;
	let charges = edda_galaxy::tiered::markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: until,
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	for (id, name, x) in [(42, "Near", 3), (43, "Far", 30)] {
		let raw = json!({"id64":id,"name":name,"date":now,"coords":{"x":x,"y":0,"z":0},"stations":[{"id":id+100,"name":"Port","updateTime":now,"market":{"updateTime":now,"commodities":[{"name":"Gold","supply":50,"buyPrice":100,"sellPrice":90}]}}]});
		let input =
			edda_galaxy::tiered::spansh_record(&raw, serde_json::from_value(json!("live"))?, None)?;
		edda_galaxy::tiered::ingest_index(&mut owner, &input.directory, &input.directory_evidence)
			.await?;
		edda_galaxy::tiered::markets::ingest(&mut owner, &input.commerce, &now, &charges).await?;
	}
	let ledger = pg.root().join("market-ledger.json");
	std::fs::write(&ledger, serde_json::to_vec(&charges)?)?;
	let pool = pool_with_options(
		database.options().username("fixture_http_query"),
		Some(ledger.clone()),
		false,
	);
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(Store::open(
			pg.root().join("api"),
			"collector".into(),
		)?))
		.into(),
		read_slots: crate::store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)?,
		commander_id: CommanderId::new("synthetic")?,
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(0),
		shutdown,
	};
	let raw_line="{\"timestamp\":\"2026-11-01T00:00:00Z\",\"event\":\"Location\",\"StarPos\":[0,0,0],\"StarSystem\":\"Synthetic Commander\",\"SystemAddress\":9}\n".to_string();
	app.store.lock().unwrap().ingest(JournalBatch {
		schema_version: 1,
		collector_id: "collector".into(),
		stream_id: "stream".into(),
		batch_id: "synthetic-batch".into(),
		records: vec![JournalRecord {
			sequence: 1,
			event_id: event_id("file-a", 0, &raw_line),
			file_id: "file-a".into(),
			byte_offset: 0,
			raw_line,
		}],
	})?;
	let router = router_with_pool(app.clone(), Some(pool.clone()));
	let (status, value) = call(
		&router,
		json!({"commodity":"gold","limit":1}),
		"synthetic-reader-audience-token",
	)
	.await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(value["results"][0]["system_name"], "Near");
	assert_eq!(value["center_context"]["kind"], "last_confirmed_commander");
	assert_eq!(value["index_coverage"]["status"], "unknown");
	assert_eq!(value["index_coverage"]["unique_systems"], Value::Null);
	// Controlled receipt fixture, not evidence of a real dump traversal. The
	// dedicated source-engine proof separately verifies EOF and atomic publication.
	install_index_complete_detail_refused_receipt(&mut owner).await?;
	let (status, value) = call(
		&router,
		json!({"commodity":"Gold","center":[30,0,0],"limit":1}),
		"synthetic-reader-audience-token",
	)
	.await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(value["results"][0]["system_name"], "Far");
	assert_eq!(value["results"][0]["commodity"]["buyPrice"], 100);
	assert_eq!(value["index_coverage"]["status"], "complete_for_artifact");
	assert_eq!(value["index_coverage"]["committed_records"], 2);
	assert_eq!(value["detail_coverage"]["status"], "partial");
	assert_eq!(value["detail_coverage"]["committed_records"], 0);
	assert_eq!(value["coverage"], "partial");
	let (status, commander) = call(
		&router,
		json!({"commodity":"gold","limit":1}),
		"synthetic-reader-audience-token",
	)
	.await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(commander["index_coverage"], value["index_coverage"]);
	assert_eq!(commander["detail_coverage"], value["detail_coverage"]);
	assert_eq!(
		call(
			&router,
			json!({"commodity":"gold"}),
			"synthetic-collector-audience-token"
		)
		.await?
		.0,
		StatusCode::UNAUTHORIZED
	);
	// The inspector keeps its original scoped overlay-name domain and works
	// through the redacted view without a raw legacy market grant.
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES('live','system','7',$1,$2)")
		.bind(json!({"name":"Overlay Only","coords":[1,2,3]})).bind(json!({"v":[],"x":{}})).execute(&mut owner).await?;
	let events = vec![
		json!({"payload":{"systemName":"Overlay Only"},"envelope":{"header":{"gameversion":"4.2"}}}),
		json!({"payload":{"systemName":"Near"},"envelope":{"header":{"gameversion":"4.2"}}}),
	];
	let resolved = crate::dashboard::resolve_positions(Some(&pool), &events).await;
	assert_eq!(resolved.status, "available");
	assert_eq!(resolved.positions.get(&0), Some(&[1., 2., 3.]));
	assert!(!resolved.positions.contains_key(&1));
	// Reconcile zero stock before limiting; the farther current market wins.
	let current: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut owner)
		.await?;
	// Regenerate through the source adapter, preserving real observation clocks.
	let raw = json!({"id64":42,"name":"Near","date":current,"coords":{"x":3,"y":0,"z":0},"stations":[{"id":142,"name":"Port","updateTime":current,"market":{"updateTime":current,"commodities":[{"name":"Gold","supply":0}]}}]});
	let input =
		edda_galaxy::tiered::spansh_record(&raw, serde_json::from_value(json!("live"))?, None)?;
	edda_galaxy::tiered::markets::ingest(&mut owner, &input.commerce, &current, &charges).await?;
	let (status, value) = call(
		&router,
		json!({"commodity":"gold","limit":1}),
		"synthetic-reader-audience-token",
	)
	.await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(value["results"][0]["system_name"], "Far");
	let mut expired = charges.clone();
	expired.valid_until = expired.measured_at.clone();
	std::fs::write(&ledger, serde_json::to_vec(&expired)?)?;
	assert_eq!(
		call(
			&router,
			json!({"commodity":"gold"}),
			"synthetic-reader-audience-token"
		)
		.await?
		.0,
		StatusCode::SERVICE_UNAVAILABLE
	);
	std::fs::write(&ledger, serde_json::to_vec(&charges)?)?;
	assert_eq!(
		call(
			&router,
			json!({"commodity":"gold"}),
			"synthetic-reader-audience-token"
		)
		.await?
		.0,
		StatusCode::OK
	);
	let mut checked = pool.acquire().await?;
	std::fs::write(&ledger, vec![b' '; 65537])?;
	assert!(set_ledger(&mut checked, ledger.clone()).await.is_err());
	std::fs::write(&ledger, b"{}")?;
	assert!(set_ledger(&mut checked, ledger.clone()).await.is_err());
	drop(checked);
	// R11: new pool connections must refuse definer capabilities in unrelated
	// schemas too; the registered galaxy/market schema audit cannot see them.
	std::fs::write(&ledger, serde_json::to_vec(&charges)?)?;
	sqlx::raw_sql("CREATE SCHEMA reporting; GRANT USAGE ON SCHEMA reporting TO fixture_http_query; CREATE FUNCTION reporting.raw_markets() RETURNS SETOF jsonb LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog AS 'SELECT payload FROM edda_market.observation'")
		.execute(&mut owner).await?;
	let unsafe_pool = pool_with_options(
		database.options().username("fixture_http_query"),
		Some(ledger),
		false,
	);
	let unsafe_router = router_with_pool(app.clone(), Some(unsafe_pool.clone()));
	assert_eq!(
		call(
			&unsafe_router,
			json!({"commodity":"gold","center":[0,0,0]}),
			"synthetic-reader-audience-token"
		)
		.await?
		.0,
		StatusCode::SERVICE_UNAVAILABLE
	);
	unsafe_pool.close().await;
	drop(unsafe_router);
	sqlx::raw_sql("DROP FUNCTION reporting.raw_markets(); DROP SCHEMA reporting")
		.execute(&mut owner)
		.await?;
	pool.close().await;
	drop(router);
	drop(app);
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"tiered_http_query","commander_and_explicit_same_resolver":true,"zero_before_limit":true,"collector_unauthorized":true,"ledger_refresh_and_expiry":true,"external_schema_definer_pool_refused":true,"no_application_server_started":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	owner.close().await?;
	pg.stop().await?;
	Ok(())
}

async fn install_index_complete_detail_refused_receipt(
	db: &mut sqlx::PgConnection,
) -> anyhow::Result<()> {
	let binding = edda_galaxy::tiered::import_protocol::SourceRunBinding {
		source: ImportBinding {
			artifact_sha256: "cd".repeat(32),
			contract: VERSION.into(),
			contract_fingerprint: contract_fingerprint()?,
			parser: "strict-array-object-bytes-v2".into(),
			classifier: CLASSIFIER.into(),
			transformation: edda_galaxy::tiered::SPANSH_TRANSFORMATION.into(),
			world: World::Live,
			index_scope: Scope::DumpWide,
			detail_scope: Scope::Region18,
		},
		stage_contract: edda_galaxy::tiered::import_protocol::VERSION.into(),
		stage_fingerprint: edda_galaxy::tiered::import_protocol::fingerprint()?,
		parser_sha256: edda_galaxy::tiered::import_protocol::PARSER_SHA256.to_owned(),
		adapter_sha256: edda_galaxy::tiered::import_protocol::adapter_fingerprint()?,
		artifact_bytes: 100,
	};
	binding.validate()?;
	let accounting = Accounting {
		scanned_records: 2,
		selected_records: 2,
		index_committed_records: 2,
		unique_index_systems: 2,
		failed_deferred_records: 2,
		detail_failed_deferred_records: 2,
		parser_eof: true,
		decompressor_eof: true,
		..Default::default()
	};
	edda_galaxy::tiered::source_outcomes::validate_committed(&accounting)?;
	let progress = edda_galaxy::tiered::import_protocol::RunProgress {
		accounting,
		markets: edda_galaxy::tiered::import_protocol::MarketAccounting {
			applied: 2,
			..Default::default()
		},
	};
	let key = semantic_hash(&binding)?;
	let mut tx = db.begin().await?;
	sqlx::query(
		"INSERT INTO edda_galaxy_v1.import_run VALUES(decode($1,'hex'),$2,$3,2,true,true,false)",
	)
	.bind(&key)
	.bind(serde_json::to_value(binding)?)
	.bind(serde_json::to_value(progress)?)
	.execute(&mut *tx)
	.await?;
	for (ordinal, address) in [(1, 42), (2, 43)] {
		sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode($1,'hex'),$2,$3,decode(repeat('11',32),'hex'),NULL,'detail_rejected')")
			.bind(&key).bind(i64::from(ordinal)).bind(address.to_string()).execute(&mut *tx).await?;
	}
	tx.commit().await?;
	Ok(())
}
