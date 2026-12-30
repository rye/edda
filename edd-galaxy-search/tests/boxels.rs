#![cfg(unix)]
//! Gaps in the numbers of boxels, in a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::{Context, Result, bail};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	eddn,
	names::{address_of, cube_name, cube_of},
	report::SystemReport,
	spansh,
};
use edd_galaxy_search::{
	Bounds, GapSearch, Gaps, NameBasis, SearchError, SizeClass, Stop, find_gaps, is_ready,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::json;
use sqlx::PgConnection;
use std::time::Duration;

/// More than a search has for the public, because test machines can be slow.
const TIME: Duration = Duration::from_secs(20);

async fn galaxy(
	server: &IsolatedPostgres,
	reports: Vec<SystemReport>,
) -> Result<(IsolatedDatabase, PgConnection)> {
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	Writer::new(database.connect().await?)
		.await?
		.reports(reports)
		.await?;
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut db)
		.await?;
	Ok((database, db))
}

fn middle(cube: Cube) -> [f64; 3] {
	cube.corner_ly().map(|low| low + cube.edge_ly() / 2.0)
}

/// A report from a system, in the middle of its cube.
fn visited(address: SystemAddress, name: &str) -> Result<SystemReport> {
	let [x, y, z] = middle(address.cube());
	let system = json!({
		"id64": address.get(), "name": name, "date": "2026-01-02T00:00:00Z",
		"coords": {"x": x, "y": y, "z": z},
	});
	spansh::read(system.to_string().as_bytes())
}

fn generated(name: &str) -> Result<SystemReport> {
	visited(address_of(name).context("a generated name")?, name)
}

/// A route that somebody plotted through some systems.
fn route(names: &[&str]) -> Result<Vec<SystemReport>> {
	let hops: Vec<_> = names
		.iter()
		.map(|name| {
			let address = address_of(name).unwrap();
			json!({"StarSystem": name, "SystemAddress": address.get(),
				"StarPos": middle(address.cube()), "StarClass": "G"})
		})
		.collect();
	let envelope = json!({
		"$schemaRef": "https://eddn.edcd.io/schemas/navroute/1",
		"header": {"gameversion": "4.5.0.0", "uploaderID": "synthetic", "softwareName": "synthetic", "softwareVersion": "1",
			"gatewayTimestamp": "2026-01-02T00:00:00Z"},
		"message": {"timestamp": "2026-01-02T00:00:00Z", "event": "NavRoute", "Route": hops},
	});
	match eddn::read(envelope.to_string().as_bytes())? {
		eddn::Message::Systems(reports) => Ok(reports),
		_ => bail!("not a route"),
	}
}

fn boxel(name: &str) -> GapSearch {
	GapSearch {
		boxel: Some(name.into()),
		..GapSearch::default()
	}
}

