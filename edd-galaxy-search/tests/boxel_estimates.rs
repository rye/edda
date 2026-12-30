#![cfg(unix)]
//! Estimates of missing systems from a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::address::{Cube, SystemAddress};
use edd_galaxy_search::{
	Bounds,
	boxel_estimate::{BoxelEstimate, EstimateSearch, Estimates, Outcome, estimate_missing},
};
use edd_galaxy_store::install;
use edd_test_support::IsolatedPostgres;
use sqlx::PgConnection;
use std::time::Duration;

/// More than a search has for the public, because test machines can be slow.
const TIME: Duration = Duration::from_secs(20);
/// A boxel of class d far from the edges of its sector.
const MIDDLE: [u16; 3] = [632, 508, 408];

fn cube(size: u8, position: [u16; 3]) -> Cube {
	Cube::new(size, position).unwrap()
}

/// Adds systems with some numbers of a boxel, all in its middle.
async fn add(db: &mut PgConnection, cube: Cube, numbers: &[u64]) -> Result<()> {
	let addresses: Vec<i64> = numbers
		.iter()
		.map(|&number| SystemAddress::from_parts(cube, number).unwrap().to_i64())
		.collect();
	let [x, y, z] = cube.corner_ly().map(|low| low + cube.edge_ly() / 2.0);
	sqlx::query(
		"INSERT INTO galaxy.system (address, updated_at, x, y, z)
		SELECT address, '2026-01-02T00:00:00Z', $2, $3, $4 FROM unnest($1::bigint[]) AS address",
	)
	.bind(addresses)
	.bind(x)
	.bind(y)
	.bind(z)
	.execute(db)
	.await?;
	Ok(())
}

async fn estimate(db: &mut PgConnection, cube: Cube, time: Duration) -> Result<Estimates> {
	let request = EstimateSearch {
		bounds: Bounds {
			low_ly: cube.corner_ly(),
			high_ly: cube.far_corner_ly(),
		},
		size_class: char::from(b'a' + cube.size()),
	};
	Ok(estimate_missing(db, &request, time).await?)
}

fn only(answer: &Estimates) -> &BoxelEstimate {
	assert_eq!(answer.boxels.len(), 1);
	&answer.boxels[0]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn estimates_come_from_the_neighbors_in_the_store() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	let middle = cube(3, MIDDLE);

	// An empty store gives an answer, but no estimate and no zero.
	let empty = estimate(&mut db, middle, TIME).await?;
	assert!(matches!(only(&empty).outcome, Outcome::Insufficient { .. }));
	assert_eq!(only(&empty).known_systems, Some(0));
	assert_eq!(
		(empty.newest_report_at, empty.read_at.is_some()),
		(None, true)
	);

	// Five of ten systems are known in each neighbor, and more of a class that the
	// model does not use.
	for x in MIDDLE[0] - 4..MIDDLE[0] + 4 {
		for y in MIDDLE[1] - 2..MIDDLE[1] + 2 {
			for z in MIDDLE[2] - 4..MIDDLE[2] + 4 {
				if [x, y, z] != MIDDLE {
					add(&mut db, cube(3, [x, y, z]), &[0, 3, 4, 7, 9]).await?;
					add(&mut db, cube(2, [x * 2, y * 2, z * 2]), &[1, 2, 6]).await?;
				}
			}
		}
	}
	add(&mut db, cube(6, MIDDLE.map(|at| at >> 3)), &[0, 4_000]).await?;
	// On the map this one is in the middle, but its address is in another boxel.
	let far = SystemAddress::from_parts(cube(3, [700, 508, 408]), 5_000).unwrap();
	let [x, y, z] = middle.corner_ly();
	sqlx::query("INSERT INTO galaxy.system (address, x, y, z) VALUES ($1, $2, $3, $4)")
		.bind(far.to_i64())
		.bind(x + 1.0)
		.bind(y + 1.0)
		.bind(z + 1.0)
		.execute(&mut db)
		.await?;
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut db)
		.await?;

	let answer = estimate(&mut db, middle, TIME).await?;
	let hole = only(&answer);
	assert_eq!((hole.known_systems, hole.highest_number), (Some(0), None));
	let Outcome::Estimated(found) = hole.outcome else {
		panic!("no estimate: {hole:?}");
	};
	assert_eq!(
		(found.evidence.neighbors, found.evidence.used_neighbors),
		(146, 146)
	);
	assert!(
		(8.0..13.0).contains(&found.additional.expected),
		"{found:?}"
	);
	assert_eq!(
		answer.newest_report_at.unwrap().to_rfc3339(),
		"2026-01-02T00:00:00+00:00"
	);
	// The same records give the same answer.
	let again = estimate(&mut db, middle, TIME).await?;
	assert_eq!(
		(&again.boxels, again.totals),
		(&answer.boxels, answer.totals)
	);

	// Its own numbers 0, 1, 3 and 5 leave two gaps, which are in the estimate.
	add(&mut db, middle, &[0, 1, 3, 5]).await?;
	let answer = estimate(&mut db, middle, TIME).await?;
	let some = only(&answer);
	assert_eq!(
		(some.known_systems, some.highest_number),
		(Some(4), Some(5))
	);
	assert_eq!(some.numbered_gaps, Some(2));
	let Outcome::Estimated(found) = some.outcome else {
		panic!("no estimate: {some:?}");
	};
	assert!((found.additional.expected - found.beyond_numbers.expected - 2.0).abs() < 1e-9);
	let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(rows, 255 * 8 + 2 + 1 + 4, "an estimate adds no systems");

	// Without the time to read there is no number at all.
	let late = estimate(&mut db, middle, Duration::ZERO).await?;
	assert_eq!(only(&late).outcome, Outcome::Unavailable);
	assert_eq!((only(&late).known_systems, late.read_at), (None, None));
	let mut other = database.connect().await?;
	let mut lock = sqlx::Connection::begin(&mut other).await?;
	sqlx::query("LOCK TABLE galaxy.system IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *lock)
		.await?;
	let blocked = estimate(&mut db, middle, Duration::from_millis(200)).await?;
	assert_eq!(only(&blocked).outcome, Outcome::Unavailable);
	Ok(())
}

/// Every class reads its neighbors from the index of the map and nothing else.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_class_has_an_answer() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	for size in 0..=7_u8 {
		let at = MIDDLE.map(|at| (at << 3) >> size);
		let near = |axis: usize| at[axis] - 1..=at[axis] + 1;
		for x in near(0) {
			for y in near(1) {
				for z in near(2) {
					add(&mut db, cube(size, [x, y, z]), &[0, 1, 2, 3, 4]).await?;
				}
			}
		}
	}
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut db)
		.await?;
	for size in 0..=7 {
		let one = cube(size, MIDDLE.map(|at| (at << 3) >> size));
		let answer = estimate(&mut db, one, TIME).await?;
		let boxel = only(&answer);
		assert_eq!(
			(boxel.known_systems, boxel.numbered_gaps),
			(Some(5), Some(0)),
			"{size}"
		);
		assert!(
			matches!(boxel.outcome, Outcome::Estimated(_)),
			"{size} {boxel:?}"
		);
	}
	Ok(())
}
