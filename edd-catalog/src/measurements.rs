//! Fixed catalog-owned counts; caller supplies transaction/deadline policy.
use anyhow::Result;
use serde::Serialize;
use sqlx::{PgConnection, Row};

/// Exact row counts of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ResourceCounts {
	pub systems: i64,
	pub positions: i64,
	pub body_identities: i64,
	pub body_observations: i64,
	pub material_observations: i64,
}

/// Counts the systems, positions, bodies and observations in the catalog.
///
/// # Errors
///
/// Returns an error if the catalog resource totals cannot be read.
pub async fn resource_counts(db: &mut PgConnection) -> Result<ResourceCounts> {
	let row = sqlx::query("SELECT (SELECT count(*) FROM edda_catalog.system_catalog) AS systems,(SELECT count(*) FROM edda_catalog.system_positions) AS positions,(SELECT count(*) FROM edda_catalog.body_catalog) AS body_identities,(SELECT count(*) FROM edda_catalog.body_observation) AS body_observations,(SELECT count(*) FROM edda_catalog.body_material_observation) AS material_observations")
		.fetch_one(db).await?;
	Ok(ResourceCounts {
		systems: row.get("systems"),
		positions: row.get("positions"),
		body_identities: row.get("body_identities"),
		body_observations: row.get("body_observations"),
		material_observations: row.get("material_observations"),
	})
}
