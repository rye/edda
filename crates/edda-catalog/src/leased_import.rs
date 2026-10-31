//! Restricted streaming import composition; all catalog mutation is closed SQL.
use crate::import::{DetailTier, ExtractSelection};
use anyhow::{Context, Result, ensure};
use edda_domain::RegionalSystem;
use edda_prepared_source::{JsonlReader, MAX_RECORD_BYTES, read_manifest};
use serde_json::Value;
use sqlx::{Connection, Postgres, Transaction};
use std::{collections::BTreeSet, fs::File, path::Path};

#[derive(Debug, Clone)]
pub struct ImportLease {
    pub job_id: String,
    pub fence: i64,
    pub worker_id: String,
    pub source_id: String,
}

/// Requires ingestion's outer checkpoint transaction. The nested savepoint can
/// never publish independently: SQL also checks completion at outer commit.
pub async fn load_leased_extract(
    outer: &mut Transaction<'_, Postgres>,
    directory: &Path,
    selection: &ExtractSelection,
    lease: &ImportLease,
) -> Result<Value> {
    selection.validate()?;
    let metadata = read_manifest(directory)?;
    let manifest_bytes = metadata.bytes();
    ensure!(
        metadata.sha256() == selection.manifest_sha256,
        "prepared source manifest changed"
    );
    let manifest = metadata.value();
    if let Some(summary) = edda_prepared_source::manifest_quarantine(manifest)? {
        edda_prepared_source::verify_quarantine(directory, &summary, &|| Ok(()))?;
    }
    let manifest_text =
        std::str::from_utf8(manifest_bytes).context("source manifest must be UTF-8")?;
    edda_pg_session::ensure_typed_or_idle_connection(outer).await?;
    let mut tx = outer.begin().await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    let token: String =
        sqlx::query_scalar("SELECT edda_catalog.begin_leased_import($1,$2,$3,$4,$5)::text")
            .bind(&lease.job_id)
            .bind(lease.fence)
            .bind(&lease.worker_id)
            .bind(&lease.source_id)
            .bind(manifest_text)
            .fetch_one(&mut *tx)
            .await?;
    let mut reader = JsonlReader::new(
        File::open(directory.join("systems.jsonl"))?,
        MAX_RECORD_BYTES,
        Some(selection.max_bytes),
    )?;
    let mut systems = 0u64;
    let mut bodies = 0u64;
    let mut selected = BTreeSet::new();
    while let Some(line) = reader.read_record()? {
        let row: RegionalSystem = serde_json::from_slice(&line)?;
        let mut system = row.system;
        system.position_ly = system.position_ly.map(|p| p.validate()).transpose()?;
        systems += 1;
        bodies += system.bodies.as_ref().map_or(0, Vec::len) as u64;
        ensure!(
            systems <= 64
                && bodies <= selection.max_bodies
                && system.provider == manifest["source"],
            "prepared stream exceeds frozen source capabilities"
        );
        let address = system
            .system_address
            .context("prepared work requires exact public game identity")?;
        if selection.systems.contains(&address) {
            ensure!(
                selected.insert(address),
                "duplicate selected system in prepared stream"
            );
        }
        match selection.tier {
            DetailTier::SystemCoordinates => system.bodies = None,
            DetailTier::BodyDetails => {
                for body in system.bodies.iter_mut().flatten() {
                    body.material_percent = None;
                }
            }
            DetailTier::BodyMaterials => {}
        }
        // Value maps serialize in stable key order, matching quarantine identity
        // encoding used by the established operator loader. JSON preserves the
        // exact numeric/text representation while SQL independently validates it.
        let normalized = serde_json::to_string(&serde_json::to_value(&system)?)?;
        sqlx::query("SELECT edda_catalog.apply_leased_record(($1::text)::uuid,$2,$3)")
            .bind(&token)
            .bind(std::str::from_utf8(&line).context("prepared record must be UTF-8")?)
            .bind(normalized)
            .execute(&mut *tx)
            .await?;
    }
    let output = reader.finish()?.sha256;
    ensure!(
        manifest["output_sha256"].as_str() == Some(&output)
            && manifest["systems_selected"].as_u64() == Some(systems)
            && manifest["bodies_selected"].as_u64() == Some(bodies)
            && selected == selection.systems,
        "prepared checksum, counts or entire frozen scope changed"
    );
    let receipt =
        sqlx::query_scalar("SELECT edda_catalog.finish_leased_import(($1::text)::uuid,$2)")
            .bind(&token)
            .bind(output)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(receipt)
}
