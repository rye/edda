#![allow(dead_code)]
use crate::common::{Extract, body};
use anyhow::Result;
use edda_catalog::{
    import::{DetailTier, ExtractSelection},
    load_extract, load_scoped_extract,
};
use edda_domain::{PositionLy, SystemAddress};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{fs, path::Path};
pub fn extract(distance: u32) -> Result<Extract> {
    let extract = Extract::for_system(
        42,
        "Synthetic Public",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        json!([body(
            1,
            "Synthetic Public 1",
            json!([]),
            json!({"polonium":0.5})
        )]),
        "same-public-upstream-snapshot",
    )?;
    let path = extract.0.join("systems.jsonl");
    let mut row: Value = serde_json::from_slice(&fs::read(&path)?)?;
    row["distance_ly"] = json!(distance);
    let mut raw = serde_json::to_vec(&row)?;
    raw.push(b'\n');
    fs::write(path, &raw)?;
    let path = extract.0.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
    manifest["output_sha256"] = json!(format!("{:x}", Sha256::digest(&raw)));
    fs::write(path, serde_json::to_vec(&manifest)?)?;
    Ok(extract)
}
pub async fn load_tier(db: &mut PgConnection, directory: &Path, tier: DetailTier) -> Result<Value> {
    load_scoped_extract(
        db,
        directory,
        &ExtractSelection {
            systems: [SystemAddress::new(42)].into_iter().collect(),
            tier,
            manifest_sha256: format!(
                "{:x}",
                Sha256::digest(fs::read(directory.join("manifest.json"))?)
            ),
            max_bytes: 1048576,
            max_bodies: 100,
        },
    )
    .await
}
pub async fn sql_winner(db: &mut PgConnection) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT artifact_key FROM edda_read.latest_body_observation")
            .fetch_one(db)
            .await?,
    )
}
pub fn edit_body(extract: &Extract, edit: impl FnOnce(&mut Value)) -> Result<()> {
    let path = extract.0.join("systems.jsonl");
    let mut row: Value = serde_json::from_slice(&fs::read(&path)?)?;
    edit(&mut row["system"]["bodies"][0]);
    let mut raw = serde_json::to_vec(&row)?;
    raw.push(b'\n');
    fs::write(path, &raw)?;
    let path = extract.0.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
    manifest["output_sha256"] = json!(format!("{:x}", Sha256::digest(&raw)));
    fs::write(path, serde_json::to_vec(&manifest)?)?;
    Ok(())
}
pub async fn preflight_first_wins(
    db: &mut PgConnection,
    first: &Extract,
    second: &Extract,
) -> Result<bool> {
    let mut tx = db.begin().await?;
    let a = load_extract(&mut tx, &first.0).await?;
    load_extract(&mut tx, &second.0).await?;
    let winner = sql_winner(&mut tx).await?;
    let first_wins = a["artifact_key"] == winner;
    tx.rollback().await?;
    Ok(first_wins)
}
