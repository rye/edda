//! Spatial search over the live station capability projection.
use anyhow::{Result, ensure};
use edda_domain::query::{PadSize, StationQuery};
use serde_json::{Value, json};
use sqlx::PgConnection;

/// Find the closest stations that satisfy all requested capability filters.
///
/// # Errors
/// Returns an error if the query or resolved coordinates are invalid, or the
/// database cannot read the station projection.
pub async fn find_station(
	db: &mut PgConnection,
	query: &StationQuery,
	center: [f64; 3],
) -> Result<Value> {
	ensure!(
		query.is_valid() && center.iter().all(|n| n.abs() <= 1e7),
		"invalid station query"
	);
	let mut services = query.services.clone();
	services.sort_unstable();
	services.dedup();
	// Search complete spheres so a filled result cannot omit a nearer station.
	let mut radius = query.radius_ly.min(16.0);
	let results = loop {
		let rows: Vec<Value> = sqlx::query_scalar(include_str!("station_search.sql"))
			.bind(&services)
			.bind(center[0])
			.bind(center[1])
			.bind(center[2])
			.bind(radius)
			.bind(i64::from(query.limit))
			.bind(query.min_pad.map(PadSize::as_str))
			.bind(query.allow_inferred_pads)
			.bind(query.max_arrival_ls)
			.bind(query.include_carriers)
			.fetch_all(&mut *db)
			.await?;
		if rows.len() >= query.limit as usize || radius >= query.radius_ly {
			break rows;
		}
		radius = (radius * 2.0).min(query.radius_ly);
	};
	Ok(json!({"results":results,"world":"live","coverage":"partial","center_ly":center}))
}
