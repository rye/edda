#![cfg(unix)]
//! Systems by name and area in a PostgreSQL server of the test's own. It has only
//! the `galaxy` schema, so nothing here can read other tables.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	names::{Naming, address_of, generated_name, naming},
	spansh,
};
use edd_galaxy_search::{
	Listed, Near, SearchError, SystemSearch, WHOLE_GALAXY, find_by_name, find_in_area,
	find_systems, is_ready, locate, read_system,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::Duration;

/// More than a search has for the public, because test machines can be slow.
const TIME: Duration = Duration::from_secs(20);

/// An address, a name and a position.
type System = (SystemAddress, String, [f64; 3]);

async fn galaxy(
	server: &IsolatedPostgres,
	systems: &[System],
) -> Result<(IsolatedDatabase, PgConnection)> {
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	let reports = systems
		.iter()
		.map(|(address, name, [x, y, z])| {
			let system = json!({
				"id64": address.get(), "name": name, "date": "2026-01-02T00:00:00Z",
				"coords": {"x": x, "y": y, "z": z},
			});
			spansh::read(system.to_string().as_bytes())
		})
		.collect::<Result<Vec<_>, _>>()?;
	Writer::new(database.connect().await?)
		.await?
		.reports(reports)
		.await?;
	// The test asks for more than the service may: every search has to find its way
	// in a table whose size the server knows.
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut db)
		.await?;
	Ok((database, db))
}

/// A system with a generated name, in the middle of its cube.
fn generated(name: &str) -> Result<System> {
	let address = address_of(name).context("a generated name")?;
	assert_ne!(naming(address, name), Naming::Own, "{name}");
	let cube = address.cube();
	let at = cube.corner_ly().map(|low| low + cube.edge_ly() / 2.0);
	Ok((address, name.into(), at))
}

fn names(listed: &Listed) -> Vec<&str> {
	listed
		.systems
		.iter()
		.filter_map(|system| system["name"].as_str())
		.collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn names_are_found_by_their_start() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let sol = SystemAddress::new(10_477_373_803).context("an address")?;
	let own = |number: u64, name: &str, at: [f64; 3]| {
		let cube = Cube::new(7, [39, 32, 18]).unwrap();
		(
			SystemAddress::from_parts(cube, number).unwrap(),
			name.to_owned(),
			at,
		)
	};
	let mut systems = vec![
		(sol, "Sol".into(), [0.0; 3]),
		own(900, "Solati", [60.0, 5.0, 20.0]),
		own(901, "100% Solid_State", [61.0, 5.0, 20.0]),
		own(902, "1000 Suns", [62.0, 5.0, 20.0]),
		// Somebody gave these a name that looks like the others of the sector.
		own(903, "Wregoe Prime", [63.0, 5.0, 20.0]),
		own(904, "Twin", [64.0, 5.0, 20.0]),
		own(905, "Twin", [65.0, 5.0, 20.0]),
	];
	for name in [
		"Wregoe AA-A h0",
		"Wregoe AA-A h1",
		"Wregoe AA-A h12",
		"Wregoe AA-A h125",
		"Wregoe AA-A h99999",
		"Wregoe BC-D d12-0",
		"Wregoe BC-D d12-3",
		"Eol Prou AA-A h7",
		"Col 359 Sector IL-V c3-9",
		"Col 359 Sector IL-V c3-7",
		"Col 285 Sector AB-C b1-0",
	] {
		systems.push(generated(name)?);
	}
	let (_database, mut db) = galaxy(&server, &systems).await?;
	let db = &mut db;
	assert!(is_ready(db).await?);

	for (prefix, expected) in [
		("sol", &["Sol", "Solati"][..]),
		("SOLA", &["Solati"]),
		(" 100% ", &["100% Solid_State"]),
		("100% Solid_", &["100% Solid_State"]),
		("100%_", &[]),
		("\\", &[]),
		("tWiN", &["Twin", "Twin"]),
		(
			"wregoe",
			&[
				"Wregoe AA-A h0",
				"Wregoe AA-A h1",
				"Wregoe AA-A h12",
				"Wregoe AA-A h125",
				"Wregoe AA-A h99999",
				"Wregoe BC-D d12-0",
				"Wregoe BC-D d12-3",
				"Wregoe Prime",
			],
		),
		("wregoe p", &["Wregoe Prime"]),
		("Wregoe b", &["Wregoe BC-D d12-0", "Wregoe BC-D d12-3"]),
		("Wregoe bc", &["Wregoe BC-D d12-0", "Wregoe BC-D d12-3"]),
		(
			"WREGOE BC-D D1",
			&["Wregoe BC-D d12-0", "Wregoe BC-D d12-3"],
		),
		("wregoe bc-d d12-3", &["Wregoe BC-D d12-3"]),
		(
			"Wregoe AA-A h1",
			&["Wregoe AA-A h1", "Wregoe AA-A h12", "Wregoe AA-A h125"],
		),
		// Its number is far from those that are worth a guess.
		("Wregoe AA-A h9", &["Wregoe AA-A h99999"]),
		("Wregoe AA-A h2", &[]),
		("eol", &["Eol Prou AA-A h7"]),
		(
			"col",
			&[
				"Col 285 Sector AB-C b1-0",
				"Col 359 Sector IL-V c3-7",
				"Col 359 Sector IL-V c3-9",
			],
		),
		(
			"col 359 sector il",
			&["Col 359 Sector IL-V c3-7", "Col 359 Sector IL-V c3-9"],
		),
		("Col 359 Sector IL-V c3-9", &["Col 359 Sector IL-V c3-9"]),
		("Nowhere at all", &[]),
	] {
		let found = find_by_name(db, prefix, 50, TIME).await?;
		assert_eq!(names(&found), expected, "{prefix}");
		assert!(found.search_complete, "{prefix}");
	}

	limits_and_refusals(db).await
}