fn names(gaps: &Gaps) -> Vec<&str> {
	gaps.boxels
		.iter()
		.flat_map(|boxel| &boxel.candidates)
		.filter_map(|candidate| candidate.proposed_names.first())
		.map(String::as_str)
		.collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn large_boxels_report_the_limit_even_when_the_first_batch_is_empty() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let reports = vec![
		generated("Wregoe AA-A h2048")?,
		generated("Wregoe AA-A h4096")?,
	];
	let (_database, mut db) = galaxy(&server, reports).await?;
	let gaps = find_gaps(&mut db, &boxel("Wregoe AA-A h"), TIME).await?;
	assert_eq!(gaps.boxels[0].evidence.highest_number, Some(2048));
	assert_eq!(gaps.boxels[0].candidates[0].number, 0);
	assert_eq!(gaps.limited_size_classes, [SizeClass::H]);
	assert!(!gaps.search_complete);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn gaps_are_numbers_without_any_record() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let four = address_of("Wregoe BC-D d12-4").context("an address")?;
	let mut reports = Vec::new();
	for name in [
		"Wregoe BC-D d12-0",
		"Wregoe BC-D d12-1",
		"Wregoe BC-D d12-3",
		"Wregoe BC-D d12-7",
		// Large boxels are looked up instead of read from the map.
		"Wregoe AA-A h1",
		"Wregoe AA-A h3",
		"Col 359 Sector IL-V c3-1",
	] {
		reports.push(generated(name)?);
	}
	reports.push(visited(four, "Somebody's Rest")?);
	reports.extend(route(&["Wregoe BC-D d12-5", "Wregoe BC-D d12-1"])?);
	// The neighbor has the numbers that are missing here.
	let [x, y, z] = four.cube().position();
	let neighbor = Cube::new(3, [x, y + 1, z]).context("a cube")?;
	let neighbor = cube_name(neighbor, None).context("a name")?;
	for number in [0, 1, 2] {
		reports.push(generated(&format!("{neighbor}{number}"))?);
	}
	let (_database, mut db) = galaxy(&server, reports).await?;
	let db = &mut db;
	assert!(is_ready(db).await?);

	let expected = ["Wregoe BC-D d12-2", "Wregoe BC-D d12-6"];
	for name in [
		"Wregoe BC-D d12-",
		"wregoe bc-d D12-",
		"Wregoe BC-D d12-99",
		"somebody's rest",
		&*four.to_string(),
	] {
		let gaps = find_gaps(db, &boxel(name), TIME).await?;
		assert_eq!(names(&gaps), expected, "{name}");
		assert!(gaps.search_complete);
		let evidence = &gaps.boxels[0].evidence;
		assert_eq!(evidence.known_systems, 6);
		assert_eq!((evidence.own_names, evidence.undated), (1, 1));
		assert_eq!(evidence.highest_number, Some(7));
		assert_eq!(evidence.names, NameBasis::Reported);
	}
	let whole = find_gaps(db, &boxel(&neighbor), TIME).await?;
	assert_eq!(names(&whole), [] as [&str; 0]);
	assert_eq!(whole.finished.known_systems, 3);
	let large = find_gaps(db, &boxel("Wregoe AA-A h"), TIME).await?;
	assert_eq!(names(&large), ["Wregoe AA-A h0", "Wregoe AA-A h2"]);
	assert!(large.boxels[0].evidence.highest_is_minimum);
	let region = find_gaps(db, &boxel("Col 359 Sector IL-V c3-"), TIME).await?;
	assert_eq!(names(&region), ["Col 359 Sector IL-V c3-0"]);
	let nobody = find_gaps(db, &boxel("Eol Prou AA-A g"), TIME).await?;
	assert_eq!(nobody.boxels[0].evidence.highest_number, None);
	assert_eq!(names(&nobody), [] as [&str; 0]);

	// The candidates are not in the records afterwards.
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
		.fetch_one(&mut *db)
		.await?;
	assert_eq!(count, 12);
	bounded(db, four.cube()).await?;
	refusals(db).await
}

/// The same boxels from bounds that cut through them.
async fn bounded(db: &mut PgConnection, cube: Cube) -> Result<()> {
	let [x, y, z] = middle(cube);
	let request = GapSearch {
		bounds: Some(Bounds {
			low_ly: [x - 1.0, y - 1.0, z - 1.0],
			high_ly: [x + 1.0, y + 1.0, z + 1.0],
		}),
		..GapSearch::default()
	};
	let gaps = find_gaps(db, &request, TIME).await?;
	let expected = [
		"Wregoe BC-D d12-2",
		"Wregoe BC-D d12-6",
		"Wregoe AA-A h0",
		"Wregoe AA-A h2",
	];
	assert_eq!(names(&gaps), expected);
	assert_eq!(gaps.finished.boxels, 2);
	assert!(!gaps.search_complete);
	assert_eq!(gaps.limited_size_classes, [SizeClass::G, SizeClass::H]);

	// One at a time, the pages give the same.
	let mut paged = GapSearch {
		limit: Some(1),
		..request.clone()
	};
	let mut found = Vec::new();
	for page in 1..=expected.len() {
		let gaps = find_gaps(db, &paged, TIME).await?;
		found.extend(names(&gaps).into_iter().map(str::to_owned));
		let is_last = page == expected.len();
		assert_eq!(gaps.stopped_by, (!is_last).then_some(Stop::Limit));
		paged.continue_at = gaps.continue_at;
		assert_eq!(paged.continue_at.is_none(), is_last);
	}
	assert_eq!(found, expected);

	let small = GapSearch {
		size_classes: vec![SizeClass::A, SizeClass::D],
		..request.clone()
	};
	let small = find_gaps(db, &small, TIME).await?;
	assert_eq!(names(&small), expected[..2]);
	assert!(small.search_complete);
	assert_eq!(small.limited_size_classes, [] as [SizeClass; 0]);

	// Without any time nothing is known, and nothing is a gap.
	let gaps = find_gaps(db, &request, Duration::ZERO).await?;
	assert_eq!(names(&gaps), [] as [&str; 0]);
	assert!(!gaps.search_complete);
	Ok(())
}

