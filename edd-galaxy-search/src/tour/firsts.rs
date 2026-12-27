//! Systems that nobody has scanned, by the public records.
//!
//! Close to Sol there are none left to find. The few without a scan there are locked, or
//! were made up or renamed, and all of them have a name that somebody typed. The game
//! names a star by its sector, such as "Synthuea AB-C d1-2", so far out that is the
//! name of nearly every star that lacks a scan. One without a scan and without such a
//! name is left out. docs/GRAND-TOUR.md
use crate::{
	Near,
	near::{Shell, run},
	system::evidence,
};
use anyhow::Result;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::time::Duration;

/// The end of a name that the game made.
const MADE_NAME: &str = " [A-Z]{2}-[A-Z] [a-h][0-9]";

/// The nearest systems without a star or planet on file and without a number of bodies,
/// except for inhabited ones. Nothing if there was not enough time.
pub(super) async fn find(
	db: &mut PgConnection,
	near: &Near,
	time: Duration,
) -> Result<Option<Vec<Value>>> {
	let shell = Shell::new(near.center, 0.0, near.radius_ly);
	let rows = run(db, statement(&shell, i64::try_from(near.limit)?), time).await?;
	let rows = rows.map(|rows| rows.iter().map(|row| row.try_get("row")).collect());
	Ok(rows.transpose()?)
}

fn statement(shell: &Shell, limit: i64) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::new(format!(
		"SELECT jsonb_build_object(
				'address', f.address::text,
				'name', galaxy.system_name(f.address, f.region, f.name),
				'position_ly', jsonb_build_array(f.x, f.y, f.z),
				'updated_at', f.updated_at,
				'catalog', {}) AS row
			FROM (SELECT s.*, ",
		evidence("f"),
	));
	shell.distance(&mut query, "s");
	query.push(" AS distance FROM galaxy.system AS s WHERE ");
	shell.bound(&mut query, "s");
	query.push(
		" AND s.body_count IS NULL AND (s.population > 0) IS NOT TRUE
			AND (s.name IS NULL OR s.name ~ ",
	);
	query.push_bind(MADE_NAME);
	query.push(
		") AND NOT EXISTS (SELECT FROM galaxy.body AS b WHERE b.system_address = s.address AND b.kind IN (2, 3))
			ORDER BY distance, s.address LIMIT ",
	);
	query
		.push_bind(limit)
		.push(") AS f ORDER BY f.distance, f.address");
	query
}
