#![cfg(unix)]
//! A search that runs out of time again and again finds what one search finds that
//! has all the time it needs, and reads no finished shell twice.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	spansh,
};
use edd_galaxy_search::{
	BodyOrder, BodySearch, CarrierMaterialSearch, Checkpoint, ColonySearch, Execution, Found,
	MarketOrder, MarketSearch, Near, Ranked, Side, StationSearch, SystemSearch, data_version,
	find_bodies_with_execution, find_carrier_materials_with_execution,
	find_colonies_with_execution, find_markets_with_execution, find_stations_with_execution,
	find_systems, find_systems_with_execution,
	measure::{Meter, Stop, Strategy, Work},
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::time::Duration;

const AT: &str = "2026-01-02T00:00:00Z";
/// Long enough for a debug build on a busy computer.
const LONG: Duration = Duration::from_secs(60);
/// A walk begins no shell with less than 50 ms left, so this is enough for a few.
const SHORT: Duration = Duration::from_millis(80);
/// The far edge of the galaxy below, at exactly this distance.
const EDGE: f64 = 1_500.0;

/// An address for the place, with a number of the system's own.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "places are near Sol"
)]
fn address([x, y, z]: [f64; 3], number: u64) -> u64 {
	let cube = |at: f64, corner: f64| ((at + corner) / 1280.0) as u16;
	let cube = Cube::new(7, [cube(x, 49_985.0), cube(y, 40_985.0), cube(z, 24_105.0)]).unwrap();
	SystemAddress::from_parts(cube, number).unwrap().get()
}

/// Systems in all directions at the same few distances, so that ties are common.
/// They include the ends of the first shells and of the radius. The farthest are
/// the best in every order.
fn systems() -> Vec<Value> {
	let mut places = Vec::new();
	for distance in [5.0, 16.0, 32.0, 48.0, 65.0, 250.0, 700.0, 1_100.0, EDGE] {
		for (a, b) in [(1.0, 0.0), (0.6, 0.8), (0.8, 0.6)] {
			for (x, z) in [(a, b), (-b, a), (b, -a), (-a, -b)] {
				places.push((distance, [x * distance, 0.0, z * distance]));
			}
		}
	}
	// Just outside.
	places.push((9_999.0, [EDGE + 0.5, 0.0, 0.0]));
	(1..)
		.zip(places)
		.map(|(number, (distance, at))| {
			let address = address(at, number);
			// Equal within a distance, and the best at the edge.
			let rank = if distance >= EDGE { 9 } else { number % 3 + 1 };
			let body = |id: u64| {
				json!({
					"bodyId": id, "id64": address + (id << 55), "name": format!("Star {number} {id}"),
					"type": "Planet", "subType": "Earth-like world", "updateTime": AT, "isLandable": true,
					"earthMasses": rank, "gravity": rank, "distanceToArrival": 10 * id,
				})
			};
			let station = |id: u64| {
				json!({
					"id": number * 10 + id, "name": format!("Port {number} {id}"), "type": "Coriolis Starport",
					"updateTime": AT, "distanceToArrival": 50.0, "services": ["Dock", "Market"],
					"landingPads": {"small": 1, "medium": 2, "large": 3},
					"market": {"updateTime": AT, "prohibitedCommodities": [], "commodities": [
						{"symbol": "Gold", "name": "Gold", "buyPrice": 0, "sellPrice": 100 * rank, "supply": 0, "demand": 50},
					]},
				})
			};
			json!({
				"id64": address, "name": format!("Star {number}"), "date": AT, "population": number,
				"coords": {"x": at[0], "y": at[1], "z": at[2]},
				"bodies": [body(1), body(2)], "stations": [station(1), station(2)],
			})
		})
		.collect()
}

struct Galaxy {
	database: IsolatedDatabase,
	server: IsolatedPostgres,
	db: PgConnection,
}