async fn limits_and_refusals(db: &mut PgConnection) -> Result<()> {
	// The answer says that there are more, and starts with the first.
	let first = find_by_name(db, "Wregoe AA-A h1", 2, TIME).await?;
	assert_eq!(names(&first), ["Wregoe AA-A h1", "Wregoe AA-A h12"]);
	assert!(!first.search_complete);
	let in_no_time = find_by_name(db, "sol", 5, Duration::ZERO).await?;
	assert!(in_no_time.systems.is_empty() && !in_no_time.search_complete);

	let row = find_by_name(db, "Sol", 1, TIME).await?.systems.remove(0);
	assert_eq!(
		row,
		json!({"address": "10477373803", "name": "Sol", "position_ly": [0, 0, 0],
			"updated_at": "2026-01-02T00:00:00+00:00"})
	);
	for (prefix, limit) in [("", 5), ("  ", 5), ("a\0", 5), ("Sol", 0), ("Sol", 101)] {
		let refused = find_by_name(db, prefix, limit, TIME).await.unwrap_err();
		assert!(matches!(refused, SearchError::Refused(_)), "{prefix:?}");
	}
	// The index is missing until an operator has built it.
	sqlx::query("DROP INDEX galaxy.system_region")
		.execute(&mut *db)
		.await?;
	assert_eq!(find_by_name(db, "col 2", 5, TIME).await?.systems.len(), 1);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_name_means_the_system_that_has_it() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let cube = Cube::new(7, [39, 32, 18]).context("a cube")?;
	let address = |number| SystemAddress::from_parts(cube, number).unwrap();
	let systems = [
		(address(3), "Lonely".to_owned(), [3.0, 0.0, 0.0]),
		(address(4), "Wregoe AA-A h6".to_owned(), [4.0, 0.0, 0.0]),
		// The address that the next name spells has a name of its own.
		(address(7), "Own".to_owned(), [7.0, 0.0, 0.0]),
		(address(8), "Wregoe AA-A h7".to_owned(), [8.0, 0.0, 0.0]),
	];
	let (_database, mut db) = galaxy(&server, &systems).await?;
	let db = &mut db;
	for (text, number) in [
		("wregoe aa-a h7", 8),
		("  own  ", 7),
		("wregoe aa-a h3", 3),
		(&*address(4).to_string(), 4),
	] {
		let place = locate(db, text).await?.context("a system")?;
		assert_eq!(place.address, address(number), "{text}");
	}
	for absent in ["missing", "-1", "36028797018963968", "18446744073709551616"] {
		assert_eq!(locate(db, absent).await?, None, "{absent}");
	}
	Ok(())
}

