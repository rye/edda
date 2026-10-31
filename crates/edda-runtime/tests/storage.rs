#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
use anyhow::{Result, ensure};
use edda_domain::PositionLy;
use edda_test_support::TestDatabase;
use serde_json::json;

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL operator storage-cost measurement proof"]
async fn measurements_count_heap_indexes_and_registered_sources_without_payloads() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let before = edda_runtime::storage(&mut db, false).await?;
    ensure!(
        before["exact_catalog_counts"].is_null()
            && before["unit_cost_bytes"]["position_relation_bytes_per_position"].is_null()
    );
    let public = common::Extract::for_system(
        42,
        "Public",
        PositionLy {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        },
        json!([common::body(
            1,
            "Public 1",
            json!([]),
            json!({"polonium":0.5})
        )]),
        "storage-sample",
    )?;
    let source = edda_ingestion::PreparedSource::inspect(&public.0)?;
    edda_ingestion::register_prepared_source(&mut db, &source).await?;
    edda_catalog::load_extract(&mut db, &public.0).await?;
    let report = edda_runtime::storage(&mut db, true).await?;
    ensure!(
        report["scope"] == "operator_only"
            && report["exact_catalog_counts"]["systems"] == 1
            && report["exact_catalog_counts"]["body_observations"] == 1
            && report["exact_catalog_counts"]["material_observations"] == 1
    );
    let stream_bytes = std::fs::metadata(public.0.join("systems.jsonl"))?.len();
    ensure!(
        report["registered_prepared_sources"]["references"] == 1
            && report["registered_prepared_sources"]["declared_stream_bytes"] == stream_bytes
            && report["registered_prepared_sources"]["source_body_entries"] == 1
    );
    let relations = report["relations"].as_array().unwrap();
    let sum: i64 = relations
        .iter()
        .map(|r| r["total_bytes"].as_i64().unwrap())
        .sum();
    ensure!(
        sum == report["managed_relation_bytes"].as_i64().unwrap()
            && sum <= report["database_bytes"].as_i64().unwrap()
    );
    for row in relations {
        ensure!(
            row["main_heap_bytes"].as_i64().unwrap()
                <= row["table_bytes_including_toast_and_forks"]
                    .as_i64()
                    .unwrap()
        );
        ensure!(
            row["total_bytes"].as_i64().unwrap()
                == row["table_bytes_including_toast_and_forks"]
                    .as_i64()
                    .unwrap()
                    + row["index_bytes"].as_i64().unwrap()
        );
    }
    let ratio = &report["unit_cost_bytes"]["position_relation_bytes_per_position"];
    ensure!(ratio.as_f64().is_some_and(|n| n > 0.0));
    let raw = serde_json::to_string(&report)?;
    ensure!(
        !raw.contains(public.0.to_str().unwrap())
            && !raw.contains("storage-sample")
            && !raw.contains("Public 1")
            && !raw.contains("\"center\"")
    );
    ensure!(edda_catalog::catalog_generation(&mut db).await? == 1);
    Ok(())
}
