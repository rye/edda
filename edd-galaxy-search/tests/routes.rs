#![cfg(unix)]
//! Routes through made-up regions in a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::address::{Cube, SystemAddress};
use edd_galaxy_search::{
	Place, Refused, Route, RouteEnd, RouteRules, RouteStatus, count_jumps, locate, plot_legs,
	plot_route,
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
		address: SystemAddress::from_parts(cube, number).unwrap().to_i64(),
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
	.bind(place.address)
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

fn along(route: &Route) -> Vec<f64> {
	route.stops.iter().map(|stop| stop.position_ly[0]).collect()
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
	assert_eq!(route.status, RouteStatus::Found);
	assert_eq!(along(&route), [0.0, 30.0, 65.0, 100.0]);
	assert_eq!((route.jumps, route.fewest_possible_jumps), (Some(3), 3));
	assert!(route.is_fewest);
	assert_eq!(route.distance_ly, Some(100.0));
	let jumps: Vec<_> = route.stops.iter().map(|stop| stop.jump_ly).collect();
	assert_eq!(jumps, [None, Some(30.0), Some(35.0), Some(35.0)]);
	// Only a plotted route knows the third stop: no class, no fuel, no date.
	let unknown = &route.stops[2];
	assert_eq!((unknown.scoopable, unknown.updated_at), (None, None));
	assert_eq!(unknown.star_class, None);
	assert_eq!(route.stops[1].scoopable, Some(false));
	assert_eq!(route.stops[1].star_class.as_deref(), Some("L"));
	assert_eq!(route.jumps_since_fuel, None);

	let fuel = RouteRules {
		scoopable_every: Some(2),
		..plain.clone()
	};
	let route = plot_route(&mut db, from, to, &fuel, TIME).await?;
	assert_eq!(along(&route), [0.0, 25.0, 50.0, 75.0, 100.0]);
	assert_eq!(route.jumps_since_fuel, Some(2));
	assert!(route.is_fewest, "the whole space of a shorter one was read");
	// Nothing after the second star has fuel, and the neutron star is no stop.
	let careful = RouteRules {
		scoopable_every: Some(1),
		avoid_remnants: true,
		..plain.clone()
	};
	let route = plot_route(&mut db, from, to, &careful, TIME).await?;
	assert_eq!(route.status, RouteStatus::NotFoundInCorridor);
	assert_eq!(route.stops.len(), 0);
	assert_eq!(route.cut_off, Some(RouteEnd::Start));
	let nearest = route.nearest_reached.unwrap();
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
	assert_eq!(route.stops[2].boost, Some(4.0));
	assert_eq!(route.stops[1].boost, None);

	// The first jump can be shorter, and an end can be cut off.
	let heavy = RouteRules {
		first_jump_range_ly: Some(20.0),
		..plain.clone()
	};
	let route = plot_route(&mut db, from, to, &heavy, TIME).await?;
	assert_eq!(route.cut_off, Some(RouteEnd::Start));
	assert_eq!(route.nearest_reached.unwrap().jumps, 0);
	let island = add(&mut db, place(9, [100.0, 200.0, 0.0]), Some(G)).await?;
	let route = plot_route(&mut db, from, island, &plain, TIME).await?;
	assert!(route.cut_off.is_some());

	// One jump, none, and one that is too far to ask for.
	let route = plot_route(&mut db, from, place(3, [30.0, 0.0, 0.0]), &plain, TIME).await?;
	assert_eq!((route.jumps, route.is_fewest), (Some(1), true));
	let route = plot_route(&mut db, from, from, &plain, TIME).await?;
	assert_eq!((route.jumps, route.stops.len()), (Some(0), 1));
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
		let refused = plot_route(&mut db, from, to, &rules, TIME)
			.await
			.unwrap_err();
		assert!(refused.is::<Refused>(), "{refused}");
	}

	// Without time, or with a table that is locked, the answer says so.
	let late = plot_route(&mut db, from, to, &plain, Duration::ZERO).await?;
	assert_eq!(late.status, RouteStatus::OutOfTime);
	assert_eq!(late.searched.corridor_ly, 0.0);
	Box::pin(legs_and_tables(&mut db)).await?;
	drop(database);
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
	let jumps: Vec<_> = route.legs.iter().map(|leg| leg.jumps).collect();
	assert_eq!(jumps, [Some(3), Some(5), Some(0), Some(1)]);
	assert!(route.is_complete);
	// The tank goes on from leg to leg: three jumps, then one more to the next fuel.
	let fuel = |every| RouteRules {
		scoopable_every: Some(every),
		..rules.clone()
	};
	let route = plot_legs(db, &some, &fuel(4), TIME).await?;
	let used: Vec<_> = route.legs.iter().map(|leg| leg.jumps_since_fuel).collect();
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
		assert!(refused.is::<Refused>(), "{refused}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_crowded_cell_and_a_locked_table_are_admitted() -> Result<()> {
	let (_server, database, mut db) = start().await?;
	let from = add(&mut db, place(1, [0.0; 3]), Some(G)).await?;
	let to = add(&mut db, place(2, [200.0, 0.0, 0.0]), Some(G)).await?;
	let base = place(1000, [40.0, 5.0, 5.0]).address;
	// Two thousand systems in one cell, and nothing beyond it.
	sqlx::query(
		"INSERT INTO galaxy.system (address, x, y, z)
		SELECT $1 + (number << 23), 33 + number % 30, 2, 2 FROM generate_series(1::bigint, 2000) AS number",
	)
	.bind(base)
	.execute(&mut db)
	.await?;
	let route = plot_route(&mut db, from, to, &RouteRules::new(40.0), TIME).await?;
	assert_eq!(route.status, RouteStatus::NotFoundInCorridor);
	assert_eq!(route.searched.crowded_cells, 1);
	assert!(route.searched.systems <= 260, "{:?}", route.searched);
	assert_eq!(route.cut_off, None, "not every system was read");
	// The end has its name from its address, if the sector is known.
	assert!(locate(&mut db, &to.address.to_string()).await?.is_some());

	let mut other = database.connect().await?;
	let mut lock = sqlx::Connection::begin(&mut other).await?;
	sqlx::query("LOCK TABLE galaxy.body IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *lock)
		.await?;
	let route = plot_route(&mut db, from, to, &RouteRules::new(80.0), TIME).await?;
	assert_eq!(
		route.status,
		RouteStatus::NotFoundInCorridor,
		"it reads only systems"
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
		"UPDATE galaxy.system SET star_class = CASE WHEN address % 200 = 0 THEN 60 ELSE 41 END WHERE address % 100 = 0",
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
			route.status,
			route.jumps,
			route.fewest_possible_jumps,
			route.is_fewest,
			route.searched.corridor_ly,
			route.searched.systems,
			route.searched.crowded_cells,
		);
	}
	measure_tables(name, wide, &mut db).await
}

/// Prints the same for the jumps between stops in a cube.
async fn measure_tables(name: &str, wide: f64, db: &mut PgConnection) -> Result<()> {
	let plain = RouteRules::new(50.0);
	let limit = edd_galaxy_search::DEFAULT_TIME;
	for (stops, spread) in [(16_u32, 300.0), (64, 300.0), (64, 1000.0)] {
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
			trip.legs.iter().filter_map(|leg| leg.jumps).sum::<usize>(),
			trip.legs.last().map_or(0, |leg| leg.searched.systems),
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
			println!(
				"{name:8} {} stops in {spread} ly {what:8} {:5} ms {:?} missing {missing} most {most:?} corridor {:.0} systems {} crowded {}",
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