/// The same systems, each with one that nobody lives in 3 light-years above it. The
/// farthest of those are the best to claim.
fn frontier() -> Vec<Value> {
	let mut all = systems();
	for number in 1..=all.len() {
		let at = ["x", "z"].map(|axis| all[number - 1]["coords"][axis].as_f64().unwrap());
		let address = address([at[0], 3.0, at[1]], 10_000 + number as u64);
		let bodies: Vec<_> = (1..=1 + number as u64 / 12)
			.map(|id| {
				json!({
					"bodyId": id, "id64": address + (id << 55), "name": format!("Empty {number} {id}"),
					"type": "Planet", "subType": "Rocky body", "updateTime": AT, "isLandable": true,
					"distanceToArrival": 10 * id,
				})
			})
			.collect();
		all.push(json!({
			"id64": address, "name": format!("Empty {number}"), "date": AT, "population": 0,
			"coords": {"x": at[0], "y": 3.0, "z": at[1]}, "bodies": bodies,
		}));
	}
	all
}

impl Galaxy {
	async fn new(systems: &[Value]) -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let reports = systems
			.iter()
			.map(|system| spansh::read(system.to_string().as_bytes()))
			.collect::<Result<Vec<_>, _>>()?;
		let mut writer = Writer::new(database.connect().await?).await?;
		writer.reports(reports).await?;
		sqlx::raw_sql("VACUUM ANALYZE").execute(&mut db).await?;
		drop(writer);
		// The end of a session drops its temporary tables, which is a transaction too.
		while sqlx::query_scalar(
			"SELECT count(*) > 1 FROM pg_stat_activity \
			WHERE backend_type = 'client backend'",
		)
		.fetch_one(&mut db)
		.await?
		{
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		Ok(Self {
			database,
			server,
			db,
		})
	}
}

fn near(radius_ly: f64, limit: usize) -> Near {
	Near::new([0.0; 3], radius_ly, limit).unwrap()
}

fn values<T: serde::Serialize>(rows: &[T]) -> serde_json::Result<Vec<Value>> {
	rows.iter().map(serde_json::to_value).collect()
}

#[expect(clippy::large_enum_variant, reason = "a test has only a few")]
enum Search {
	Systems(SystemSearch),
	Bodies(BodySearch),
	Stations(StationSearch),
	Markets(MarketSearch),
	Colonies(ColonySearch),
	CarrierMaterials(CarrierMaterialSearch),
}

impl Search {
	async fn step(
		&self,
		db: &mut PgConnection,
		near: &Near,
		time: Duration,
		from: Option<Checkpoint>,
	) -> Result<(Found, Option<Checkpoint>, Work)> {
		let meter = Meter::default();
		let mut execution = Execution::from_checkpoint(from);
		let search = async {
			match self {
				Self::Systems(search) => {
					find_systems_with_execution(db, search, near, time, &mut execution).await
				}
				Self::Bodies(search) => {
					find_bodies_with_execution(
						db,
						&edd_galaxy_search::ResolvedBodySearch::include_all(search)?,
						near,
						time,
						&mut execution,
					)
					.await
				}
				Self::Stations(search) => {
					let found =
						find_stations_with_execution(db, search, near, time, &mut execution)
							.await?;
					// The rows are compared as callers get them.
					Ok(Found {
						rows: values(&found.rows).map_err(anyhow::Error::from)?,
						search_complete: found.search_complete,
						searched_radius_ly: found.searched_radius_ly,
					})
				}
				Self::Markets(search) => {
					let found =
						find_markets_with_execution(db, search, near, time, &mut execution).await?;
					// The rows are compared as callers get them.
					Ok(Found {
						rows: values(&found.rows).map_err(anyhow::Error::from)?,
						search_complete: found.search_complete,
						searched_radius_ly: found.searched_radius_ly,
					})
				}
				Self::Colonies(search) => {
					find_colonies_with_execution(db, search, near, time, &mut execution).await
				}
				Self::CarrierMaterials(search) => {
					let found = find_carrier_materials_with_execution(
						db,
						search,
						near,
						time,
						&mut execution,
					)
					.await?;
					// The rows are compared as callers get them.
					Ok(Found {
						rows: values(&found.rows).map_err(anyhow::Error::from)?,
						search_complete: found.search_complete,
						searched_radius_ly: found.searched_radius_ly,
					})
				}
			}
		};
		let found = meter.scope(search).await;
		let left = execution.take_checkpoint();
		Ok((found?, left, meter.work()))
	}
}

