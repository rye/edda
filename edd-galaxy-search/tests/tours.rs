#![cfg(unix)]
//! Tours through a made-up region in a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	spansh,
};
use edd_galaxy_search::{
	Done, GrandTour, PaceSamples, Place, StopRole, Task, TourEnd, TourSearch, Traveler, plan_tour,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{collections::HashSet, time::Duration};

/// More than a plan has for a player, because test machines can be slow.
const TIME: Duration = Duration::from_secs(40);

/// An address for each kind of system at each place on the line.
fn address(kind: u64, at: [f64; 3]) -> i64 {
	let cube = Cube::at(7, at).unwrap();
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "small and positive"
	)]
	let place = (at[0] + 1000.0) as u64;
	let address = SystemAddress::from_parts(cube, kind * 2000 + place);
	address.unwrap().to_i64()
}

struct Region {
	db: PgConnection,
	database: IsolatedDatabase,
	_server: IsolatedPostgres,
}

/// A line of plain systems, 15 light-years apart, from which the others are one jump away.
const LINE: i32 = 30;

const fn along(x: f64) -> [f64; 3] {
	[x, 0.0, 0.0]
}

/// A system with something to do, beside the line.
const fn beside(x: f64) -> [f64; 3] {
	[x, 10.0, 0.0]
}

impl Region {
	async fn new() -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let mut region = Self {
			db,
			database,
			_server: server,
		};
		for number in -LINE..=LINE {
			let at = along(f64::from(number) * 15.0);
			region.system(1, at, "Plain", Some((1, 1))).await?;
		}
		let port = json!({"id64": address(9, beside(-30.0)), "name": "Port system", "population": 9000,
			"coords": {"x": -30.0, "y": 10.0, "z": 0.0}, "date": "2026-01-02T00:00:00Z",
			"stations": [{"id": 7, "name": "Synthetic Port", "type": "Coriolis Starport", "updateTime": "2026-01-02T00:00:00Z",
				"distanceToArrival": 300.0, "landingPads": {"small": 1, "medium": 1, "large": 1}, "services": ["Universal Cartographics"]}]});
		let mut writer = Writer::new(region.database.connect().await?).await?;
		writer
			.reports(vec![spansh::read(port.to_string().as_bytes())?])
			.await?;
		Ok(region)
	}

	/// `bodies` is the reported total and how many are in the catalog.
	async fn system(
		&mut self,
		number: u64,
		at: [f64; 3],
		name: &str,
		bodies: Option<(i16, i16)>,
	) -> Result<i64> {
		let address = address(number, at);
		sqlx::query(
			"INSERT INTO galaxy.system (address, x, y, z, name, star_class, body_count, updated_at)
			VALUES ($1, $2, $3, $4, $5, 5, $6, now() - interval '9 days')",
		)
		.bind(address)
		.bind(at[0])
		.bind(at[1])
		.bind(at[2])
		.bind(format!("{name} {}", at[0]))
		.bind(bodies.map(|(total, _)| total))
		.execute(&mut self.db)
		.await?;
		for body in 0..bodies.map_or(0, |(_, known)| known) {
			sqlx::query("INSERT INTO galaxy.body (system_address, body_id, kind, class, scanned_at) VALUES ($1, $2, 2, 5, now() - interval '9 days')")
				.bind(address)
				.bind(body)
				.execute(&mut self.db)
				.await?;
		}
		Ok(address)
	}

	/// A system with one planet that is worth something.
	async fn planet(&mut self, x: f64, credits: i32, arrival_ls: f32) -> Result<i64> {
		let at = beside(x);
		let address = self.system(2, at, "Rich", Some((2, 1))).await?;
		sqlx::query("INSERT INTO galaxy.body (system_address, body_id, kind, class, arrival_ls, landable, scanned_at) VALUES ($1, 1, 3, 107, $2, true, now() - interval '9 days')")
			.bind(address)
			.bind(arrival_ls)
			.execute(&mut self.db)
			.await?;
		sqlx::query("INSERT INTO galaxy.body_value (system_address, x, y, z, value_cr, body_id) VALUES ($1, $2, $3, $4, $5, 1)")
			.bind(address)
			.bind(at[0])
			.bind(at[1])
			.bind(at[2])
			.bind(credits)
			.execute(&mut self.db)
			.await?;
		Ok(address)
	}

	async fn claim(&mut self, address: i64) -> Result<()> {
		sqlx::query("INSERT INTO galaxy.body_claim (system_address, observed_at, body_id, mapped, footfall) VALUES ($1, now() - interval '9 days', 1, false, false)")
			.bind(address)
			.execute(&mut self.db)
			.await?;
		Ok(())
	}

	async fn plan(&mut self, request: Value, traveler: Traveler) -> Result<GrandTour> {
		let search: TourSearch = serde_json::from_value(request)?;
		let to = search.to_system.is_some().then(|| place(1, along(150.0)));
		let from = place(1, along(0.0));
		plan_tour(&mut self.db, &search, from, to, traveler, TIME).await
	}
}

