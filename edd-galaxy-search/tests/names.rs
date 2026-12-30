#![cfg(unix)]
//! Stations and bodies by the start of their name, in a server of the test's own.
use anyhow::Result;
use edd_galaxy_model::spansh;
use edd_galaxy_search::{SearchError, find_names};
use edd_galaxy_store::{Writer, install};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::time::Duration;

/// More than the public gets, because test machines can be slow.
const TIME: Duration = Duration::from_secs(20);
const SOL: u64 = 10_477_373_803;
const OTHER: u64 = SOL + (1 << 44);

fn system(address: u64, name: &str, stations: &[(u64, &str)], bodies: &[(u64, &str)]) -> Value {
	let at = "2026-01-02T00:00:00Z";
	let stations: Vec<_> = stations
		.iter()
		.map(|(id, name)| json!({"id": id, "name": name, "type": "Outpost", "updateTime": at}))
		.collect();
	let bodies: Vec<_> = bodies
		.iter()
		.map(|(id, name)| {
			json!({"id64": (id << 55) + address, "bodyId": id, "name": name, "type": "Planet",
				"subType": "Water world", "updateTime": at})
		})
		.collect();
	json!({"id64": address, "name": name, "date": at, "coords": {"x": 0, "y": 0, "z": 0},
		"stations": stations, "bodies": bodies})
}

fn names(rows: &[Value]) -> Vec<&str> {
	rows.iter().filter_map(|row| row["name"].as_str()).collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn stations_and_bodies_are_found_by_their_start() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	let reports = [
		system(
			SOL,
			"Sol",
			&[(1, "Twin Port"), (3, "100% Port"), (4, "Terra Dock")],
			&[(3, "Terra"), (4, "Sol 4"), (5, "Sol 4 a"), (6, "Sol 14")],
		),
		system(
			OTHER,
			"Twin",
			&[(2, "twin port")],
			&[(1, "Twin 1"), (2, "Sol 14 Prime")],
		),
	]
	.iter()
	.map(|system| spansh::read(system.to_string().as_bytes()))
	.collect::<Result<Vec<_>, _>>()?;
	Writer::new(database.connect().await?)
		.await?
		.reports(reports)
		.await?;
	let db = &mut db;

	for (prefix, stations, bodies) in [
		(" TERRA ", &["Terra Dock"][..], &["Terra"][..]),
		("twin", &["Twin Port", "twin port"], &[]),
		("twin 1", &[], &["Twin 1"]),
		("sol 4", &[], &["Sol 4", "Sol 4 a"]),
		("sol 14", &[], &["Sol 14 Prime", "Sol 14"]),
		("Sol 4 A", &[], &["Sol 4 a"]),
		// In a pattern these would stand for anything.
		("100%", &["100% Port"], &[]),
		("%port", &[], &[]),
		("t_in", &[], &[]),
		("nobody", &[], &[]),
	] {
		let found = find_names(db, prefix, 20, TIME).await?;
		assert_eq!(names(&found.stations), stations, "{prefix}");
		assert_eq!(names(&found.bodies), bodies, "{prefix}");
		assert!(found.search_complete, "{prefix}");
	}

	let one = find_names(db, "sol 14", 1, TIME).await?;
	assert_eq!(names(&one.bodies), ["Sol 14 Prime"]);
	assert!(!one.search_complete);
	let found = find_names(db, "twin", 1, TIME).await?;
	assert_eq!(found.stations.len(), 1);
	assert!(!found.search_complete);
	let station = &found.stations[0];
	assert_eq!(station["id"], "1");
	assert_eq!(station["type"], "outpost");
	assert_eq!(
		station["system"],
		json!({"address": SOL.to_string(), "name": "Sol"})
	);
	let body = &find_names(db, "terra", 8, TIME).await?.bodies[0];
	assert_eq!(
		(&body["body_id"], &body["class"]),
		(&json!(3), &json!("water_world"))
	);
	assert!(
		!find_names(db, "twin", 8, Duration::ZERO)
			.await?
			.search_complete
	);

	let long = "x".repeat(257);
	for (prefix, limit) in [
		("t", 8),
		("  ", 8),
		("a\0b", 8),
		(&long, 8),
		("twin", 0),
		("twin", 21),
	] {
		let refused = find_names(db, prefix, limit, TIME).await;
		assert!(
			matches!(refused, Err(SearchError::Refused(_))),
			"{prefix:?}"
		);
	}

	// Whatever the size of the tables, the first rows come from the name indexes.
	sqlx::raw_sql("SET enable_seqscan = off; SET enable_sort = off")
		.execute(&mut *db)
		.await?;
	for (table, index) in [("station", "station_name"), ("body", "body_name")] {
		let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"EXPLAIN SELECT name FROM galaxy.{table} WHERE name IS NOT NULL AND lower(name) LIKE lower('twin%')
			ORDER BY lower(name) USING ~<~ LIMIT 9"
		)))
		.fetch_all(&mut *db)
		.await?;
		assert!(plan.join("\n").contains(index), "{plan:?}");
	}
	Ok(())
}