/// Goes on until the search is complete, and compares it with one that had time.
async fn compare(db: &mut PgConnection, search: &Search, near: &Near) -> Result<u32> {
	let (whole, none, reference) = search.step(db, near, LONG, None).await?;
	assert!(whole.search_complete);
	assert_eq!(none, None, "a complete search has nothing to go on with");
	let mut from: Option<Checkpoint> = None;
	let (mut stops, mut shells, mut unfinished) = (0, 0, 0);
	// A single outer shell can cost more than SHORT on a busy runner. Force
	// several cutoffs, then give the unfinished shell the reference budget.
	for time in [SHORT, SHORT, SHORT, LONG] {
		let begun = from.as_ref().map_or(0.0, Checkpoint::searched_radius_ly);
		let (found, left, work) = search.step(db, near, time, from.take()).await?;
		assert!(found.searched_radius_ly >= begun, "coverage never shrinks");
		if begun > 0.0 {
			// Neither names nor the whole radius are looked at again.
			assert_eq!(Vec::from_iter(&work.strategies), [&Strategy::Walk]);
		}
		shells += work.shells;
		if found.search_complete {
			assert_eq!(left, None);
			assert_eq!(found.rows, whole.rows, "{near:?}");
			let (a, b) = (found.searched_radius_ly, whole.searched_radius_ly);
			assert!((a - b).abs() < f64::EPSILON, "{a} {b}");
			if reference.strategies.iter().eq([&Strategy::Walk]) {
				assert_eq!(shells - unfinished, reference.shells, "{near:?}");
			}
			return Ok(stops);
		}
		stops += u32::from(found.searched_radius_ly > begun);
		// A shell that was begun and not finished comes again, and no other.
		unfinished += u32::from(work.stop() == Some(Stop::StatementTimeout));
		if let Some(left) = left {
			assert_eq!(left.near(), *near);
			assert!((left.searched_radius_ly() - found.searched_radius_ly).abs() < f64::EPSILON);
			from = Some(left);
		} else {
			assert!(found.searched_radius_ly == 0.0, "{found:?}");
		}
	}
	anyhow::bail!("the final step did not finish {near:?} with the reference budget")
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn many_short_searches_find_what_one_long_search_finds() -> Result<()> {
	let mut galaxy = Galaxy::new(&systems()).await?;
	let gold = |side, order| MarketSearch {
		commodity: Some("gold".into()),
		side,
		order,
		// Only a walk finds these.
		min_quantity: Some(0),
		..MarketSearch::default()
	};
	let ranked = |order| {
		Search::Bodies(BodySearch {
			order,
			..BodySearch::default()
		})
	};
	let searches = [
		Search::Systems(SystemSearch::default()),
		Search::Systems(SystemSearch {
			min_population: Some(100),
			..SystemSearch::default()
		}),
		ranked(BodyOrder::Distance),
		ranked(BodyOrder::Gravity),
		ranked(BodyOrder::Value),
		Search::Stations(StationSearch::default()),
		Search::Markets(gold(Side::Sell, MarketOrder::Price)),
		Search::Markets(gold(Side::Sell, MarketOrder::Distance)),
		// Nothing sells it.
		Search::Markets(gold(Side::Buy, MarketOrder::Price)),
	];
	let mut most = 0;
	for search in &searches {
		// The edge is part of the radius. A limit can cut through a tie.
		for near in [near(EDGE, 7), near(EDGE - 0.001, 100), near(65.0, 31)] {
			most = most.max(compare(&mut galaxy.db, search, &near).await?);
		}
	}
	assert!(
		most >= 3,
		"no search advanced through three cutoffs, most was {most}"
	);

	// The best are the farthest, and only a walk that goes on gets to them.
	let best = ranked(BodyOrder::Gravity);
	let (found, ..) = best
		.step(&mut galaxy.db, &near(EDGE, 3), LONG, None)
		.await?;
	for row in &found.rows {
		assert_eq!(row["distance_ly"], EDGE);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_search_for_colonies_goes_on_as_well() -> Result<()> {
	let mut galaxy = Galaxy::new(&frontier()).await?;
	let search = Search::Colonies(ColonySearch::default());
	let mut most = 0;
	// Its shells are smaller, so all of the galaxy would take a while.
	for near in [near(260.0, 7), near(250.0, 100), near(70.0, 31)] {
		most = most.max(compare(&mut galaxy.db, &search, &near).await?);
	}
	assert!(most >= 1, "no search was cut off after a shell");
	Ok(())
}

/// A search for carriers has another way that is nearly always done in time. So this
/// makes the checkpoints itself, from what is nearer than some radius.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_search_for_carrier_materials_goes_on_as_well() -> Result<()> {
	let mut galaxy = Galaxy::new(&systems()).await?;
	let db = &mut galaxy.db;
	// The IDs begin with the number of the system. The last twelve of the 72 systems
	// within this radius are the farthest, and sell cheapest.
	let radius = 260.0;
	sqlx::raw_sql(
		"INSERT INTO galaxy.carrier_material
			(station_id, observed_at, is_sale, materials, prices, quantities)
		SELECT s.id, now(), true, ARRAY[m.id],
			ARRAY[(CASE WHEN s.id / 10 > 60 THEN 100 ELSE 200 + 100 * (s.id / 10 % 3) END)::integer],
			ARRAY[5]
		FROM galaxy.station AS s, galaxy.onfoot_material AS m WHERE m.symbol = 'aerogel';
		ANALYZE galaxy.carrier_material",
	)
	.execute(&mut *db)
	.await?;
	for (order, limit) in [
		(MarketOrder::Price, 7),
		(MarketOrder::Price, 100),
		(MarketOrder::Distance, 100),
	] {
		let search = Search::CarrierMaterials(CarrierMaterialSearch {
			material: "aerogel".into(),
			order,
			..CarrierMaterialSearch::default()
		});
		let area = near(radius, limit);
		let (whole, none, _) = search.step(db, &area, LONG, None).await?;
		assert!(whole.search_complete);
		assert_eq!(whole.rows.len(), limit);
		assert_eq!(none, None);
		// No system is this far away, so each is on one side for certain.
		for begun in [20.0, 50.0] {
			let (nearer, ..) = search.step(db, &near(begun, limit), LONG, None).await?;
			assert!(nearer.search_complete);
			let ranked = nearer.rows.into_iter().map(|row| {
				let rank = match order {
					MarketOrder::Price => -row["price"].as_f64().unwrap(),
					MarketOrder::Distance => 0.0,
				};
				Ranked {
					rank,
					distance_ly: row["distance_ly"].as_f64().unwrap(),
					row,
				}
			});
			let from = Checkpoint::new(area, begun, ranked.collect());
			let (found, left, work) = search.step(db, &area, LONG, Some(from.clone())).await?;
			assert!(found.search_complete);
			assert_eq!(left, None);
			// The other way is not tried again.
			assert_eq!(Vec::from_iter(&work.strategies), [&Strategy::Walk]);
			assert_eq!(found.rows, whole.rows, "{order:?} from {begun}");

			// What is nearer than the checkpoint is not read again.
			let empty = Checkpoint::new(area, begun, Vec::new());
			let (farther, ..) = search.step(db, &area, LONG, Some(empty)).await?;
			assert!(farther.search_complete);
			assert_ne!(farther.rows, [] as [Value; 0]);
			for row in &farther.rows {
				assert!(row["distance_ly"].as_f64().unwrap() > begun, "{row}");
			}

			// Without the time for a shell it can go on from the same place.
			let (_, kept, _) = search
				.step(db, &area, Duration::ZERO, Some(from.clone()))
				.await?;
			assert_eq!(kept.as_ref(), Some(&from));
			let elsewhere = near(radius, limit - 1);
			let error = search.step(db, &elsewhere, LONG, kept).await;
			assert!(format!("{:#}", error.unwrap_err()).contains("another search"));
		}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_checkpoint_belongs_to_its_search() -> Result<()> {
	let mut galaxy = Galaxy::new(&systems()).await?;
	let db = &mut galaxy.db;
	let search = Search::Systems(SystemSearch {
		min_population: Some(25),
		..SystemSearch::default()
	});
	// The first 24 systems are at or inside 16 ly. The next shell has
	// all nine winners. Make that shell time out before retrying it.
	let area = near(EDGE, 9);
	let checkpoint = Checkpoint::new(area, 16.0, Vec::new());
	let mut owner = galaxy.database.connect().await?;
	let mut held = owner.begin().await?;
	sqlx::raw_sql("LOCK TABLE galaxy.system IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *held)
		.await?;
	let (partial, left, work) = search
		.step(
			db,
			&area,
			Duration::from_millis(500),
			Some(checkpoint.clone()),
		)
		.await?;
	held.rollback().await?;
	assert_eq!(work.stop(), Some(Stop::StatementTimeout));
	assert!(!partial.search_complete);
	assert_eq!(left.as_ref(), Some(&checkpoint));
	let (retried, done, work) = search.step(db, &area, LONG, left.clone()).await?;
	assert!(retried.search_complete);
	assert_eq!(done, None);
	assert_eq!(work.shells, 1);
	assert_eq!(retried.rows.len(), area.limit());
	let (whole, ..) = search.step(db, &area, LONG, None).await?;
	assert_eq!(retried.rows, whole.rows);
	let error = search.step(db, &near(EDGE, 8), LONG, left).await;
	assert!(format!("{:#}", error.unwrap_err()).contains("another search"));
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_commit_gives_the_data_another_version() -> Result<()> {
	let mut galaxy = Galaxy::new(&systems()).await?;
	let db = &mut galaxy.db;
	let first = data_version(db).await?;
	find_systems(db, &SystemSearch::default(), &near(50.0, 5), LONG).await?;
	assert_eq!(data_version(db).await?, first, "searches only read");

	let mut other = galaxy.database.connect().await?;
	let mut change = other.begin().await?;
	sqlx::query("DELETE FROM galaxy.system_faction WHERE false")
		.execute(&mut *change)
		.await?;
	assert_eq!(data_version(db).await?, first, "nothing was written");
	sqlx::query("UPDATE galaxy.system SET population = population + 1")
		.execute(&mut *change)
		.await?;
	assert_eq!(data_version(db).await?, first, "nobody can see it yet");
	change.commit().await?;
	let second = data_version(db).await?;
	assert_ne!(second, first);
	// A deleted row leaves nothing behind that has a time.
	sqlx::query("DELETE FROM galaxy.market")
		.execute(&mut other)
		.await?;
	assert_ne!(data_version(db).await?, second);
	// Even an unrelated write in a different database invalidates a checkpoint.
	let unrelated = galaxy.server.create_database().await?;
	let mut writer = unrelated.connect().await?;
	sqlx::query("CREATE TABLE public.unrelated (id integer)")
		.execute(&mut writer)
		.await?;
	let before = data_version(db).await?;
	sqlx::query("INSERT INTO public.unrelated VALUES (1)")
		.execute(&mut writer)
		.await?;
	assert_ne!(data_version(db).await?, before);
	Ok(())
}
