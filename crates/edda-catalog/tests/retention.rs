mod common;
use anyhow::{Context, Result, ensure};
use common::{Extract, body, counts};
use edda_catalog::{
    catalog_generation, coverage_for_system, load_extract, migrate,
    retention::{self, EvictionTier, GuardReason, SystemGuard},
};
use edda_domain::{PositionLy, SystemAddress, SystemId};
use edda_test_support::TestDatabase;
use serde_json::json;
use sqlx::{Connection, Row};

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL coverage/retention proof"]
async fn coverage_protection_fencing_eviction_and_rehydration() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let mut extracts = vec![];
    let mut ids = vec![];
    for address in 1..=4u64 {
        let extract = Extract::for_system(
            address,
            &format!("System {address}"),
            PositionLy {
                x: address as f64,
                y: 0.0,
                z: 0.0,
            },
            json!([body(
                1,
                &format!("System {address} 1"),
                json!([]),
                json!({"polonium":1.25})
            )]),
            &format!("initial-{address}"),
        )?;
        load_extract(&mut db, &extract.0).await?;
        let id: i64 = sqlx::query_scalar(
            "SELECT id FROM edda_catalog.system_catalog WHERE system_address=($1::text)::numeric",
        )
        .bind(address.to_string())
        .fetch_one(&mut db)
        .await?;
        ids.push(SystemId::new(id)?);
        extracts.push(extract);
    }
    let generation = catalog_generation(&mut db).await?;
    let before = counts(&mut db).await?;
    load_extract(&mut db, &extracts[0].0).await?;
    ensure!(
        catalog_generation(&mut db).await? == generation,
        "identical replay advanced generation"
    );
    let coverage = coverage_for_system(&mut db, SystemAddress::new(4), 100).await?;
    let unknown = coverage_for_system(&mut db, SystemAddress::new(99), 100).await?;
    ensure!(
        unknown["status"] == "unhydrated" && unknown["source_tiers"].as_array().unwrap().is_empty(),
        "unknown scope not distinguished"
    );
    let coordinate = coverage["source_tiers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["tier"] == "system_coordinates")
        .unwrap();
    ensure!(
        coordinate["earliest_observed_at"].is_null()
            && coordinate["unknown_observation_times"] == 1,
        "body observation time was misrepresented as coordinate freshness"
    );
    ensure!(
        coverage["source_tiers"]
            .as_array()
            .context("source tiers missing")?
            .iter()
            .all(|v| v["status"] == "complete"),
        "complete source point fields not recorded"
    );
    ensure!(
        retention::plan_eviction(&mut db, &ids, EvictionTier::BodyDetails, 100, 60)
            .await
            .is_err(),
        "missing protection snapshot permitted planning"
    );
    let guards = vec![
        SystemGuard {
            system_id: ids[0],
            reason: GuardReason::Pin,
        },
        SystemGuard {
            system_id: ids[1],
            reason: GuardReason::CommanderProtected,
        },
        SystemGuard {
            system_id: ids[2],
            reason: GuardReason::ActiveLease,
        },
    ];
    let snapshot =
        retention::replace_guards(&mut db, generation, 0, "test-policy-v1", 300, &guards).await?;
    let plan = retention::plan_eviction(&mut db, &ids, EvictionTier::BodyDetails, 100, 60).await?;
    ensure!(
        plan["system_ids"] == json!([ids[3].get()])
            && plan["protected_system_ids"].as_array().unwrap().len() == 3,
        "pin/region/lease protection not applied"
    );
    ensure!(
        counts(&mut db).await? == before,
        "dry-run plan deleted observations"
    );
    // A newly protected candidate invalidates an existing saved plan.
    let mut all_guards = guards.clone();
    all_guards.push(SystemGuard {
        system_id: ids[3],
        reason: GuardReason::Pin,
    });
    retention::replace_guards(
        &mut db,
        generation,
        snapshot.revision,
        "test-policy-v1",
        300,
        &all_guards,
    )
    .await?;
    ensure!(
        retention::execute_eviction(&mut db, plan["plan_id"].as_str().unwrap(), generation)
            .await
            .is_err()
            && counts(&mut db).await? == before,
        "stale plan evicted newly protected detail"
    );
    let mut tx = db.begin().await?;
    retention::invalidate_guards_in_transaction(&mut tx).await?;
    tx.commit().await?;
    ensure!(
        retention::plan_eviction(&mut db, &ids, EvictionTier::BodyDetails, 100, 60)
            .await
            .is_err(),
        "invalidated protection permitted planning"
    );
    let revision = retention::protection_revision(&mut db).await?;
    retention::replace_guards(
        &mut db,
        generation,
        revision,
        "test-policy-v1",
        300,
        &guards,
    )
    .await?;
    ensure!(
        retention::plan_eviction(&mut db, &[ids[3]], EvictionTier::BodyDetails, 1, 60)
            .await
            .is_err(),
        "row budget not enforced"
    );
    let expired =
        retention::plan_eviction(&mut db, &[ids[3]], EvictionTier::BodyDetails, 100, 60).await?;
    sqlx::query("UPDATE edda_retention.eviction_plan SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1").bind(expired["plan_id"].as_str()).execute(&mut db).await?;
    ensure!(
        retention::execute_eviction(&mut db, expired["plan_id"].as_str().unwrap(), generation)
            .await
            .is_err(),
        "expired plan executed"
    );
    let stale =
        retention::plan_eviction(&mut db, &[ids[3]], EvictionTier::BodyDetails, 100, 60).await?;
    let alternative = Extract::for_system(
        4,
        "System 4",
        PositionLy {
            x: 4.0,
            y: 0.0,
            z: 0.0,
        },
        json!([body(1, "System 4 1", json!([]), json!({"polonium":2.0}))]),
        "second-snapshot",
    )?;
    load_extract(&mut db, &alternative.0).await?;
    ensure!(
        retention::execute_eviction(&mut db, stale["plan_id"].as_str().unwrap(), generation)
            .await
            .is_err(),
        "changed catalog accepted stale eviction"
    );
    let generation = catalog_generation(&mut db).await?;
    let revision = retention::protection_revision(&mut db).await?;
    retention::replace_guards(
        &mut db,
        generation,
        revision,
        "test-policy-v1",
        300,
        &guards,
    )
    .await?;
    let material =
        retention::plan_eviction(&mut db, &[ids[3]], EvictionTier::BodyMaterials, 100, 60).await?;
    let receipt =
        retention::execute_eviction(&mut db, material["plan_id"].as_str().unwrap(), generation)
            .await?;
    let generation = receipt["catalog_generation"].as_i64().unwrap();
    let empty = edda_search::search_material(
        &mut db,
        PositionLy {
            x: 4.0,
            y: 0.0,
            z: 0.0,
        },
        0.0,
        "polonium",
        20,
        false,
    )
    .await?;
    ensure!(
        empty["results"].as_array().unwrap().is_empty()
            && empty["coverage"]["empty_result_reason"]
                == "no_retained_match_with_evicted_material_detail",
        "read model hid material eviction or returned evicted facts"
    );
    let statuses = coverage_for_system(&mut db, SystemAddress::new(4), 100).await?;
    for row in statuses["source_tiers"].as_array().unwrap() {
        ensure!(
            row["status"]
                == if row["tier"] == "body_materials" {
                    "evicted"
                } else {
                    "complete"
                },
            "material eviction changed unrelated tier or failed to downgrade overlap"
        );
    }
    let retained: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM edda_catalog.body_observation WHERE NOT materials_retained",
    )
    .fetch_one(&mut db)
    .await?;
    ensure!(
        retained == 2,
        "material availability marker was not invalidated"
    );
    let replay = load_extract(&mut db, &extracts[3].0).await?;
    ensure!(
        replay["rehydrated_systems"] == 1 && catalog_generation(&mut db).await? > generation,
        "retained artifact could not rehydrate detail"
    );
    let statuses = coverage_for_system(&mut db, SystemAddress::new(4), 100).await?;
    ensure!(
        statuses["source_tiers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["tier"] == "body_materials" && r["status"] == "evicted")
            .count()
            == 1,
        "rehydrating one source falsely completed overlapping source"
    );
    let generation = catalog_generation(&mut db).await?;
    let revision = retention::protection_revision(&mut db).await?;
    retention::replace_guards(
        &mut db,
        generation,
        revision,
        "test-policy-v1",
        300,
        &guards,
    )
    .await?;
    let plan =
        retention::plan_eviction(&mut db, &[ids[3]], EvictionTier::BodyDetails, 100, 60).await?;
    let body_id: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.body_catalog WHERE system_id=$1")
            .bind(ids[3].get())
            .fetch_one(&mut db)
            .await?;
    let artifacts = counts(&mut db).await?.0;
    let result =
        retention::execute_eviction(&mut db, plan["plan_id"].as_str().unwrap(), generation).await?;
    let result_generation = result["catalog_generation"].as_i64().unwrap();
    ensure!(
        retention::execute_eviction(&mut db, plan["plan_id"].as_str().unwrap(), generation).await?
            ["already_complete"]
            == true
            && catalog_generation(&mut db).await? == result_generation,
        "eviction retry applied twice"
    );
    let permanent=sqlx::query("SELECT (SELECT count(*) FROM edda_catalog.system_catalog) AS systems,(SELECT count(*) FROM edda_catalog.system_positions) AS positions,(SELECT count(*) FROM edda_catalog.body_catalog) AS bodies,(SELECT count(*) FROM edda_catalog.body_name_alias WHERE body_id=$1) AS aliases").bind(body_id).fetch_one(&mut db).await?;
    ensure!(
        permanent.get::<i64, _>("systems") == 4
            && permanent.get::<i64, _>("positions") == 4
            && permanent.get::<i64, _>("bodies") == 4
            && permanent.get::<i64, _>("aliases") > 0
            && counts(&mut db).await?.0 == artifacts,
        "eviction removed permanent identity/position/alias/import history"
    );
    let replay = load_extract(&mut db, &extracts[3].0).await?;
    ensure!(
        replay["rehydrated_systems"] == 1,
        "body detail rehydration failed"
    );
    let restored: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.body_catalog WHERE system_id=$1")
            .bind(ids[3].get())
            .fetch_one(&mut db)
            .await?;
    ensure!(
        restored == body_id,
        "rehydration changed stable body identity"
    );
    let failed = Extract::for_system(
        4,
        "System 4",
        PositionLy {
            x: 4.0,
            y: 0.0,
            z: 0.0,
        },
        json!([body(1, "System 4 1", json!([]), json!({"polonium":3.0}))]),
        "bad-checksum-new-source",
    )?;
    let before_failure = counts(&mut db).await?;
    let failure_generation = catalog_generation(&mut db).await?;
    let mut invalid = std::fs::read(failed.0.join("systems.jsonl"))?;
    invalid.insert(invalid.len() - 1, b' ');
    std::fs::write(failed.0.join("systems.jsonl"), invalid)?;
    ensure!(
        load_extract(&mut db, &failed.0).await.is_err()
            && counts(&mut db).await? == before_failure
            && catalog_generation(&mut db).await? == failure_generation,
        "failed new-source merge published coverage or advanced generation"
    );
    let generation = catalog_generation(&mut db).await?;
    let mut corrupt = std::fs::read(extracts[0].0.join("systems.jsonl"))?;
    corrupt.insert(corrupt.len() - 1, b' ');
    std::fs::write(extracts[0].0.join("systems.jsonl"), corrupt)?;
    ensure!(
        load_extract(&mut db, &extracts[0].0).await.is_err()
            && catalog_generation(&mut db).await? == generation,
        "failed checksum advanced retained generation"
    );
    let revision = retention::protection_revision(&mut db).await?;
    retention::replace_guards(
        &mut db,
        generation,
        revision,
        "test-policy-v1",
        300,
        &guards,
    )
    .await?;
    sqlx::query("UPDATE edda_retention.guard_snapshot SET valid_until=clock_timestamp()-interval '1 second'").execute(&mut db).await?;
    ensure!(
        retention::plan_eviction(&mut db, &[ids[3]], EvictionTier::BodyDetails, 100, 60)
            .await
            .is_err(),
        "expired protection snapshot permitted planning"
    );
    sqlx::query("UPDATE edda_retention.eviction_plan SET created_at=clock_timestamp()-interval '2 hours' WHERE id=$1").bind(expired["plan_id"].as_str()).execute(&mut db).await?;
    let history_generation = catalog_generation(&mut db).await?;
    let dry = retention::prune_plan_history(&mut db, 3600, 1, true).await?;
    ensure!(
        dry["removed_plans"] == 0 && dry["candidate_plan_ids"].as_array().unwrap().len() == 1,
        "history dry run changed state or missed old expired plan"
    );
    let cleaned = retention::prune_plan_history(&mut db, 3600, 1, false).await?;
    ensure!(
        cleaned["removed_plans"] == 1 && catalog_generation(&mut db).await? == history_generation,
        "history cleanup modified catalog generation or exceeded bound"
    );
    let receipt_still_exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_retention.eviction_plan WHERE id=$1 AND state='complete')").bind(plan["plan_id"].as_str()).fetch_one(&mut db).await?;
    ensure!(receipt_still_exists, "recent completed receipt was pruned");
    println!(
        "Verified source-tier coverage, dry run, pin/region/lease protection, stale/expired plan rejection, row bounds, atomic downgrade, stable identities and source-specific rehydration."
    );
    Ok(())
}