fn place(number: u64, position_ly: [f64; 3]) -> Place {
	Place {
		address: address(number, position_ly),
		position_ly,
	}
}

/// Where the visits are along the line. Both ways around can be equally long.
fn visits(tour: &GrandTour) -> Vec<f64> {
	let mut stops = stops(tour);
	stops.sort_by(f64::total_cmp);
	stops
}

fn stops(tour: &GrandTour) -> Vec<f64> {
	let visits = tour
		.stops
		.iter()
		.filter(|stop| stop.role == StopRole::Visit);
	visits.map(|stop| stop.position_ly[0]).collect()
}

/// What has to be true of every plan.
fn check(tour: &GrandTour) {
	assert!(tour.is_plotted && !tour.is_best_so_far);
	let sum: usize = tour.stops.iter().map(|stop| stop.jumps).sum();
	assert_eq!(tour.jumps, sum);
	assert!(tour.time.low <= tour.time.likely && tour.time.likely <= tour.time.high);
	for stop in &tour.stops {
		let route = stop.route.as_ref().unwrap();
		assert_eq!(route.len(), stop.jumps);
		if let Some(last) = route.last() {
			assert_eq!(last.address, stop.address);
		}
		assert!(stop.name.is_some());
	}
	if let Some(budget) = tour.budget_seconds
		&& !tour.is_over
	{
		assert!(tour.time.likely <= budget - tour.reserve_seconds + 1.0);
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_payday_takes_what_pays_and_ends_where_it_sells() -> Result<()> {
	let mut region = Region::new().await?;
	let near = region.planet(30.0, 900_000, 200.0).await?;
	let known = region.planet(45.0, 3_000_000, 200.0).await?;
	region.planet(60.0, 1_200_000, 500.0).await?;
	// It pays more, but the flight to it takes longer than anything else.
	region.planet(75.0, 1_300_000, 9_000.0).await?;
	region.claim(near).await?;
	let payday = |minutes: u32| json!({"aim": "payday", "minutes": minutes, "rules": {"jump_range_ly": 20, "scoopable_every": 4}});
	let traveler = Traveler {
		done: Done {
			bodies: HashSet::from([(known, 1)]),
			..Done::default()
		},
		..Traveler::default()
	};
	let tour = region.plan(payday(60), traveler.clone()).await?;
	check(&tour);
	assert_eq!(visits(&tour), [30.0, 60.0, 75.0]);
	assert_eq!((tour.end, tour.choices), (TourEnd::Sells, 3));
	assert_eq!(tour.worth.credits, 3_400_000);
	assert_eq!(
		(tour.worth.planets_to_map, tour.worth.maybe_first_maps),
		(3, 1)
	);
	let last = tour.stops.last().unwrap();
	assert_eq!(last.role, StopRole::Sell);
	let market = last.sell_at.as_ref().unwrap();
	assert_eq!(market.name.as_deref(), Some("Synthetic Port"));
	assert!(!tour.pace.jump.is_own);
	// Less time, and the far planet goes first.
	let short = region.plan(payday(35), traveler.clone()).await?;
	check(&short);
	assert_eq!(visits(&short), [30.0, 60.0]);

	// A slower commander gets less into it, from their own journal.
	let slow = Traveler {
		pace: PaceSamples {
			jumps: vec![200.0; 12],
			..PaceSamples::default()
		},
		..traveler.clone()
	};
	let slower = region.plan(payday(35), slow).await?;
	check(&slower);
	assert!(slower.pace.jump.is_own && slower.stops.len() < short.stops.len());

	// The player keeps the far one and doesn't want the near one.
	let mut mine = payday(60);
	mine["stops"] = json!([{"address": address(2, beside(75.0)).to_string(), "pinned": true},
		{"address": address(2, beside(60.0)).to_string()}]);
	mine["dropped"] = json!([near.to_string()]);
	let own = region.plan(mine, traveler.clone()).await?;
	check(&own);
	assert_eq!(stops(&own), [75.0, 60.0]);
	assert!(own.stops[0].pinned && !own.stops[1].pinned);

	// Nobody can sell there with a range that doesn't get to the port.
	let mut closed = payday(60);
	closed["max_arrival_ls"] = json!(250);
	let open = region.plan(closed, traveler).await?;
	assert_eq!(open.end, TourEnd::NowhereToSell);
	assert_eq!(stops(&open), [30.0]);

	// A stop that the player insists on has no way to it.
	let island = region.system(4, [30.0, 400.0, 0.0], "Lost", None).await?;
	let mut stuck = payday(60);
	stuck["stops"] = json!([{"address": island.to_string(), "pinned": true}]);
	let none = region.plan(stuck, Traveler::default()).await?;
	assert_eq!((none.stops.len(), none.is_out_of_range), (0, true));
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn first_light_looks_for_gaps_and_a_detour_has_to_be_worth_it() -> Result<()> {
	let mut region = Region::new().await?;
	region.system(3, beside(30.0), "Gap", Some((9, 1))).await?;
	let seen = region.system(3, beside(45.0), "Seen", Some((9, 1))).await?;
	let first = json!({"aim": "first_light", "minutes": 30, "rules": {"jump_range_ly": 20}});
	let traveler = Traveler {
		done: Done {
			systems: HashSet::from([seen]),
			..Done::default()
		},
		..Traveler::default()
	};
	let tour = region.plan(first, traveler).await?;
	check(&tour);
	assert_eq!((stops(&tour), tour.end), (vec![30.0], TourEnd::Anywhere));
	assert_eq!(tour.worth.missing_bodies, 8);
	let Task::Find { state, missing, .. } = &tour.stops[0].tasks[0] else {
		panic!()
	};
	assert_eq!((state.as_str(), *missing), ("missing_bodies", Some(8)));

	region.planet(60.0, 1_000_000, 200.0).await?;
	region.planet(-60.0, 9_000_000, 200.0).await?;
	let scenic = |extra: u32| json!({"aim": "scenic_route", "to_system": "there", "extra_jumps": extra, "rules": {"jump_range_ly": 20}});
	let tour = region.plan(scenic(2), Traveler::default()).await?;
	check(&tour);
	assert_eq!((stops(&tour), tour.end), (vec![60.0], TourEnd::Destination));
	assert_eq!(tour.direct_jumps, Some(10));
	assert!(tour.jumps <= 12);
	let far = region.plan(scenic(10), Traveler::default()).await?;
	check(&far);
	assert_eq!(stops(&far), [-60.0, 60.0]);

	// The way there takes longer than the player has. That is still the plan.
	let late = json!({"aim": "payday", "minutes": 10, "to_system": "there", "rules": {"jump_range_ly": 20}});
	let late = region.plan(late, Traveler::default()).await?;
	check(&late);
	assert_eq!((late.stops.len(), late.jumps), (1, 10));
	assert!(late.is_over && !late.is_out_of_range);

	// There is no way over a gap that the ship can't jump. That is no plan, and no error.
	let weak = json!({"aim": "scenic_route", "to_system": "there", "rules": {"jump_range_ly": 12}});
	let none = region.plan(weak, Traveler::default()).await?;
	assert_eq!((none.stops.len(), none.is_out_of_range), (0, true));
	assert_eq!(none.direct_jumps, None);
	assert!(!tour.is_out_of_range);
	Ok(())
}
