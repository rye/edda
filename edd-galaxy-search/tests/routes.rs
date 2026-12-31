#![cfg(unix)]
//! Routes through made-up regions in a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::address::{Cube, SystemAddress};
use edd_galaxy_search::{
	FailedRoute, Itinerary, Place, Route, RouteEnd, RouteRules, RouteStatus, SearchError,
	count_jumps, locate, plot_legs, plot_route,
};
use edd_galaxy_store::install;
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use sqlx::PgConnection;
use std::time::{Duration, Instant};

/// More than a search has for the public, because test machines can be slow.
const TIME: Duration = Duration::from_secs(20);
const G: i16 = 5;
const L: i16 = 8;
const NEUTRON: i16 = 60;

fn place(number: u64, at: [f64; 3]) -> Place {
	let cube = Cube::at(7, at).unwrap();
	Place {
		address: SystemAddress::from_parts(cube, number).unwrap(),
		position_ly: at,
	}
}

/// Adds a system without a name. Without a class nobody reported from it.
async fn add(db: &mut PgConnection, place: Place, class: Option<i16>) -> Result<Place> {
	let [x, y, z] = place.position_ly;
	sqlx::query(
		"INSERT INTO galaxy.system (address, x, y, z, star_class, updated_at)
		VALUES ($1, $2, $3, $4, $5, CASE WHEN $5 IS NOT NULL THEN '2026-01-02T00:00:00Z'::timestamptz END)",
	)
	.bind(place.address.to_i64())
	.bind(x)
	.bind(y)
	.bind(z)
	.bind(class)
	.execute(db)
	.await?;
	Ok(place)
}

async fn start() -> Result<(IsolatedPostgres, IsolatedDatabase, PgConnection)> {
	let server = IsolatedPostgres::start().await?;
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	Ok((server, database, db))
}

fn itinerary(route: &Route) -> &Itinerary {
	&route.found().unwrap().itinerary
}

fn failed(route: &Route) -> &FailedRoute {
	route.failure().unwrap()
}

fn jump_count(route: &Route) -> Option<usize> {
	route.found().map(|found| found.itinerary.jumps())
}

