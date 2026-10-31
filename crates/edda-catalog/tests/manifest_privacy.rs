mod common;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::Connection;

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL public-manifest privacy/migration proof"]
async fn public_provenance_excludes_private_selection_metadata_and_legacy_rows() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_catalog::migrate(&mut db).await?;
    let source = Extract::new(
        json!([body(1, "Public 1", json!([]), json!({"polonium":1}))]),
        "public-only-source",
    )?;
    let path = source.0.join("manifest.json");
    let mut m: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    m["center_ly"] = json!({"x":1122,"y":3344,"z":-99});
    m["center_input_sha256"] = json!("a".repeat(64));
    m["radius_ly"] = json!(150);
    m["source_label"] = json!("PRIVATE commander note");
    m["local_path"] = json!("PRIVATE/local/raw");
    m["coverage"]["reason"] = json!("PRIVATE selection rationale");
    m["regional_acquisition"] = json!({"method":"edsm_public_api","retrieved_at":"2026-01-01T00:00:00Z","selected_systems":1,"center":"PRIVATE"});
    std::fs::write(&path, serde_json::to_vec(&m)?)?;
    let receipt = edda_catalog::load_extract(&mut db, &source.0).await?;
    let manifest: Value = sqlx::query_scalar("SELECT manifest FROM edda_catalog.source_artifact")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        !manifest.to_string().contains("PRIVATE")
            && manifest.get("center_ly").is_none()
            && manifest.get("center_input_sha256").is_none()
            && manifest.get("radius_ly").is_none()
    );
    ensure!(
        manifest["source_sha256"] == m["source_sha256"]
            && manifest["regional_acquisition"]["retrieved_at"]
                == m["regional_acquisition"]["retrieved_at"]
            && manifest["public_manifest_version"] == 1
    );
    let mut tx = db.begin().await?;
    ensure!(sqlx::query("UPDATE edda_catalog.source_artifact SET manifest=manifest||'{\"center_ly\":{\"x\":1122}}'::jsonb").execute(&mut *tx).await.is_err(),"direct write bypassed public metadata boundary");
    tx.rollback().await?;
    // Simulate a pre-migration row in this disposable DB, then prove cleanup.
    sqlx::query("ALTER TABLE edda_catalog.source_artifact DROP CONSTRAINT public_manifest_only")
        .execute(&mut db)
        .await?;
    sqlx::query("UPDATE edda_catalog.source_artifact SET manifest=$1")
        .bind(&m)
        .execute(&mut db)
        .await?;
    sqlx::query("DELETE FROM edda_catalog.schema_migration WHERE version=11")
        .execute(&mut db)
        .await?;
    let generation = edda_catalog::catalog_generation(&mut db).await?;
    edda_catalog::migrate(&mut db).await?;
    let manifest: Value = sqlx::query_scalar("SELECT manifest FROM edda_catalog.source_artifact")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        !manifest.to_string().contains("PRIVATE")
            && manifest.get("center_ly").is_none()
            && edda_catalog::catalog_generation(&mut db).await? == generation + 1,
        "legacy metadata was not redacted/fenced"
    );
    let same = edda_catalog::load_extract(&mut db, &source.0).await?;
    ensure!(
        same["artifact_key"] == receipt["artifact_key"] && same["already_loaded"] == true,
        "redaction changed public observation identity"
    );
    Ok(())
}
