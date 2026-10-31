mod common;
#[path = "common/tier.rs"]
mod tier;
use anyhow::{Context, Result, ensure};
use edda_catalog::{
    import::DetailTier,
    load_extract,
    read::{SystemSelector, read_body},
};
use edda_domain::{GameBodyId, PositionLy, SystemAddress, SystemId};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use tier::{edit_body, extract, load_tier, preflight_first_wins, sql_winner};

#[tokio::test]
#[ignore = "disposable actual SQL equivalent-source cross-tier projection/search proof, both import orders"]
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
        let retained:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_material_observation WHERE material_key='polonium'").fetch_one(&mut db).await?;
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
        let proofs:Vec<Option<String>>=sqlx::query_scalar("SELECT normalized_body_sha256 FROM edda_catalog.body_observation ORDER BY artifact_key").fetch_all(&mut db).await?;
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
        let after:Vec<Option<String>>=sqlx::query_scalar("SELECT normalized_body_sha256 FROM edda_catalog.body_observation ORDER BY artifact_key").fetch_all(&mut db).await?;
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
        let e = extract(index as u32)?;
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
