//! Systems that nobody has scanned, by the public records.
//!
//! Close to Sol there are none left to find. The few without a scan there are locked, or
//! were made up or renamed, and all of them have a name that somebody typed. The game
//! names a star by its sector, such as "Synthuea AB-C d1-2", so far out that is the
//! name of nearly every star that lacks a scan. One without a scan and without such a
//! name is left out. docs/GRAND-TOUR.md
use crate::{
	Near,
	near::{CELL, Shell, cell_at, run},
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

/// How many such systems are in four of the eight map cells around each point, no two of
/// them side by side. It is a quick sample for many points. Nothing if there was not
/// enough time.
pub(super) async fn sample(
	db: &mut PgConnection,
	points: &[[f64; 3]],
	time: Duration,
) -> Result<Option<Vec<usize>>> {
	let (mut places, mut cells) = (Vec::new(), Vec::new());
	for (place, point) in points.iter().enumerate() {
		for corner in [0b000, 0b011, 0b101, 0b110] {
			let side = |axis: usize| f64::from(corner >> axis & 1) - 0.5;
			places.push(i32::try_from(place)?);
			cells.push(cell_at(
				[0, 1, 2].map(|axis| point[axis] + side(axis) * CELL),
			));
		}
	}
	let mut query = QueryBuilder::new("SELECT p.place, count(*) FROM unnest(");
	query
		.push_bind(places)
		.push("::integer[], ")
		.push_bind(cells);
	query.push(
		"::integer[]) AS p (place, cell)
			JOIN galaxy.system AS s ON galaxy.cell(s.x, s.y, s.z) = p.cell WHERE ",
	);
	push_unscanned(&mut query);
	query.push(" GROUP BY p.place");
	let Some(rows) = run(db, query, time).await? else {
		return Ok(None);
	};
	let mut counts = vec![0; points.len()];
	for row in rows {
		let (place, count): (i32, i64) = (row.try_get(0)?, row.try_get(1)?);
		counts[usize::try_from(place)?] = usize::try_from(count)?;
	}
	Ok(Some(counts))
}

/// SQL that is true for a row `s` of `galaxy.system` that nobody has scanned.
fn push_unscanned(query: &mut QueryBuilder<Postgres>) {
	query.push(
		"s.body_count IS NULL AND (s.population > 0) IS NOT TRUE
			AND (s.name IS NULL OR s.name ~ ",
	);
	query.push_bind(MADE_NAME);
	query.push(
		") AND NOT EXISTS (SELECT FROM galaxy.body AS b
			WHERE b.system_address = s.address AND b.kind IN (2, 3))",
	);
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
	query.push(" AND ");
	push_unscanned(&mut query);
	query.push(" ORDER BY distance, s.address LIMIT ");
	query
		.push_bind(limit)
		.push(") AS f ORDER BY f.distance, f.address");
	query
}
