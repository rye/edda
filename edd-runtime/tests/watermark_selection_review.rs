//! Lost-ack retry semantics after ordinary resource observation; owned fixture only.
#![cfg(unix)]
#[path = "../../edd-cache/tests/support/mod.rs"]
mod cache_support;
#[path = "../../edd-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edd-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edd_cache::{WatermarkSelection, select_watermark_plan};
use edd_catalog::retention::EvictionTier;
use edd_domain::{CoarseInterest, CommanderId, PositionLy};
use edd_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::{Connection, PgConnection};

#[tokio::test]
#[ignore = "owned restricted-cache completed selector retry after fresh resource observation returns stored outcome without mutation"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn completed_selector_retry_survives_normal_resource_refresh() -> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut admin = database.connect().await?;
	edd_runtime::migrate(&mut admin).await?;
	let roles = edd_runtime::RoleSet::with_prefix(database.name());
	edd_runtime::configure_roles(&mut admin, &roles).await?;
	let resource = resources::ResourceFixture::install(&mut admin).await?;
	let mut policy = cache_support::policy();
	policy.allow_eviction = true;
	edd_cache::configure(&mut admin, &policy, None).await?;
	let mut systems = Vec::new();
	for (address, x) in [(1, 0.0), (2, 1000.0)] {
		let mut body = common::body(1, "Public retry fixture", json!([]), json!({"polonium":1}));
		body["observed_at"] = json!("2000-01-01T00:00:00Z");
		systems.push(json!({"system_address":address.to_string(),"name":format!("Public retry {address}"),
            "provider":"edsm","position_ly":{"x":x,"y":0,"z":0},"observed_at":"2000-01-01T00:00:00Z","bodies":[body]}));
	}
	let source = common::Extract::from_systems(&systems, "watermark-idempotency-review")?;
	edd_catalog::load_extract(&mut admin, &source.0).await?;
	let now: String = sqlx::query_scalar(
		"SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
	)
	.fetch_one(&mut admin)
	.await?;
	edd_cache::update_interest(
		&mut admin,
		&CoarseInterest {
			schema_version: 1,
			commander_id: CommanderId::new("synthetic")?,
			source_generation: "a".repeat(64),
			source_revision: 1,
			confirmed_position: Some(PositionLy {
				x: 0.0,
				y: 0.0,
				z: 0.0,
			}),
			observed_at: Some(now),
			received_at_unix: None,
			transport_gap: false,
		},
	)
	.await?;
	let mut pressure = resource.policy.clone();
	pressure.max_database_bytes = 1_048_576;
	edd_ingestion::configure_resource_policy(&mut admin, &pressure).await?;
	ensure!(
		edd_ingestion::observe_resources(&mut admin)
			.await?
			.pressure_latched
			.known()
			== Some(&true)
	);
	let login = format!("{}_retry_cache", database.name());
	edd_runtime::authorize_login(&mut admin, &login, edd_runtime::ServiceCapability::Cache).await?;
	let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
	edd_runtime::verify_cache_service(&mut cache).await?;
	let selected = select_watermark_plan(
		&mut cache,
		EvictionTier::BodyMaterials,
		&WatermarkSelection {
			after_system_id: 0,
			max_examined_systems: 10,
			max_selected_systems: 1,
			max_selected_rows: 100,
			max_probe_rows: 100,
			max_logical_tuple_bytes: 1_048_576,
			minimum_source_age_seconds: 86400,
		},
	)
	.await?;
	ensure!(selected["status"] == "planned");
	let id = selected["plan"]["plan_id"]
		.as_str()
		.context("missing plan")?;
	let generation = selected["plan"]["catalog_generation"]
		.as_i64()
		.context("missing generation")?;
	ensure!(
		sqlx::query("SELECT edda_retention.completed_eviction($1::text::uuid,$2)")
			.bind(id)
			.bind(generation)
			.fetch_all(&mut cache)
			.await
			.is_err(),
		"cache runtime received direct completed-receipt table capability"
	);
	let first = edd_cache::execute_eviction(&mut cache, id, generation).await?;
	ensure!(first["already_complete"] == false && first["affected_rows"].as_i64().unwrap() > 0);
	let after_generation = edd_catalog::catalog_generation(&mut admin).await?;
	let remaining: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_material_observation")
			.fetch_one(&mut admin)
			.await?;
	// Normal maintenance can race a lost response. It must not hide the stored
	// result of a completed immutable operation behind obsolete admission proof.
	edd_ingestion::observe_resources(&mut admin).await?;
	let retry = edd_cache::execute_eviction(&mut cache, id, generation)
		.await
		.context("completed selector outcome became unavailable after ordinary resource refresh")?;
	ensure!(
		retry["already_complete"] == true
			&& retry["affected_rows"] == first["affected_rows"]
			&& retry["catalog_generation"] == first["catalog_generation"]
	);
	ensure!(
		edd_cache::execute_eviction(&mut cache, id, generation + 1)
			.await
			.is_err()
	);
	let unfinished = select_watermark_plan(
		&mut cache,
		EvictionTier::BodyDetails,
		&WatermarkSelection {
			after_system_id: 0,
			max_examined_systems: 10,
			max_selected_systems: 1,
			max_selected_rows: 100,
			max_probe_rows: 100,
			max_logical_tuple_bytes: 1_048_576,
			minimum_source_age_seconds: 86400,
		},
	)
	.await?;
	ensure!(unfinished["status"] == "planned");
	edd_ingestion::observe_resources(&mut admin).await?;
	let error = edd_cache::execute_eviction(
		&mut cache,
		unfinished["plan"]["plan_id"].as_str().unwrap(),
		unfinished["plan"]["catalog_generation"].as_i64().unwrap(),
	)
	.await
	.err()
	.context("completion receipt fast path bypassed frozen resources for an unexecuted plan")?;
	ensure!(
		error
			.to_string()
			.contains("frozen watermark resource evidence changed/stale")
	);
	ensure!(
		edd_cache::execute_eviction(&mut cache, id, generation).await?["already_complete"] == true
	);
	ensure!(
		edd_catalog::catalog_generation(&mut admin).await? == after_generation
			&& sqlx::query_scalar::<_, i64>(
				"SELECT count(*) FROM edda_catalog.body_material_observation"
			)
			.fetch_one(&mut admin)
			.await?
				== remaining
	);
	cluster.assert_storage_bound()?;
	Ok(())
}
