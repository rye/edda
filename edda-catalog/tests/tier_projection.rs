mod common;
#[path = "common/tier.rs"]
mod tier;
use anyhow::{Context, Result, ensure};
use edda_catalog::{
	import::DetailTier,
	load_extract,
	read::{SystemSelector, read_body},
	retention::{
		EvictionTier, execute_eviction, plan_eviction, protection_revision, replace_guards,
	},
};
use edda_domain::{GameBodyId, PositionLy, SystemAddress, SystemId};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use tier::{edit_body, extract, load_tier, preflight_first_wins, sql_winner};

const CONFLICT_SYSTEM: SystemSelector = SystemSelector::Address {
	system_address: SystemAddress::new(42),
};
// With no paired coordinate digest, snapshot keys are these label hashes
// followed by a colon. The first sorts higher (ea10… > 7d75…).
const FIRST_SNAPSHOT: &str = "conflicting-body-a";
const SECOND_SNAPSHOT: &str = "conflicting-body-b-4";

fn conflicting_extracts(first_time_missing: bool) -> Result<[common::Extract; 2]> {
	let make_extract = |label, polonium, time_missing| {
		let mut body = common::body(
			1,
			"Synthetic Public 1",
			json!([]),
			json!({"polonium": polonium}),
		);
		if time_missing {
			body["observed_at"] = Value::Null;
		}
		common::Extract::for_system(
			42,
			"Synthetic Public",
			PositionLy {
				x: 0.0,
				y: 0.0,
				z: 0.0,
			},
			json!([body]),
			label,
		)
	};
	Ok([
		make_extract(FIRST_SNAPSHOT, 0.5, first_time_missing)?,
		make_extract(SECOND_SNAPSHOT, 9.0, false)?,
	])
}