async fn refusals(db: &mut PgConnection) -> Result<()> {
	let bounds = Some(Bounds {
		low_ly: [0.0; 3],
		high_ly: [10.0; 3],
	});
	for impossible in [
		GapSearch::default(),
		boxel("Nowhere at all"),
		boxel(""),
		boxel("18446744073709551615"),
		GapSearch {
			bounds,
			..boxel("Wregoe AA-A h")
		},
		GapSearch {
			size_classes: vec![SizeClass::H],
			..boxel("Wregoe AA-A h")
		},
		GapSearch {
			limit: Some(101),
			..boxel("Wregoe AA-A h")
		},
		GapSearch {
			continue_at: Some("0".into()),
			..boxel("Wregoe AA-A h")
		},
	] {
		let refused = find_gaps(db, &impossible, TIME).await;
		assert!(
			matches!(refused, Err(SearchError::Refused(_))),
			"{impossible:?}"
		);
	}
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
async fn a_boxel_in_a_full_sector_reads_little() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let (_database, mut db) = galaxy(&server, Vec::new()).await?;
	let db = &mut db;
	let cube = cube_of("Wregoe BC-D d12-").context("a cube")?;
	// A sector with 200,000 systems of one size class, 49 in each boxel. Every
	// seventh number is missing.
	let (mut addresses, mut places) = (Vec::new(), [const { Vec::new() }; 3]);
	let first = cube.sector().cube().position().map(|at| at << 4);
	for index in 0..16_u16.pow(3) {
		let offset = [index % 16, index / 16 % 16, index / 256];
		let position = std::array::from_fn(|axis| first[axis] + offset[axis]);
		let cube = Cube::new(3, position).context("a cube")?;
		for number in (0..57).filter(|number| number % 7 != 0) {
			let address = SystemAddress::from_parts(cube, number).context("an address")?;
			addresses.push(address.to_i64());
			for (list, at) in places.iter_mut().zip(middle(cube)) {
				list.push(at);
			}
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
	let (scans, before) = reads(db).await?;
	let gaps = find_gaps(db, &boxel("Wregoe BC-D d12-"), TIME).await?;
	let numbers: Vec<_> = gaps.boxels[0]
		.candidates
		.iter()
		.map(|candidate| candidate.number)
		.collect();
	assert_eq!(numbers, [0, 7, 14, 21, 28, 35, 42, 49]);
	let (_, after) = reads(db).await?;
	// The cells around the boxel reach into its 26 neighbors at most.
	assert!(after - before <= 27 * 49 + 100, "read {}", after - before);

	// Large boxels need only lookups, however many systems are in their space.
	let before = after;
	find_gaps(db, &boxel("Wregoe AA-A h"), TIME).await?;
	let (sequential, after) = reads(db).await?;
	assert!(after - before <= 10, "read {}", after - before);
	assert_eq!(sequential, scans);
	Ok(())
}