fn along(route: &Route) -> Vec<f64> {
	itinerary(route)
		.stops()
		.iter()
		.map(|stop| stop.position_ly[0])
		.collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_route_goes_through_reported_systems() -> Result<()> {
	let (_server, database, mut db) = start().await?;
	let from = add(&mut db, place(1, [0.0; 3]), Some(L)).await?;
	let to = add(&mut db, place(2, [100.0, 0.0, 0.0]), Some(L)).await?;
	// The straight way needs fuel, and the way around has it.
	for (number, at, class) in [
		(3, [30.0, 0.0, 0.0], Some(L)),
		(4, [65.0, 0.0, 0.0], None),
		(5, [25.0, 25.0, 0.0], Some(G)),
		(6, [50.0, 30.0, 0.0], Some(G)),
		(7, [75.0, 25.0, 0.0], Some(NEUTRON)),
	] {
		add(&mut db, place(number, at), class).await?;
	}
	let plain = RouteRules::new(37.0);
	let route = plot_route(&mut db, from, to, &plain, TIME).await?;
	assert_eq!(route.status(), RouteStatus::Found);
	assert_eq!(along(&route), [0.0, 30.0, 65.0, 100.0]);
	assert_eq!(
		(jump_count(&route), route.evidence().fewest_possible_jumps),
		(Some(3), 3)
	);
	assert!(route.found().is_some_and(|found| found.is_fewest));
	assert_eq!(itinerary(&route).distance_ly(), 100.0);
	let jumps: Vec<_> = itinerary(&route)
		.stops()
		.iter()
		.map(|stop| stop.jump_ly)
		.collect();
	assert_eq!(jumps, [None, Some(30.0), Some(35.0), Some(35.0)]);
	// Only a plotted route knows the third stop: no class, no fuel, no date.
	let unknown = &itinerary(&route).stops()[2];
	assert_eq!((unknown.scoopable, unknown.updated_at), (None, None));
	assert_eq!(unknown.star_class, None);
	assert_eq!(itinerary(&route).stops()[1].scoopable, Some(false));
	assert_eq!(
		itinerary(&route).stops()[1].star_class.as_deref(),
		Some("L")
	);
	assert_eq!(route.found().unwrap().jumps_since_fuel, None);

	let fuel = RouteRules {
		scoopable_every: Some(2),
		..plain.clone()
	};
	let route = plot_route(&mut db, from, to, &fuel, TIME).await?;
	assert_eq!(along(&route), [0.0, 25.0, 50.0, 75.0, 100.0]);
	assert_eq!(route.found().unwrap().jumps_since_fuel, Some(2));
	assert!(
		route.found().is_some_and(|found| found.is_fewest),
		"the whole space of a shorter one was read"
	);
	// Nothing after the second star has fuel, and the neutron star is no stop.
	let careful = RouteRules {
		scoopable_every: Some(1),
		avoid_remnants: true,
		..plain.clone()
	};
	let route = plot_route(&mut db, from, to, &careful, TIME).await?;
	assert_eq!(route.status(), RouteStatus::NotFoundInCorridor);
	assert!(route.found().is_none());
	assert_eq!(failed(&route).cut_off, Some(RouteEnd::Start));
	let nearest = failed(&route).nearest_reached.as_ref().unwrap();
	assert_eq!((nearest.system.position_ly[0], nearest.jumps), (50.0, 2));

	// A boost from the neutron star, which is behind the start, saves a jump.
	add(&mut db, place(8, [5.0, -30.0, 0.0]), Some(NEUTRON)).await?;
	let boosted = RouteRules {
		neutron_boost: true,
		avoid_remnants: true,
		..fuel.clone()
	};
	let route = plot_route(&mut db, from, to, &boosted, TIME).await?;
	assert_eq!(along(&route), [0.0, 5.0, 100.0]);
	assert_eq!(itinerary(&route).stops()[2].boost, Some(4.0));
	assert_eq!(itinerary(&route).stops()[1].boost, None);

	// The first jump can be shorter, and an end can be cut off.
	let heavy = RouteRules {
		first_jump_range_ly: Some(20.0),
		..plain.clone()
	};
	let route = plot_route(&mut db, from, to, &heavy, TIME).await?;
	assert_eq!(failed(&route).cut_off, Some(RouteEnd::Start));
	assert_eq!(failed(&route).nearest_reached.as_ref().unwrap().jumps, 0);
	let island = add(&mut db, place(9, [100.0, 200.0, 0.0]), Some(G)).await?;
	let route = plot_route(&mut db, from, island, &plain, TIME).await?;
	assert!(failed(&route).cut_off.is_some());

	Box::pin(bounds_and_direct_routes(&mut db, from, to, &plain)).await?;
	Box::pin(legs_and_tables(&mut db)).await?;
	drop(database);
	Ok(())
}

/// Direct and same-system paths, invalid requests, and a timeout.
async fn bounds_and_direct_routes(
	db: &mut PgConnection,
	from: Place,
	to: Place,
	plain: &RouteRules,
) -> Result<()> {
	// One jump, none, and one that is too far to ask for.
	let route = plot_route(db, from, place(3, [30.0, 0.0, 0.0]), plain, TIME).await?;
	assert_eq!(
		(
			jump_count(&route),
			route.found().is_some_and(|found| found.is_fewest)
		),
		(Some(1), true)
	);
	let route = plot_route(db, from, from, plain, TIME).await?;
	assert_eq!(
		(jump_count(&route), itinerary(&route).stops().len()),
		(Some(0), 1)
	);

	for (to, rules) in [
		(place(10, [6000.0, 0.0, 0.0]), plain.clone()),
		(place(10, [4000.0, 0.0, 0.0]), RouteRules::new(5.0)),
		(to, RouteRules::new(0.0)),
		(to, RouteRules::new(f64::NAN)),
		(
			to,
			RouteRules {
				scoopable_every: Some(0),
				..plain.clone()
			},
		),
	] {
		let refused = plot_route(db, from, to, &rules, TIME).await.unwrap_err();
		assert!(matches!(refused, SearchError::Refused(_)), "{refused:?}");
	}

	// Without time, or with a table that is locked, the answer says so.
	let late = plot_route(db, from, to, plain, Duration::ZERO).await?;
	assert_eq!(late.status(), RouteStatus::OutOfTime);
	assert_eq!(late.evidence().searched.corridor_ly, 0.0);
	Ok(())
}

async fn legs_and_tables(db: &mut PgConnection) -> Result<()> {
	// Fuel is at the ends of a row of brown dwarfs.
	let mut stops = Vec::new();
	for number in 0..9_u32 {
		let class = if number.is_multiple_of(4) { G } else { L };
		let at = [f64::from(number) * 10.0, 1000.0, 0.0];
		stops.push(add(db, place(100 + u64::from(number), at), Some(class)).await?);
	}
	let rules = RouteRules::new(10.0);
	let some = [stops[0], stops[3], stops[8], stops[8], stops[7]];
	let route = plot_legs(db, &some, &rules, TIME).await?;
	let jumps: Vec<_> = route.legs.iter().map(jump_count).collect();
	assert_eq!(jumps, [Some(3), Some(5), Some(0), Some(1)]);
	assert!(route.is_complete);
	// The tank goes on from leg to leg: three jumps, then one more to the next fuel.
	let fuel = |every| RouteRules {
		scoopable_every: Some(every),
		..rules.clone()
	};
	let route = plot_legs(db, &some, &fuel(4), TIME).await?;
	let used: Vec<_> = route
		.legs
		.iter()
		.map(|leg| leg.found().unwrap().jumps_since_fuel)
		.collect();
	assert_eq!(used, [Some(3), Some(0), Some(0), Some(1)]);
	let route = plot_legs(db, &some, &fuel(3), TIME).await?;
	assert!(!route.is_complete);
	assert_eq!(
		route.legs.len(),
		1,
		"the tank would be empty at the first stop"
	);

	let alone = add(db, place(120, [40.0, 1100.0, 0.0]), Some(G)).await?;
	let table = count_jumps(db, &[stops[8], stops[0], alone, stops[3]], &rules, TIME).await?;
	assert_eq!(
		table.jumps,
		[
			[Some(0), Some(8), None, Some(5)],
			[Some(8), Some(0), None, Some(3)],
			[None, None, Some(0), None],
			[Some(5), Some(3), None, Some(0)],
		]
	);
	assert_eq!(table.status, RouteStatus::NotFoundInCorridor);
	let table = count_jumps(db, &[stops[8], stops[0], stops[8]], &rules, TIME).await?;
	assert_eq!(table.status, RouteStatus::Found);
	assert_eq!(table.jumps[0], [Some(0), Some(8), Some(0)]);
	for stops in [&stops[..1], &[stops[0]; 65]] {
		let refused = plot_legs(db, stops, &rules, TIME).await.unwrap_err();
		assert!(matches!(refused, SearchError::Refused(_)), "{refused:?}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_crowded_cell_and_a_locked_table_are_admitted() -> Result<()> {
	let (_server, database, mut db) = start().await?;
	let from = add(&mut db, place(1, [0.0; 3]), Some(G)).await?;
	let to = add(&mut db, place(2, [200.0, 0.0, 0.0]), Some(G)).await?;
	let base = place(1000, [40.0, 5.0, 5.0]).address.to_i64();
	let fill = "INSERT INTO galaxy.system (address, x, y, z)
		SELECT $1 + (number << 23), 33 + number % 30, 2, 2 FROM generate_series($2, $3) AS number";
	// Two thousand systems in one cell, and nothing beyond it.
	let rules = RouteRules::new(40.0);
	for (first, last) in [(1_i64, 2_000_i64), (2_001, 400_000)] {
		sqlx::query(fill)
			.bind(base)
			.bind(first)
			.bind(last)
			.execute(&mut db)
			.await?;
		let route = plot_route(&mut db, from, to, &rules, TIME).await?;
		if last == 2_000 {
			// It reads them all before it calls that certain.
			assert_eq!(route.status(), RouteStatus::NotFoundInCorridor);
			assert_eq!(route.evidence().searched.crowded_cells, 0);
			assert_eq!(failed(&route).cut_off, Some(RouteEnd::Start));
		} else {
			assert_eq!(
				route.evidence().searched.crowded_cells,
				1,
				"{:?}",
				route.evidence().searched
			);
			assert!(
				route.evidence().searched.systems < 500_000,
				"{:?}",
				route.evidence().searched
			);
			assert_eq!(failed(&route).cut_off, None, "not every system was read");
			assert_ne!(route.status(), RouteStatus::Found);
		}
	}
	// The end has its name from its address, if the sector is known.
	assert_eq!(locate(&mut db, &to.address.to_string()).await?, Some(to));

	let mut other = database.connect().await?;
	let mut lock = sqlx::Connection::begin(&mut other).await?;
	sqlx::query("LOCK TABLE galaxy.body IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *lock)
		.await?;
	let route = plot_route(&mut db, from, to, &RouteRules::new(80.0), TIME).await?;
	assert_eq!(
		route.status(),
		RouteStatus::ReadLimit,
		"it reads only systems, but not all of them"
	);
	Ok(())
}

/// Fills a box with systems without a class, the same each time.
async fn fill(db: &mut PgConnection, count: i32, low: [f64; 3], high: [f64; 3]) -> Result<()> {
	sqlx::raw_sql("SELECT setseed(0.5)")
		.execute(&mut *db)
		.await?;
	sqlx::query(
		"INSERT INTO galaxy.system (address, x, y, z)
		SELECT 1000000 + number, $2 + random() * $5, $3 + random() * $6, $4 + random() * $7
		FROM generate_series(1, $1) AS number",
	)
	.bind(count)
	.bind(low[0])
	.bind(low[1])
	.bind(low[2])
	.bind(high[0] - low[0])
	.bind(high[1] - low[1])
	.bind(high[2] - low[2])
	.execute(&mut *db)
	.await?;
	sqlx::raw_sql("ANALYZE galaxy.system").execute(db).await?;
	Ok(())
}

/// The fewest jumps through all systems, by looking at each of them from each.
fn fewest(all: &[[f64; 3]], from: [f64; 3], to: [f64; 3], range: f64) -> Option<usize> {
	let is_near = |a: &[f64; 3], b: &[f64; 3]| {
		let square: f64 = (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum();
		square <= range * range
	};
	let mut left = all.to_vec();
	let mut layer = vec![from];
	for jumps in 1.. {
		if layer.iter().any(|at| is_near(at, &to)) {
			return Some(jumps);
		}
		layer.sort_by(|a, b| a[0].total_cmp(&b[0]));
		let (next, rest) = left.into_iter().partition(|at| {
			let first = layer.partition_point(|from| from[0] < at[0] - range);
			let last = layer.partition_point(|from| from[0] <= at[0] + range);
			layer[first..last].iter().any(|from| is_near(from, at))
		});
		(layer, left) = (next, rest);
		if layer.is_empty() {
			break;
		}
	}
	None
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn short_jumps_go_through_all_of_a_crowded_cell() -> Result<()> {
	let (_server, _database, mut db) = start().await?;
	let ends = [[-40.0, -40.0, -40.0], [240.0, 40.0, 40.0]];
	// 230 for a cell, as near Sol.
	fill(&mut db, 12_600, ends[0], ends[1]).await?;
	let all: Vec<(f32, f32, f32)> = sqlx::query_as("SELECT x, y, z FROM galaxy.system")
		.fetch_all(&mut db)
		.await?;
	let all: Vec<[f64; 3]> = all
		.into_iter()
		.map(|(x, y, z)| [x, y, z].map(f64::from))
		.collect();
	let (from, to) = (place(1, [0.0; 3]), place(2, [200.0, 0.0, 0.0]));
	for range in [5.5, 6.0, 10.0, 20.0] {
		let best = fewest(&all, from.position_ly, to.position_ly, range).unwrap();
		let rules = RouteRules::new(range);
		let route = plot_route(&mut db, from, to, &rules, TIME).await?;
		assert_eq!(
			route.status(),
			RouteStatus::Found,
			"{range} {:?}",
			route.evidence().searched
		);
		let jumps = jump_count(&route).unwrap();
		assert!(
			jumps >= best && jumps * 20 <= best * 21,
			"{range}: {jumps}, {best}"
		);
		assert!(!route.found().is_some_and(|found| found.is_fewest) || jumps == best);
		let table = count_jumps(&mut db, &[from, to], &rules, TIME).await?;
		let jumps = usize::from(table.jumps[0][1].unwrap());
		assert!(
			jumps >= best && jumps * 10 <= best * 11,
			"{range}: {jumps}, {best}"
		);
	}
	// Jumps that are too short even with all of them.
	let rules = RouteRules::new(3.0);
	let route = plot_route(&mut db, from, to, &rules, TIME).await?;
	assert_eq!(route.status(), RouteStatus::NotFoundInCorridor);
	assert_eq!(route.evidence().searched.crowded_cells, 0);
	assert!(failed(&route).cut_off.is_some());
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_table_of_far_stops_has_what_is_near() -> Result<()> {
	let (_server, _database, mut db) = start().await?;
	let limit = edd_galaxy_search::DEFAULT_TIME;
	let rules = RouteRules::new(20.0);
	// Pairs of stops across 3,200 light-years, with one system between most pairs.
	let mut stops = Vec::new();
	for number in 0..32_u32 {
		let part = |step: f64| (f64::from(number) * step).fract();
		let at = [
			part(0.754_877) * 3_200.0,
			(part(0.569_84) - 0.5) * 2_000.0,
			part(0.438_579) * 3_200.0,
		];
		let apart = if number < 4 { 10.0 } else { 30.0 };
		let first = u64::from(number) * 3 + 10;
		stops.push(place(first, at));
		stops.push(place(first + 1, [at[0] + apart, at[1], at[2]]));
		add(
			&mut db,
			place(first + 2, [at[0] + 15.0, at[1], at[2]]),
			None,
		)
		.await?;
	}
	let start = Instant::now();
	let table = count_jumps(&mut db, &stops, &rules, limit).await?;
	assert!(start.elapsed() < limit + Duration::from_secs(1));
	assert_ne!(
		table.status,
		RouteStatus::NotFoundInCorridor,
		"not all was read"
	);
	assert_ne!(table.status, RouteStatus::Found);
	for (from, row) in table.jumps.iter().enumerate() {
		let near = from ^ 1;
		assert_eq!(row[from], Some(0));
		let jumps = if from < 8 { 1 } else { 2 };
		assert_eq!(row[near], Some(jumps), "{from}");
		assert_eq!(row.iter().flatten().count(), 2, "{from}");
	}

	// Nothing is between two groups. Finding that out does not take all the time.
	let groups: Vec<Place> = (0..64_u32)
		.map(|number| {
			let group = f64::from(number / 32) * 1_000.0;
			let at = [group, 5_000.0 + f64::from(number % 32) * 6.0, 9_000.0];
			place(u64::from(number) + 500, at)
		})
		.collect();
	let start = Instant::now();
	let table = count_jumps(&mut db, &groups, &rules, limit).await?;
	assert!(start.elapsed() < limit / 2, "{:?}", start.elapsed());
	assert_eq!(table.status, RouteStatus::NotFoundInCorridor);
	assert_eq!(table.jumps[0][3], Some(1));
	assert_eq!(table.jumps[0][32], None);
	let route = plot_route(&mut db, groups[0], groups[32], &rules, limit).await?;
	assert_eq!(failed(&route).cut_off, Some(RouteEnd::Start));
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn each_leg_of_a_trip_can_read_as_much_as_a_route() -> Result<()> {
	let (_server, _database, mut db) = start().await?;
	let rules = RouteRules::new(110.0);
	// Legs of 400 light-years one after the other, each with a way far around.
	let mut stops = vec![place(1, [0.0; 3])];
	for leg in 0..20_u32 {
		let start = f64::from(leg) * 400.0;
		let around = [
			(0.0, 100.0),
			(0.0, 200.0),
			(100.0, 240.0),
			(200.0, 240.0),
			(300.0, 240.0),
			(400.0, 200.0),
			(400.0, 100.0),
		];
		for (number, (x, y)) in (0..).zip(around) {
			let number = u64::from(leg) * 10 + number + 10;
			add(&mut db, place(number, [start + x, y, 0.0]), None).await?;
		}
		stops.push(place(u64::from(leg) + 1_000, [start + 400.0, 0.0, 0.0]));
	}
	let trip = plot_legs(&mut db, &stops, &rules, TIME).await?;
	let jumps: Vec<_> = trip.legs.iter().map(jump_count).collect();
	assert_eq!(jumps, [Some(8); 20]);
	assert!(trip.is_complete);
	let last = plot_route(&mut db, stops[19], stops[20], &rules, TIME).await?;
	assert_eq!(itinerary(&last).stops(), itinerary(&trip.legs[19]).stops());

	// Two ways that end far off the line, farther than can be looked at.
	let (from, to) = (
		place(1, [0.0, 0.0, 9_000.0]),
		place(2, [2_500.0, 0.0, 9_000.0]),
	);
	for number in 1..=9_u32 {
		let off = f64::from(number) * 100.0;
		let number = u64::from(number) * 2 + 2_000;
		add(&mut db, place(number, [0.0, off, 9_000.0]), None).await?;
		add(&mut db, place(number + 1, [2_500.0, -off, 9_000.0]), None).await?;
	}
	let route = plot_route(&mut db, from, to, &rules, TIME).await?;
	assert_eq!(
		route.status(),
		RouteStatus::ReadLimit,
		"{:?}",
		route.evidence().searched
	);
	assert!(route.evidence().searched.corridor_ly > 200.0);
	assert!(failed(&route).nearest_reached.is_some());
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_slow_disk_leaves_what_was_read() -> Result<()> {
	let (_server, _database, mut db) = start().await?;
	for number in 0..200_u32 {
		let at = [f64::from(number) * 15.0, 0.0, 0.0];
		add(&mut db, place(u64::from(number) + 1, at), None).await?;
	}
	// Each system takes a while, as if it came from a disk.
	sqlx::raw_sql(
		"ALTER TABLE galaxy.system RENAME TO system_on_disk;
		CREATE VIEW galaxy.system AS SELECT * FROM galaxy.system_on_disk
			WHERE pg_sleep(0.03) IS NOT NULL",
	)
	.execute(&mut db)
	.await?;
	let (from, to) = (place(1, [0.0; 3]), place(200, [2_985.0, 0.0, 0.0]));
	let rules = RouteRules::new(16.0);
	let route = plot_route(&mut db, from, to, &rules, Duration::from_secs(4)).await?;
	assert_eq!(route.status(), RouteStatus::OutOfTime);
	assert!(
		route.evidence().searched.systems > 20,
		"{:?}",
		route.evidence().searched
	);
	assert!(failed(&route).nearest_reached.as_ref().unwrap().jumps > 10);
	assert_eq!(
		route.evidence().searched.corridor_ly,
		0.0,
		"it is not all of any"
	);
	Ok(())
}

/// A region with systems around a line of 5,000 light-years, in no order on disk.
async fn region(
	per_cell: f64,
	wide: f64,
) -> Result<(IsolatedPostgres, IsolatedDatabase, PgConnection)> {
	let server = IsolatedPostgres::start_with_settings(&[
		"shared_buffers=512MB",
		"work_mem=64MB",
		"maintenance_work_mem=256MB",
		"max_wal_size=1GB",
		"temp_file_limit=-1",
		"fsync=off",
	])
	.await?;
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	sqlx::raw_sql("SET statement_timeout = 0")
		.execute(&mut db)
		.await?;
	let count = per_cell / 32_768.0 * 5_200.0 * (2.0 * wide).powi(2);
	sqlx::query(
		"INSERT INTO galaxy.system (address, x, y, z, star_class, updated_at)
		SELECT 1000000 + number, random() * 5200 - 100, random() * 2 * $2 - $2, random() * 2 * $2 - $2,
			(ARRAY[7,7,7,6,6,5,4,3,8,8,9,NULL,NULL,2,7,6]::smallint[])[1 + floor(random() * 16)::integer],
			CASE WHEN random() < 0.8 THEN now() END
		FROM generate_series(1, $1::bigint) AS number",
	)
	.bind(count)
	.bind(wide)
	.execute(&mut db)
	.await?;
	for statement in [
		"UPDATE galaxy.system \
		SET star_class = CASE WHEN address % 200 = 0 THEN 60 ELSE 41 END \
		WHERE address % 100 = 0",
		"VACUUM (ANALYZE) galaxy.system",
	] {
		sqlx::raw_sql(statement).execute(&mut db).await?;
	}
	Ok((server, database, db))
}

/// Prints how long routes take and how much they read.
async fn measure(name: &str, per_cell: f64, wide: f64) -> Result<()> {
	let (_server, _database, mut db) = region(per_cell, wide).await?;
	let from = place(1, [0.0; 3]);
	let plain = RouteRules::new(50.0);
	let limit = edd_galaxy_search::DEFAULT_TIME;
	for (length, what, rules) in [
		(500.0, "50 ly", plain.clone()),
		(1000.0, "50 ly", plain.clone()),
		(2000.0, "50 ly", plain.clone()),
		(5000.0, "50 ly", plain.clone()),
		(2000.0, "20 ly", RouteRules::new(20.0)),
		(5000.0, "80 ly", RouteRules::new(80.0)),
		(200.0, "6 ly", RouteRules::new(6.0)),
		(1000.0, "10 ly", RouteRules::new(10.0)),
		(
			2000.0,
			"50 ly, fuel 4",
			RouteRules {
				scoopable_every: Some(4),
				avoid_remnants: true,
				..plain.clone()
			},
		),
		(
			5000.0,
			"50 ly, fuel 4",
			RouteRules {
				scoopable_every: Some(4),
				avoid_remnants: true,
				..plain.clone()
			},
		),
		(
			2000.0,
			"50 ly, boost",
			RouteRules {
				neutron_boost: true,
				avoid_remnants: true,
				..plain.clone()
			},
		),
		(
			5000.0,
			"50 ly, boost",
			RouteRules {
				neutron_boost: true,
				avoid_remnants: true,
				..plain.clone()
			},
		),
	] {
		let start = Instant::now();
		let to = place(2, [length, 0.0, 0.0]);
		let route = plot_route(&mut db, from, to, &rules, limit).await?;
		println!(
			"{name:8} {length:5} ly {what:14} {:5} ms {:?} jumps {:?}/{} sure {} corridor {:.0} systems {} crowded {}",
			start.elapsed().as_millis(),
			route.status(),
			jump_count(&route),
			route.evidence().fewest_possible_jumps,
			route.found().is_some_and(|found| found.is_fewest),
			route.evidence().searched.corridor_ly,
			route.evidence().searched.systems,
			route.evidence().searched.crowded_cells,
		);
	}
	measure_tables(name, wide, &mut db).await
}

/// Prints the same for the jumps between stops in a cube.
async fn measure_tables(name: &str, wide: f64, db: &mut PgConnection) -> Result<()> {
	let plain = RouteRules::new(50.0);
	let limit = edd_galaxy_search::DEFAULT_TIME;
	for (stops, spread) in [(16_u32, 300.0), (64, 300.0), (64, 1000.0), (64, 3200.0)] {
		let stops: Vec<Place> = (0..stops)
			.map(|number| {
				let part = |step: f64| (f64::from(number) * step).fract();
				let across = wide.min(spread / 2.0);
				place(
					u64::from(number) + 10,
					[
						1000.0 + part(0.754_877) * spread,
						(part(0.569_84) - 0.5) * across,
						(part(0.438_579) - 0.5) * across,
					],
				)
			})
			.collect();
		let start = Instant::now();
		let trip = plot_legs(db, &stops, &plain, limit).await?;
		println!(
			"{name:8} {} legs in {spread} ly {:5} ms complete {} jumps {} systems {}",
			trip.legs.len(),
			start.elapsed().as_millis(),
			trip.is_complete,
			trip.legs.iter().filter_map(jump_count).sum::<usize>(),
			trip.legs
				.last()
				.map_or(0, |leg| leg.evidence().searched.systems),
		);
		for (what, rules) in [
			("50 ly", plain.clone()),
			(
				"fuel 4",
				RouteRules {
					scoopable_every: Some(4),
					..plain.clone()
				},
			),
		] {
			let start = Instant::now();
			let table = count_jumps(db, &stops, &rules, limit).await?;
			let missing = table
				.jumps
				.iter()
				.flatten()
				.filter(|jumps| jumps.is_none())
				.count();
			let most = table.jumps.iter().flatten().flatten().max();
			// How far the nearest stops without a number are apart.
			let pairs = table.jumps.iter().zip(&stops).flat_map(|(row, from)| {
				let ends = row.iter().zip(&stops).filter(|(jumps, _)| jumps.is_none());
				ends.map(move |(_, to)| {
					let parts = from.position_ly.iter().zip(to.position_ly);
					let square: f64 = parts.map(|(a, b)| (a - b).powi(2)).sum();
					square.sqrt()
				})
			});
			let nearest = pairs.fold(f64::INFINITY, f64::min);
			println!(
				"{name:8} {} stops in {spread} ly {what:8} {:5} ms {:?} missing {missing} from {nearest:.0} ly most {most:?} corridor {:.0} systems {} crowded {}",
				stops.len(),
				start.elapsed().as_millis(),
				table.status,
				table.searched.corridor_ly,
				table.searched.systems,
				table.searched.crowded_cells,
			);
		}
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "prints measurements"]
async fn manual_dense() -> Result<()> {
	measure("dense", 230.0, 130.0).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "prints measurements"]
async fn manual_middle() -> Result<()> {
	measure("middle", 30.0, 250.0).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "prints measurements"]
async fn manual_rim() -> Result<()> {
	measure("rim", 1.0, 600.0).await
}
