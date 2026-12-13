//! Fixed catalog-owned counts; caller supplies transaction/deadline policy.
use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

/// # Errors
///
/// Returns an error if the catalog resource totals cannot be read.
pub async fn resource_counts(db: &mut PgConnection) -> Result<Value> {
	let row = sqlx::query("SELECT (SELECT count(*) FROM edda_catalog.system_catalog) AS systems,(SELECT count(*) FROM edda_catalog.system_positions) AS positions,(SELECT count(*) FROM edda_catalog.body_catalog) AS body_identities,(SELECT count(*) FROM edda_catalog.body_observation) AS body_observations,(SELECT count(*) FROM edda_catalog.body_material_observation) AS material_observations")
        .fetch_one(db).await?;
	Ok(
		json!({"systems":row.get::<i64,_>("systems"),"positions":row.get::<i64,_>("positions"),"body_identities":row.get::<i64,_>("body_identities"),"body_observations":row.get::<i64,_>("body_observations"),"material_observations":row.get::<i64,_>("material_observations")}),
	)
}
