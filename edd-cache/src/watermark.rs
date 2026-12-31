//! Chooses systems whose details could be removed when the database is too large.
use anyhow::{Result, ensure};
use edd_catalog::retention::EvictionTier;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection};

/// The limits of one search by [`select_watermark_plan`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatermarkSelection {
	/// Where the search starts: only systems with a higher database id are examined. 0 starts at the
	/// beginning.
	///
	/// The report has the value for the next search in `next_after_system_id`.
	pub after_system_id: i64,
	/// How many systems to examine, 1 to 1000.
	pub max_examined_systems: u32,
	/// How many systems the plan can have, 1 to 100.
	pub max_selected_systems: u32,
	/// How many rows the plan can remove, 1 to 250000.
	pub max_selected_rows: u32,
	/// How many rows the search can count, from [`max_selected_rows`](Self::max_selected_rows) to
	/// 1000000.
	pub max_probe_rows: u32,
	/// How much data the search can read and the plan can remove, 1 byte to 4 GiB.
	///
	/// This is the size of the rows, not the disk space that becomes free.
	pub max_logical_tuple_bytes: u64,
	/// How old the data must be, up to ten years.
	///
	/// The age runs from the time that the source of the data gives. Without a known time a
	/// system is not selected.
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
/// Searches for systems whose details could go, and saves a plan if the database is too large.
///
/// It examines one page of systems. It skips protected systems, systems whose data is too new
/// or has no time, and systems without a known position. The oldest data goes first, and the
/// farthest from the commander if the age is equal.
///
/// The plan is only saved. An operator can carry it out with
/// [`execute_eviction`](crate::execute_eviction) before it ends.
///
/// The result is JSON. Its `status` is `planned`, or it says why there is no plan. For example,
/// `protection_unavailable` can mean that the commander's position is unknown or stale, and
/// `no_database_reclaim_target` means that the database is not too large.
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
