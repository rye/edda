//! Counts what the catalog has. The caller sets the transaction and its time limit.
use anyhow::Result;
use serde::Serialize;
use sqlx::{PgConnection, Row};

/// How many rows the catalog has of each kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ResourceCounts {
	/// Systems with a game address.
	pub systems: i64,
	/// Systems with a position.
	pub positions: i64,
	/// Bodies, also those without details.
	pub body_identities: i64,
	/// What artifacts say about bodies: one for each artifact and body.
	pub body_observations: i64,
	/// Percentages of materials: one for each artifact, body and material.
	pub material_observations: i64,
}

/// Counts the rows of the catalog exactly, which can take long in a large one.
///
/// It starts no transaction and sets no time limit.
///
/// # Errors
///
/// Returns an error if the database fails.
pub async fn resource_counts(db: &mut PgConnection) -> Result<ResourceCounts> {
	let row = sqlx::query(
		"SELECT (SELECT count(*) FROM edda_catalog.system_catalog) AS systems,(SELECT \
		count(*) FROM edda_catalog.system_positions) AS positions,(SELECT count(*) FROM \
		edda_catalog.body_catalog) AS body_identities,(SELECT count(*) FROM \
		edda_catalog.body_observation) AS body_observations,(SELECT count(*) FROM \
		edda_catalog.body_material_observation) AS material_observations",
	)
	.fetch_one(db)
	.await?;
	Ok(ResourceCounts {
		systems: row.get("systems"),
		positions: row.get("positions"),
		body_identities: row.get("body_identities"),
		body_observations: row.get("body_observations"),
		material_observations: row.get("material_observations"),
	})
}
