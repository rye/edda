//! Explicit bounded-page dry-run selection. No scheduler or automatic execute.
use anyhow::{Result, ensure};
use edd_catalog::retention::EvictionTier;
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
	/// Checks the cursor and the limits against the supported ranges.
	///
	/// # Errors
	/// Returns an error if cursor, row, byte, or age bounds are invalid.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.after_system_id >= 0
				&& (1..=1000).contains(&self.max_examined_systems)
				&& (1..=100).contains(&self.max_selected_systems)
				&& (1..=250_000).contains(&self.max_selected_rows)
				&& (self.max_selected_rows..=1_000_000).contains(&self.max_probe_rows)
				&& (1..=4_294_967_296).contains(&self.max_logical_tuple_bytes)
				&& self.minimum_source_age_seconds <= 315_360_000,
			"invalid bounded watermark selection"
		);
		Ok(())
	}
}
/// Plans the eviction of some systems if the database is too large, but never carries it
/// out.
///
/// # Errors
/// Returns an error if selection bounds are invalid or the database cannot save the plan.
pub async fn select_watermark_plan(
	db: &mut PgConnection,
	tier: EvictionTier,
	selection: &WatermarkSelection,
) -> Result<Value> {
	selection.validate()?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let result =
		sqlx::query_scalar("SELECT edda_cache.select_watermark_plan($1,$2,$3,$4,$5,$6,$7,$8)")
			.bind(tier.as_str())
			.bind(selection.after_system_id)
			.bind(i32::try_from(selection.max_examined_systems)?)
			.bind(i32::try_from(selection.max_selected_systems)?)
			.bind(i32::try_from(selection.max_selected_rows)?)
			.bind(i32::try_from(selection.max_probe_rows)?)
			.bind(i64::try_from(selection.max_logical_tuple_bytes)?)
			.bind(i32::try_from(selection.minimum_source_age_seconds)?)
			.fetch_one(&mut *tx)
			.await?;
	tx.commit().await?;
	Ok(result)
}
