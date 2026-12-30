//! What an extract proves about a region, and who may read it.

mod common;

use anyhow::Result;
use common::{Extract, body};
use edd_catalog::{
	CoverageSphere, catalog_generation, configure_material_reader, coverage_for_region,
	load_extract, migrate,
	retention::{self, EvictionTier},
};
use edd_domain::{DetailTier, PositionLy, SystemId};
use edd_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::Connection;
use std::fs;
use std::time::Duration;

fn sphere(x: f64, radius_ly: f64) -> CoverageSphere {
	CoverageSphere {
		center_ly: PositionLy { x, y: 0.0, z: 0.0 },
		radius_ly,
	}
}

fn extract(address: u64, scope: CoverageSphere) -> Result<Extract> {
	let fixture = Extract::from_system(
		json!({
			"system_address": address.to_string(), "name": "Synthetic Spansh",
			"position_ly": scope.center_ly, "provider": "spansh",
			"bodies": [body(1, "Synthetic body", Value::Null, json!({"polonium": 1.25}))]
		}),
		&address.to_string(),
	)?;
	let path = fixture.0.join("manifest.json");
	let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
	manifest["source"] = json!("spansh");
	manifest["source_container"] = json!({"full_decoded_eof_checked": true});
	manifest["projection_families"] = json!(["system", "body"]);
	manifest["center_ly"] = json!(scope.center_ly);
	manifest["radius_ly"] = json!(scope.radius_ly);
	manifest["systems_scanned"] = json!(1);
	manifest["systems_located"] = json!(1);
	manifest["systems_unlocated"] = json!(0);
	fs::write(path, serde_json::to_vec(&manifest)?)?;
	Ok(fixture)
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL regional coverage proof"]
async fn retained_extracts_prove_one_sphere_and_requested_tier_until_eviction() -> Result<()> {
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	let left = extract(u64::MAX, sphere(-3.0, 2.0))?;
	let right = extract(1, sphere(3.0, 2.0))?;
	let artifact = load_extract(&mut db, &left.0).await?;
	load_extract(&mut db, &right.0).await?;

	let materials = DetailTier::BodyMaterials;
	let gap = coverage_for_region(&mut db, sphere(0.0, 1.25), materials).await?;
	assert_eq!(gap["status"], "partial");
	assert_eq!(gap["candidates_truncated"], false);
	assert!(gap["source_proof"].is_null());

	let request = sphere(-3.25, 0.5);
	let result = coverage_for_region(&mut db, request, materials).await?;
	assert_eq!(result["status"], "complete");
	assert_eq!(result["tier"], json!(materials));
	assert_eq!(
		result["scope"],
		json!({"kind":"sphere", "center_ly":request.center_ly, "radius_ly":request.radius_ly})
	);
	assert_eq!(
		result["catalog_generation"],
		catalog_generation(&mut db).await?
	);
	let manifest: Value = serde_json::from_slice(&fs::read(left.0.join("manifest.json"))?)?;
	assert_eq!(
		result["source_proof"],
		json!({
			"artifact_key": artifact.artifact_key, "provider":"spansh",
			"snapshot":manifest["source_sha256"], "normalizer_revision":2
		})
	);
	let details = coverage_for_region(&mut db, request, DetailTier::BodyDetails).await?;
	assert_eq!(details["status"], "partial");

	let generation = catalog_generation(&mut db).await?;
	let id: i64 = sqlx::query_scalar(
		"SELECT system_id FROM edda_catalog.system_source WHERE artifact_key=$1",
	)
	.bind(artifact.artifact_key)
	.fetch_one(&mut db)
	.await?;
	retention::replace_guards(&mut db, generation, 0, "test-policy-v1", 300, &[]).await?;
	let plan = retention::plan_eviction(
		&mut db,
		&[SystemId::new(id)?],
		EvictionTier::BodyMaterials,
		100,
		Duration::from_mins(1),
	)
	.await?;
	retention::execute_eviction(&mut db, plan.plan_id, generation).await?;
	let evicted = coverage_for_region(&mut db, request, materials).await?;
	assert_eq!(evicted["status"], "partial");
	assert!(evicted["source_proof"].is_null());
	assert!(evicted["catalog_generation"].as_i64() > Some(generation));
	assert_eq!(
		coverage_for_region(&mut db, request, DetailTier::SystemCoordinates).await?["status"],
		"complete"
	);

	// Seventeen radius-eligible sources trigger the lookahead without
	// covering the gap. A wider request filters all of them out.
	for address in 2..=16 {
		let outlying = extract(address, sphere(50.0, 2.0))?;
		load_extract(&mut db, &outlying.0).await?;
	}
	let truncated = coverage_for_region(&mut db, sphere(0.0, 1.25), materials).await?;
	assert_eq!(truncated["status"], "partial");
	assert_eq!(truncated["candidates_truncated"], true);
	assert_eq!(truncated["reason"], "source_sphere_candidate_limit_reached");

	let too_wide = coverage_for_region(&mut db, sphere(-3.0, 3.0), materials).await?;
	assert_eq!(too_wide["status"], "unknown");
	assert_eq!(
		too_wide["reason"],
		"no_retained_source_sphere_with_radius_margin"
	);
	assert_eq!(too_wide["candidates_truncated"], false);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL reader privilege proof"]
async fn reader_cannot_select_source_geometry_even_with_default_grants() -> Result<()> {
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	configure_material_reader(&mut db).await?;
	// Recreate just the new relation through the migration with both kinds
	// of default grants in effect. The defaults live only in this database.
	sqlx::raw_sql(
		"DROP TABLE edda_catalog.source_sphere;
		DELETE FROM edda_catalog.schema_migration WHERE version=42;
		ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO PUBLIC;
		ALTER DEFAULT PRIVILEGES IN SCHEMA edda_catalog GRANT SELECT ON TABLES TO edda_material_reader",
	)
	.execute(&mut db)
	.await?;
	migrate(&mut db).await?;

	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL ROLE edda_material_reader")
		.execute(&mut *tx)
		.await?;
	let err = sqlx::query("SELECT * FROM edda_catalog.source_sphere")
		.fetch_all(&mut *tx)
		.await
		.expect_err("restricted reader selected private geometry");
	assert_eq!(
		err.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("42501")
	);
	tx.rollback().await?;
	Ok(())
}
