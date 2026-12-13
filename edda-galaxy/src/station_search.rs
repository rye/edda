//! Spatial search over the live station capability projection.
use anyhow::{Result, ensure};
use edda_domain::query::{PadSize, StationQuery};
use serde_json::{Value, json};
use sqlx::PgConnection;

const SEARCH: &str = include_str!("station_search.sql");

/// Placeholders shared by the station and commodity search templates, so both
/// apply the same pad and arrival-distance semantics and report the same fields.
const CAPABILITY_FRAGMENTS: [(&str, &str); 3] = [
	(
		"/* station capability filter */",
		include_str!("station_capability_filter.sql"),
	),
	(
		"/* station capability fields */'{}'::jsonb",
		include_str!("station_capability_fields.sql"),
	),
	(
		"/* station capability clocks */'{}'::jsonb",
		include_str!("station_capability_clocks.sql"),
	),
];

/// Expands the shared station capability filter and projection in a search template.
pub(crate) fn with_station_capabilities(template: &str) -> String {
	CAPABILITY_FRAGMENTS
		.iter()
		.fold(template.to_owned(), |sql, (marker, fragment)| {
			sql.replace(marker, fragment.trim_end())
		})
}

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
	// Capabilities are projected only into the legacy entity rows.
	ensure!(
		!crate::tiered::enabled(db).await?,
		"station search requires the legacy galaxy layout"
	);
	let mut services = query.services.clone();
	services.sort_unstable();
	services.dedup();
	// Search complete spheres so a filled result cannot omit a nearer station.
	let search = with_station_capabilities(SEARCH);
	let mut radius = query.radius_ly.min(16.0);
	let results = loop {
		let rows: Vec<Value> = sqlx::query_scalar(&search)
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

#[cfg(test)]
mod tests {
	use super::SEARCH;
	use crate::{ingest_spansh_system, migrate_online};
	use anyhow::Result;
	use edda_test_support::IsolatedPostgres;
	use serde_json::json;
	use sqlx::PgConnection;

	async fn plan(db: &mut PgConnection) -> Result<String> {
		let lines: Vec<String> = sqlx::query_scalar(&format!(
			"EXPLAIN {}",
			super::with_station_capabilities(SEARCH)
		))
		.bind(vec!["Vista Genomics".to_owned()])
		.bind(0.0_f64)
		.bind(0.0_f64)
		.bind(0.0_f64)
		.bind(100.0_f64)
		.bind(20_i64)
		.bind(Some("large"))
		.bind(false)
		.bind(None::<f64>)
		.bind(false)
		.fetch_all(&mut *db)
		.await?;
		Ok(lines.join("\n"))
	}

	#[test]
	fn capability_placeholders_expand_in_every_search_template() {
		for template in [
			SEARCH,
			include_str!("search.sql"),
			include_str!("search_sparse.sql"),
		] {
			let sql = super::with_station_capabilities(template);
			assert!(!sql.contains("/* station capability"), "{sql}");
			assert!(sql.contains("'pad_basis'") && sql.contains("distanceToArrival"));
		}
	}

	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL station search plan"]
	async fn station_search_reads_systems_and_stations_through_indexes() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut db = pg.create_database().await?.connect().await?;
		migrate_online(&mut db).await?;
		for address in 1..=8_u64 {
			let system = json!({
				"id64": address, "name": format!("Plan {address}"),
				"coords": [address, 0, 0], "date": "2026-01-01T00:00:00Z",
				"stations": [{"id": address * 10, "name": "Port", "type": "Orbis",
					"services": ["Vista Genomics"], "updateTime": "2026-01-01T00:00:00Z",
					"landingPads": {"small": 1, "medium": 1, "large": 1}}],
			});
			ingest_spansh_system(&mut db, &system, "station-plan-fixture").await?;
		}
		// The tiny fixture would otherwise favor sequential scans.
		sqlx::query("SET enable_seqscan=off")
			.execute(&mut db)
			.await?;
		let with_xz = plan(&mut db).await?;
		assert!(with_xz.contains("galaxy_system_x"), "{with_xz}");
		assert!(with_xz.contains("galaxy_station_address"), "{with_xz}");
		sqlx::query("DROP INDEX edda_galaxy.galaxy_system_xz")
			.execute(&mut db)
			.await?;
		let xy_only = plan(&mut db).await?;
		assert!(xy_only.contains("galaxy_system_xy"), "{xy_only}");
		assert!(xy_only.contains("galaxy_station_address"), "{xy_only}");
		let query = serde_json::from_value(json!({"services": ["Vista Genomics"]}))?;
		assert_eq!(
			super::find_station(&mut db, &query, [0.0; 3]).await?["results"]
				.as_array()
				.map(Vec::len),
			Some(8)
		);
		sqlx::query("SET edda.galaxy_layout='tiered-v1'")
			.execute(&mut db)
			.await?;
		assert!(
			super::find_station(&mut db, &query, [0.0; 3])
				.await
				.is_err()
		);
		pg.stop().await?;
		Ok(())
	}
}
