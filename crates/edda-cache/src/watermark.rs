//! Explicit bounded-page dry-run selection. No scheduler or automatic execute.
use anyhow::{Result, ensure};
use edda_catalog::retention::EvictionTier;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatermarkSelection {
    pub after_system_id: i64,
    pub max_examined_systems: u32,
    pub max_selected_systems: u32,
    pub max_selected_rows: u32,
    pub max_probe_rows: u32,
    pub max_logical_tuple_bytes: u64,
    pub minimum_source_age_seconds: u32,
}
impl WatermarkSelection {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.after_system_id >= 0
                && (1..=1000).contains(&self.max_examined_systems)
                && (1..=100).contains(&self.max_selected_systems)
                && (1..=250000).contains(&self.max_selected_rows)
                && (self.max_selected_rows..=1000000).contains(&self.max_probe_rows)
                && (1..=4294967296).contains(&self.max_logical_tuple_bytes)
                && self.minimum_source_age_seconds <= 315360000,
            "invalid bounded watermark selection"
        );
        Ok(())
    }
}
pub async fn select_watermark_plan(
    db: &mut PgConnection,
    tier: EvictionTier,
    selection: &WatermarkSelection,
) -> Result<Value> {
    selection.validate()?;
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    crate::lock(&mut tx).await?;
    let tier = match tier {
        EvictionTier::BodyDetails => "body_details",
        EvictionTier::BodyMaterials => "body_materials",
    };
    let result =
        sqlx::query_scalar("SELECT edda_cache.select_watermark_plan($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(tier)
            .bind(selection.after_system_id)
            .bind(selection.max_examined_systems as i32)
            .bind(selection.max_selected_systems as i32)
            .bind(selection.max_selected_rows as i32)
            .bind(selection.max_probe_rows as i32)
            .bind(selection.max_logical_tuple_bytes as i64)
            .bind(selection.minimum_source_age_seconds as i32)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(result)
}
