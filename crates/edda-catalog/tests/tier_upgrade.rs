mod common;
#[path = "common/tier.rs"]
mod tier;
use anyhow::{Context, Result, ensure};
use edda_catalog::{
    import::DetailTier,
    read::{SystemSelector, read_body},
    retention,
};
use edda_domain::{GameBodyId, PositionLy, SystemAddress, SystemId};
use edda_search::{MaterialQuery, search_material, search_material_query};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::PgConnection;

/// Reproduce the old read-view shape on generated data, without modifying any
/// checked-in migration or touching an external database. Unknown legacy hashes
/// cannot be derived from already stripped retained columns.
async fn old_view_fixture(db: &mut PgConnection) -> Result<()> {
    sqlx::raw_sql("DROP VIEW edda_read.material_bodies;DROP VIEW edda_read.latest_body_observation;ALTER TABLE edda_catalog.body_observation DROP COLUMN normalized_body_sha256;DELETE FROM edda_catalog.schema_migration WHERE version=25;DELETE FROM edda_catalog.reconciliation_policy WHERE version='whole-observation-v3';").execute(&mut *db).await?;
    let revision = include_str!("../../../migrations/0007_source_projection_revision.sql");
    let start = revision
        .find("CREATE OR REPLACE VIEW edda_read.latest_body_observation")
        .context("old projection absent")?;
    let end = revision[start..]
        .find("ALTER TABLE edda_catalog.position_correction_audit")
        .context("old projection boundary absent")?
        + start;
    sqlx::raw_sql(&revision[start..end])
        .execute(&mut *db)
        .await?;
    let initial = include_str!("../../../migrations/0001_sample_catalog.sql");
    let start = initial
        .find("CREATE OR REPLACE VIEW edda_read.material_bodies")
        .context("old material view absent")?;
    let end = initial[start..]
        .find("REVOKE ALL ON SCHEMA")
        .context("old material view boundary absent")?
        + start;
    sqlx::raw_sql(&initial[start..end]).execute(db).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "disposable legacy read marker compatibility, conservative null proofs and one-time projection migration fencing"]
async fn upgrade_fences_old_queries_and_guards_without_guessing_legacy_equivalence() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_catalog::migrate(&mut db).await?;
    ensure!(
        edda_catalog::catalog_generation(&mut db).await? == 0,
        "fresh migration advanced an empty catalog"
    );
    let first = tier::extract(0)?;
    let second = tier::extract(7)?;
    let first_wins = tier::preflight_first_wins(&mut db, &first, &second).await?;
    let (details, materials) = if first_wins {
        (&first, &second)
    } else {
        (&second, &first)
    };
    tier::load_tier(&mut db, &details.0, DetailTier::BodyDetails).await?;
    tier::load_tier(&mut db, &materials.0, DetailTier::BodyMaterials).await?;
    let other = common::Extract::for_system(
        43,
        "Other Public",
        PositionLy {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        json!([
            common::body(1, "Other Public 1", json!([]), json!({"polonium":0.5})),
            common::body(2, "Other Public 2", json!([]), json!({"polonium":0.5}))
        ]),
        "other-public-source",
    )?;
    edda_catalog::load_extract(&mut db, &other.0).await?;
    old_view_fixture(&mut db).await?;
    let selector = SystemSelector::Address {
        system_address: SystemAddress::new(42),
    };
    let legacy = read_body(&mut db, &selector, GameBodyId(1)).await?;
    ensure!(
        legacy["body"]["evidence"]["reconciliation_version"] == "whole-observation-v2"
            && legacy["body"]["material_status"] == "unhydrated",
        "old view was mislabeled or unavailable"
    );
    let page = search_material(
        &mut db,
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        10.0,
        "polonium",
        1,
        false,
    )
    .await?;
    let cursor = page["next_cursor"]
        .as_str()
        .context("fixture did not create a page cursor")?
        .to_owned();
    let generation = edda_catalog::catalog_generation(&mut db).await?;
    let revision = retention::protection_revision(&mut db).await?;
    retention::replace_guards(&mut db, generation, revision, "upgrade-proof-v1", 60, &[]).await?;
    let id: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog WHERE system_address=42")
            .fetch_one(&mut db)
            .await?;
    let plan = retention::plan_eviction(
        &mut db,
        &[SystemId::new(id)?],
        retention::EvictionTier::BodyMaterials,
        100,
        60,
    )
    .await?;
    edda_catalog::migrate(&mut db).await?;
    ensure!(
        edda_catalog::catalog_generation(&mut db).await? == generation + 1,
        "nonempty projection migration did not fence old generation"
    );
    let guard: Value = sqlx::query_scalar("SELECT edda_retention.guard_status()")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        guard["complete"] == false,
        "migration retained certified old guards"
    );
    ensure!(
        retention::execute_eviction(&mut db, plan["plan_id"].as_str().unwrap(), generation)
            .await
            .is_err(),
        "migration allowed a saved old-generation deletion plan"
    );
    let mut request = MaterialQuery::new(
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        10.0,
        "polonium",
        1,
    );
    request.cursor = Some(cursor);
    ensure!(
        search_material_query(&mut db, &request, false)
            .await
            .err()
            .context("old cursor survived migration")?
            .to_string()
            .contains("cursor_stale")
    );
    let conservative = read_body(&mut db, &selector, GameBodyId(1)).await?;
    ensure!(
        conservative["body"]["evidence"]["reconciliation_version"] == "whole-observation-v3"
            && conservative["body"]["material_status"] == "unhydrated",
        "missing legacy proof guessed cross-tier equivalence"
    );
    let hashes: i64 = sqlx::query_scalar(
        "SELECT count(normalized_body_sha256) FROM edda_catalog.body_observation",
    )
    .fetch_one(&mut db)
    .await?;
    ensure!(
        hashes == 0,
        "migration backfilled proof from retained columns"
    );
    // The operator's explicit full verified reimport can establish a proof and
    // hydrate that original artifact. An unchanged ordinary retry is not forced.
    edda_catalog::reconcile_extract(&mut db, &details.0).await?;
    let reconciled = read_body(&mut db, &selector, GameBodyId(1)).await?;
    ensure!(
        reconciled["body"]["material_status"] == "complete"
            && reconciled["body"]["materials"][0]["percent"] == 0.5
    );
    let stable = edda_catalog::catalog_generation(&mut db).await?;
    edda_catalog::migrate(&mut db).await?;
    ensure!(
        edda_catalog::catalog_generation(&mut db).await? == stable,
        "unchanged migration advanced the catalog again"
    );
    Ok(())
}