async fn check_conflict_readback(
	first_time_missing: bool,
	winner: usize,
	winner_label: &str,
	winner_percent: f64,
) -> Result<()> {
	let extracts = conflicting_extracts(first_time_missing)?;
	let mut previous_evidence = None;
	for order in [[0, 1], [1, 0]] {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_catalog::migrate(&mut db).await?;
		let mut artifacts = [String::new(), String::new()];
		for index in order {
			let receipt = load_extract(&mut db, &extracts[index].0).await?;
			receipt["artifact_key"]
				.as_str()
				.context("missing artifact key")?
				.clone_into(&mut artifacts[index]);
		}
		if !first_time_missing {
			assert!(
				artifacts[0] < artifacts[1],
				"fixture must distinguish descending snapshot and artifact order"
			);
		}
		let result = read_body(&mut db, &CONFLICT_SYSTEM, GameBodyId(1)).await?;
		let body = &result["body"];
		assert_eq!(body["material_status"], "complete", "load order {order:?}");
		assert_eq!(
			body["materials"],
			json!([{"key": "polonium", "percent": winner_percent, "grade": 4}]),
			"load order {order:?}"
		);
		assert_eq!(
			body["evidence"],
			json!({
				"artifact_key": artifacts[winner],
				"source_sha256": format!("{:x}", Sha256::digest(winner_label.as_bytes())),
				"provider": "edsm",
				"observed_at": "2026-01-01 00:00:00+00",
				"normalizer_revision": 2,
				"reconciliation_version": "whole-observation-v3",
			}),
			"load order {order:?}"
		);
		assert_eq!(body["conflicts"]["retained_observations"], 2);
		assert_eq!(body["conflicts"]["material_values_differ"], true);
		if let Some(previous) = previous_evidence.replace(body["evidence"].clone()) {
			assert_eq!(
				body["evidence"], previous,
				"evidence changed with load order"
			);
		}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL conflict readback for equal source times in both import orders"]
async fn equal_body_observation_times_break_ties_by_snapshot_key() -> Result<()> {
	check_conflict_readback(false, 0, FIRST_SNAPSHOT, 0.5).await
}

#[tokio::test]
#[ignore = "disposable PostgreSQL conflict readback for null source time in both import orders"]
async fn dated_body_observation_wins_over_null_time() -> Result<()> {
	check_conflict_readback(true, 1, SECOND_SNAPSHOT, 9.0).await
}

#[tokio::test]
#[ignore = "disposable PostgreSQL readback after guarded eviction and competing-source rehydration"]
async fn evicted_body_composition_does_not_fall_back_to_conflicting_snapshot() -> Result<()> {
	let [first, second] = conflicting_extracts(false)?;
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edda_catalog::migrate(&mut db).await?;
	let winner = load_extract(&mut db, &first.0).await?;
	load_extract(&mut db, &second.0).await?;

	let before = read_body(&mut db, &CONFLICT_SYSTEM, GameBodyId(1)).await?;
	assert_eq!(
		before["body"]["evidence"]["artifact_key"],
		winner["artifact_key"]
	);
	assert_eq!(before["body"]["materials"][0]["percent"], 0.5);
	assert_eq!(before["body"]["conflicts"]["material_values_differ"], true);
	let id = before["alternatives"][0]["system_id"]
		.as_i64()
		.context("missing system ID")?;
	let generation = edda_catalog::catalog_generation(&mut db).await?;
	let revision = protection_revision(&mut db).await?;
	replace_guards(&mut db, generation, revision, "tier-proof-v1", 60, &[]).await?;
	let plan = plan_eviction(
		&mut db,
		&[SystemId::new(id)?],
		EvictionTier::BodyMaterials,
		100,
		60,
	)
	.await?;
	execute_eviction(
		&mut db,
		plan["plan_id"].as_str().context("missing plan ID")?,
		generation,
	)
	.await?;

	let after = read_body(&mut db, &CONFLICT_SYSTEM, GameBodyId(1)).await?;
	assert_eq!(after["body"]["material_status"], "evicted");
	assert_eq!(after["body"]["materials"], Value::Null);
	assert_eq!(after["body"]["evidence"], before["body"]["evidence"]);

	// The eviction port clears materials for all sources in the system.
	// Restore only the losing source to prove its composition cannot leak in.
	let restored = load_tier(&mut db, &second.0, DetailTier::BodyMaterials).await?;
	let retained_percent: f64 = sqlx::query_scalar(
		"SELECT percent FROM edda_catalog.body_material_observation WHERE artifact_key=$1 AND material_key='polonium'",
	)
	.bind(restored["artifact_key"].as_str().context("missing restored artifact key")?)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(retained_percent, 9.0);
	let after = read_body(&mut db, &CONFLICT_SYSTEM, GameBodyId(1)).await?;
	assert_eq!(after["body"]["material_status"], "evicted");
	assert_eq!(after["body"]["materials"], Value::Null);
	assert_eq!(after["body"]["evidence"], before["body"]["evidence"]);
	assert_eq!(after["body"]["conflicts"]["retained_observations"], 2);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable actual SQL equivalent-source cross-tier projection/search proof, both import orders"]
#[expect(
	clippy::too_many_lines,
	reason = "One proof compares selected observations across both cross-tier import orders"
)]
async fn equivalent_snapshot_retained_materials_survive_wrapper_tie_break() -> Result<()> {
	let first = extract(0)?;
	let second = extract(7)?;
	for reverse in [false, true] {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_catalog::migrate(&mut db).await?;
		// Ask actual catalog SQL for its current winner; do not reproduce its
		// private artifact-key derivation or assume one wrapper sorts higher.
		let first_wins = preflight_first_wins(&mut db, &first, &second).await?;
		let (details, materials) = if first_wins {
			(&first, &second)
		} else {
			(&second, &first)
		};
		if reverse {
			load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
			load_tier(&mut db, &details.0, DetailTier::BodyDetails).await?;
		} else {
			load_tier(&mut db, &details.0, DetailTier::BodyDetails).await?;
			load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
		}
		let retained: i64 = sqlx::query_scalar(
			"SELECT count(*) FROM edda_catalog.body_material_observation WHERE material_key='polonium'",
		)
		.fetch_one(&mut db)
		.await?;
		ensure!(retained == 1, "test did not retain the source composition");
		let result = edda_search::search_material(
			&mut db,
			PositionLy {
				x: 0.0,
				y: 0.0,
				z: 0.0,
			},
			10.0,
			"polonium",
			10,
			false,
		)
		.await?;
		let body = read_body(
			&mut db,
			&SystemSelector::Address {
				system_address: SystemAddress::new(42),
			},
			GameBodyId(1),
		)
		.await?;
		ensure!(
			result["results"]
				.as_array()
				.context("search results missing")?
				.len()
				== 1
				&& body["body"]["material_status"] == "complete",
			"retained same-source composition hidden by wrapper tie: reverse={reverse}, retained_material_rows={retained}, projected_material_status={}",
			body["body"]["material_status"]
		);
		let proofs: Vec<Option<String>> = sqlx::query_scalar(
			"SELECT normalized_body_sha256 FROM edda_catalog.body_observation ORDER BY artifact_key",
		)
		.fetch_all(&mut db)
		.await?;
		ensure!(
			proofs.len() == 2 && proofs[0].is_some() && proofs[0] == proofs[1],
			"equivalent pre-tier bodies did not carry equal proofs"
		);
		ensure!(body["body"]["evidence"]["reconciliation_version"] == "whole-observation-v3");
		let generation = edda_catalog::catalog_generation(&mut db).await?;
		let revision = edda_catalog::retention::protection_revision(&mut db).await?;
		edda_catalog::retention::replace_guards(
			&mut db,
			generation,
			revision,
			"tier-proof-v1",
			60,
			&[],
		)
		.await?;
		let id: i64 = sqlx::query_scalar(
			"SELECT id FROM edda_catalog.system_catalog WHERE system_address=42",
		)
		.fetch_one(&mut db)
		.await?;
		let plan = edda_catalog::retention::plan_eviction(
			&mut db,
			&[SystemId::new(id)?],
			edda_catalog::retention::EvictionTier::BodyMaterials,
			100,
			60,
		)
		.await?;
		edda_catalog::retention::execute_eviction(
			&mut db,
			plan["plan_id"].as_str().unwrap(),
			generation,
		)
		.await?;
		let retained: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_material_observation")
				.fetch_one(&mut db)
				.await?;
		ensure!(retained == 0, "material eviction retained composition rows");
		let after: Vec<Option<String>> = sqlx::query_scalar(
			"SELECT normalized_body_sha256 FROM edda_catalog.body_observation ORDER BY artifact_key",
		)
		.fetch_all(&mut db)
		.await?;
		ensure!(
			after == proofs,
			"eviction rewrote pre-tier equivalence proof"
		);
		load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
		let rehydrated = read_body(
			&mut db,
			&SystemSelector::Address {
				system_address: SystemAddress::new(42),
			},
			GameBodyId(1),
		)
		.await?;
		ensure!(
			rehydrated["body"]["material_status"] == "complete"
				&& rehydrated["body"]["materials"][0]["percent"] == 0.5,
			"same-source material rehydration stayed hidden"
		);
		let generation = edda_catalog::catalog_generation(&mut db).await?;
		let revision = edda_catalog::retention::protection_revision(&mut db).await?;
		edda_catalog::retention::replace_guards(
			&mut db,
			generation,
			revision,
			"tier-proof-v1",
			60,
			&[],
		)
		.await?;
		let plan = edda_catalog::retention::plan_eviction(
			&mut db,
			&[SystemId::new(id)?],
			edda_catalog::retention::EvictionTier::BodyDetails,
			100,
			60,
		)
		.await?;
		edda_catalog::retention::execute_eviction(
			&mut db,
			plan["plan_id"].as_str().unwrap(),
			generation,
		)
		.await?;
		let observation_count: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_observation")
				.fetch_one(&mut db)
				.await?;
		ensure!(
			observation_count == 0,
			"detail eviction retained proof-bearing observation rows"
		);
		load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
		let restored: Option<String> =
			sqlx::query_scalar("SELECT normalized_body_sha256 FROM edda_catalog.body_observation")
				.fetch_one(&mut db)
				.await?;
		ensure!(
			restored == proofs[0],
			"full detail rehydration changed original normalized proof"
		);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable canonical pre-tier proof distinguishes absent, supplied-empty and known composition"]
async fn composition_missingness_changes_the_full_normalized_proof() -> Result<()> {
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edda_catalog::migrate(&mut db).await?;
	for (index, material) in [Value::Null, json!({}), json!({"polonium":0.5})]
		.into_iter()
		.enumerate()
	{
		let e = extract(u32::try_from(index)?)?;
		edit_body(&e, |body| body["material_percent"] = material)?;
		load_tier(&mut db, &e.0, DetailTier::BodyDetails).await?;
	}
	let distinct: i64 = sqlx::query_scalar(
		"SELECT count(DISTINCT normalized_body_sha256) FROM edda_catalog.body_observation",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(
		distinct == 3,
		"pre-tier proof conflated absent, empty and known composition"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable SQL newer-source unknown must beat older retained composition"]
async fn newer_source_unknown_is_not_filled_from_old_retained_materials() -> Result<()> {
	let old = extract(0)?;
	// A genuinely newer source observation with unknown composition remains
	// unknown even though another snapshot retains an older positive value.
	let newer = extract(11)?;
	edit_body(&newer, |body| {
		body["material_percent"] = Value::Null;
		body["observed_at"] = json!("2030-01-01T00:00:00Z");
	})?;
	let path = newer.0.join("manifest.json");
	let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
	manifest["source_sha256"] = json!(format!("{:x}", Sha256::digest(b"a-distinct-new-source")));
	fs::write(path, serde_json::to_vec(&manifest)?)?;
	for reverse in [false, true] {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_catalog::migrate(&mut db).await?;
		if reverse {
			load_extract(&mut db, &newer.0).await?;
			load_extract(&mut db, &old.0).await?;
		} else {
			load_extract(&mut db, &old.0).await?;
			load_extract(&mut db, &newer.0).await?;
		}
		let body = read_body(
			&mut db,
			&SystemSelector::Address {
				system_address: SystemAddress::new(42),
			},
			GameBodyId(1),
		)
		.await?;
		ensure!(
			body["body"]["material_status"] == "unknown"
				&& body["body"]["materials"].is_null()
				&& body["body"]["evidence"]["source_sha256"] == manifest["source_sha256"],
			"newer-source unknown was filled from an older snapshot"
		);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable SQL tier preference must not override different observation content or corrected unknowns"]
async fn retention_preference_cannot_fill_unknowns_or_different_observations() -> Result<()> {
	for change_materials in [false, true] {
		let first = extract(0)?;
		let second = extract(7)?;
		edit_body(&second, |body| {
			if change_materials {
				body["material_percent"] = json!({"polonium":9.0});
			} else {
				body["surface_temperature_k"] = json!(101);
			}
		})?;
		for reverse in [false, true] {
			let database = TestDatabase::create().await?;
			let mut db = database.connect().await?;
			edda_catalog::migrate(&mut db).await?;
			let first_wins = preflight_first_wins(&mut db, &first, &second).await?;
			let (details, materials) = if first_wins {
				(&first, &second)
			} else {
				(&second, &first)
			};
			let details_receipt;
			if reverse {
				load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
				details_receipt = load_tier(&mut db, &details.0, DetailTier::BodyDetails).await?;
			} else {
				details_receipt = load_tier(&mut db, &details.0, DetailTier::BodyDetails).await?;
				load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
			}
			ensure!(
				sql_winner(&mut db).await? == details_receipt["artifact_key"],
				"non-equivalent observation displaced deterministic winner: changed_materials={change_materials},reverse={reverse}"
			);
		}
	}
	let old = extract(0)?;
	let corrected = extract(7)?;
	edit_body(&corrected, |body| {
		body["material_percent"] = Value::Null;
		body["arrival_distance_ls"] = Value::Null;
		body["observed_at"] = json!("2000-01-01T00:00:00Z");
	})?;
	let path = corrected.0.join("manifest.json");
	let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
	manifest["normalizer_revision"] = json!(3);
	fs::write(path, serde_json::to_vec(&manifest)?)?;
	for reverse in [false, true] {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_catalog::migrate(&mut db).await?;
		if reverse {
			load_extract(&mut db, &corrected.0).await?;
			load_extract(&mut db, &old.0).await?;
		} else {
			load_extract(&mut db, &old.0).await?;
			load_extract(&mut db, &corrected.0).await?;
		}
		let body = read_body(
			&mut db,
			&SystemSelector::Address {
				system_address: SystemAddress::new(42),
			},
			GameBodyId(1),
		)
		.await?;
		ensure!(
			body["body"]["material_status"] == "unknown"
				&& body["body"]["materials"].is_null()
				&& body["body"]["attributes"]["arrival_distance_ls"].is_null()
				&& body["body"]["evidence"]["normalizer_revision"] == 3,
			"corrected-parser unknown was filled from retained old observations"
		);
	}
	Ok(())
}