/// Numbers that look random and are the same each time.
fn numbers() -> impl FnMut(u64) -> u64 {
	let mut state = 7_u64;
	move |below| {
		state = state
			.wrapping_mul(6_364_136_223_846_793_005)
			.wrapping_add(1_442_695_040_888_963_407);
		(state >> 33) % below
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn searches_find_the_same_as_a_full_scan() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut random = numbers();
	let systems = random_systems(&mut random)?;
	let (_database, mut db) = galaxy(&server, &systems).await?;
	names_like_a_full_scan(&mut db, &systems, &mut random).await?;
	areas_like_a_full_scan(&mut db, &systems).await
}

fn random_systems(random: &mut impl FnMut(u64) -> u64) -> Result<Vec<System>> {
	let mut systems: Vec<System> = Vec::new();
	while systems.len() < 3000 {
		// Sectors around Sol, where the names of regions are too.
		let size = u8::try_from(random(8))?;
		let mut low = [37, 30, 17].map(|sector: u16| sector << (7 - size));
		for at in &mut low {
			*at += u16::try_from(random(4 << (7 - size)))?;
		}
		let cube = Cube::new(size, low).context("a cube")?;
		let address = SystemAddress::from_parts(cube, random(30)).context("an address")?;
		let Some(name) = generated_name(address, None) else {
			continue;
		};
		let at = cube.corner_ly().map(|low| {
			let steps = u32::try_from(random(u64::from(320_u32 << size))).unwrap_or_default();
			low + f64::from(steps) / 32.0
		});
		let name = match systems.len() % 10 {
			0 => format!("{} {}", &name[..3], systems.len()),
			_ => name,
		};
		if systems.iter().all(|(known, ..)| *known != address) {
			systems.push((address, name, at));
		}
	}
	Ok(systems)
}

async fn names_like_a_full_scan(
	db: &mut PgConnection,
	systems: &[System],
	random: &mut impl FnMut(u64) -> u64,
) -> Result<()> {
	let mut found_most = 0;
	for index in 0..150 {
		let name = &systems[(index * 17) % systems.len()].1;
		// Too many empty sectors start with one or two letters.
		let length = 3 + usize::try_from(random(name.len() as u64 - 2))?;
		let prefix = name[..length].trim().to_uppercase();
		let mut expected: Vec<_> = systems
			.iter()
			.filter(|(_, name, _)| name.to_uppercase().starts_with(&prefix))
			.map(|(_, name, _)| name.to_lowercase())
			.collect();
		expected.sort_unstable();
		let found = find_by_name(db, &prefix, 100, TIME).await?;
		assert_eq!(found.search_complete, expected.len() <= 100, "{prefix}");
		let found: Vec<_> = names(&found)
			.iter()
			.map(|name| name.to_lowercase())
			.collect();
		if expected.len() <= 100 {
			assert_eq!(found, expected, "{prefix}");
			found_most = found_most.max(found.len());
		} else {
			assert_eq!(found.len(), 100, "{prefix}");
			assert!(found.iter().all(|name| expected.contains(name)), "{prefix}");
			assert!(found.is_sorted(), "{prefix}");
		}
	}
	assert!(found_most > 10, "{found_most}");
	Ok(())
}

async fn areas_like_a_full_scan(db: &mut PgConnection, systems: &[System]) -> Result<()> {
	for (index, width) in [0.1, 20.0, 200.0, 700.0, 3000.0, 9000.0, 1.0e9]
		.into_iter()
		.cycle()
		.take(70)
		.enumerate()
	{
		let [x, _, z] = systems[index * 11].2;
		let area = [
			x - width * 0.25,
			z - width * 0.5,
			x + width * 0.75,
			z + width * 0.5,
		];
		let center = [
			f64::midpoint(area[0].max(-65_535.0), area[2].min(65_535.0)),
			f64::midpoint(area[1].max(-65_535.0), area[3].min(65_535.0)),
		];
		let mut expected: Vec<_> = systems
			.iter()
			.filter(|(_, _, [x, _, z])| {
				(area[0]..=area[2]).contains(x) && (area[1]..=area[3]).contains(z)
			})
			.map(|(address, _, [x, y, z])| {
				let distance = (x - center[0]).powi(2) + y.powi(2) + (z - center[1]).powi(2);
				(distance, address.to_i64())
			})
			.collect();
		expected.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
		let limit = 1 + index % 100;
		let found = find_in_area(db, area, limit, TIME).await?;
		assert_eq!(found.search_complete, expected.len() <= limit, "{area:?}");
		let found: Vec<_> = found
			.systems
			.iter()
			.map(|system| system["address"].as_str().unwrap_or_default().to_owned())
			.collect();
		let expected: Vec<_> = expected
			.iter()
			.take(limit)
			.map(|(_, address)| address.to_string())
			.collect();
		assert_eq!(found, expected, "{area:?}");
	}
	for area in [
		[4.0, 0.0, -4.0, 9.0],
		[0.0, 0.0, 0.0, 9.0],
		[f64::NAN, 0.0, 1.0, 1.0],
	] {
		let refused = find_in_area(db, area, 5, TIME).await.unwrap_err();
		assert!(matches!(refused, SearchError::Refused(_)));
	}
	let nothing = find_in_area(db, [60_000.0, 0.0, 99_999.0, 9.0], 5, TIME).await?;
	assert_eq!(nothing.systems, [] as [Value; 0]);
	assert!(nothing.search_complete);
	Ok(())
}

/// How often the table of systems was read from end to end, and how many of its
/// rows were read through indexes.
async fn reads(db: &mut PgConnection) -> Result<(i64, i64)> {
	sqlx::query("SELECT pg_stat_force_next_flush()")
		.execute(&mut *db)
		.await?;
	Ok(sqlx::query_as(
		"SELECT seq_scan, idx_tup_fetch FROM pg_stat_all_tables
		WHERE relid = 'galaxy.system'::regclass",
	)
	.fetch_one(db)
	.await?)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn searches_read_little_of_a_full_sector() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let (_database, mut db) = galaxy(&server, &[]).await?;
	let db = &mut db;
	let mut random = numbers();
	let (mut addresses, mut places) = (Vec::new(), [const { Vec::new() }; 3]);
	for number in 0..60_000_u64 {
		// Nine of ten systems are in one sector.
		let sector: u16 = if number % 10 == 0 { 40 } else { 39 };
		let size = 3 + u8::try_from(random(2))?;
		let cube = [sector, 32, 18].map(|at: u16| at << (7 - size));
		let cube = cube.map(|at| at + u16::try_from(random(1 << (7 - size))).unwrap_or_default());
		let cube = Cube::new(size, cube).context("a cube")?;
		let address = SystemAddress::from_parts(cube, number).context("an address")?;
		addresses.push(address.to_i64());
		for (list, low) in places.iter_mut().zip(cube.corner_ly()) {
			list.push(low + cube.edge_ly() * 0.4);
		}
	}
	let [x, y, z] = places;
	sqlx::query("SET statement_timeout = 0")
		.execute(&mut *db)
		.await?;
	sqlx::query(
		"INSERT INTO galaxy.system (address, x, y, z, updated_at)
		SELECT *, now() FROM unnest($1::bigint[], $2::real[], $3::real[], $4::real[])",
	)
	.bind(addresses)
	.bind(x)
	.bind(y)
	.bind(z)
	.execute(&mut *db)
	.await?;
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut *db)
		.await?;
	let (scans, mut before) = reads(db).await?;
	// Enough systems for an answer are soon found, and a text that allows few cubes
	// reads only those.
	for (prefix, count, most) in [
		("Wregoe", 50, 500),
		("Wregoe A", 50, 2_000),
		("Wregoe AA", 50, 20_000),
		("Wregoe AB-A d", 0, 500),
		("Wregoe AB-A d1", 0, 500),
		("Nowhere", 0, 0),
	] {
		let found = find_by_name(db, prefix, 50, TIME).await?;
		assert_eq!(found.systems.len(), count, "{prefix}");
		let (_, after) = reads(db).await?;
		assert!(after - before <= most, "{prefix} read {}", after - before);
		before = after;
	}
	for width in [100.0, 1000.0] {
		let area = [0.0, -900.0, width, width - 900.0];
		let found = find_in_area(db, area, 50, TIME).await?;
		assert_eq!(found.systems.len(), 50);
		let (_, after) = reads(db).await?;
		assert!(after - before <= 5_000, "{width} read {}", after - before);
		before = after;
	}
	assert_eq!(reads(db).await?.0, scans);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_search_near_a_point_takes_names_and_ages() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let (_database, mut db) = galaxy(&server, &[generated("Wregoe AA-A h3")?]).await?;
	let db = &mut db;
	// More than are looked up by name, one for each light-year.
	sqlx::query(
		"INSERT INTO galaxy.system (address, x, y, z, name, body_count, updated_at)
		SELECT 1000 + n, n, 0, 0, 'Crowd ' || n, n % 100, now() - make_interval(hours => n)
		FROM generate_series(1, 1500) AS n
		UNION ALL VALUES (1, 40000, 0, 0, 'Crown', 5, now() - interval '9 hours'),
			(2, 1, 0, 0, 'Crowned', NULL, NULL),
			(3, 2, 0, 0, 'Crowns', 0, now() + interval '2 days')",
	)
	.execute(&mut *db)
	.await?;
	let everywhere = Near::new([0.0; 3], WHOLE_GALAXY, 3).unwrap();
	let starts_with = |prefix: &str| SystemSearch {
		name_prefix: Some(prefix.into()),
		..SystemSearch::default()
	};
	for (search, radius_ly, expected) in [
		(
			starts_with("CROWN"),
			WHOLE_GALAXY,
			&["Crowned", "Crowns", "Crown"][..],
		),
		(starts_with("crown"), 100.0, &["Crowned", "Crowns"]),
		(starts_with("wregoe aa"), WHOLE_GALAXY, &["Wregoe AA-A h3"]),
		// The nearest of too many to look up by name.
		(
			starts_with("crowd"),
			WHOLE_GALAXY,
			&["Crowd 1", "Crowd 2", "Crowd 3"],
		),
		(
			SystemSearch {
				max_bodies: Some(5),
				..starts_with("crown")
			},
			WHOLE_GALAXY,
			&["Crowns", "Crown"],
		),
		// Nobody has reported from Crowned, and the report from Crowns is of no use.
		(
			SystemSearch {
				max_age_hours: Some(10),
				..starts_with("crown")
			},
			WHOLE_GALAXY,
			&["Crown"],
		),
		(
			SystemSearch {
				min_age_hours: Some(1),
				..starts_with("crown")
			},
			WHOLE_GALAXY,
			&["Crown"],
		),
		(
			SystemSearch {
				min_age_hours: Some(700),
				max_bodies: Some(50),
				..SystemSearch::default()
			},
			WHOLE_GALAXY,
			&["Crowd 700", "Crowd 701", "Crowd 702"],
		),
	] {
		let near = everywhere.with_radius(radius_ly).unwrap();
		let found = find_systems(db, &search, &near, TIME).await?;
		let found_names: Vec<_> = found
			.rows
			.iter()
			.filter_map(|row| row["name"].as_str())
			.collect();
		assert_eq!(found_names, expected, "{search:?}");
		assert!(found.search_complete, "{search:?}");
	}
	for impossible in [
		starts_with(" "),
		SystemSearch {
			min_bodies: Some(5),
			max_bodies: Some(4),
			..SystemSearch::default()
		},
	] {
		let refused = find_systems(db, &impossible, &everywhere, TIME).await;
		assert!(matches!(refused, Err(SearchError::Refused(_))));
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_large_system_address_survives_the_sql_and_json_boundaries() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let address = SystemAddress::new((1 << 55) - 1).context("a system address")?;
	let (_database, mut db) = galaxy(
		&server,
		&[(address, "Large Address".into(), [1.0, 2.0, 3.0])],
	)
	.await?;
	let place = locate(&mut db, &address.to_string())
		.await?
		.context("a place")?;
	assert_eq!(place.address, address);
	assert_eq!(place.position_ly, [1.0, 2.0, 3.0]);
	let detail = read_system(&mut db, place.address)
		.await?
		.context("system detail")?;
	assert_eq!(detail["address"], address.to_string());
	assert_eq!(detail["name"], "Large Address");
	assert_eq!(
		read_system(&mut db, SystemAddress::new(address.get() - 1).unwrap()).await?,
		None
	);
	Ok(())
}
