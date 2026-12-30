#![cfg(unix)]
//! Searches for stations, their markets and what they sell, compared with plain
//! filters over the same made-up stations.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	eddn::{self, Message},
	spansh,
};
use edd_galaxy_search::{
	BrokerEvidence, BrokerReports, BrokerSource, BrokerStatus, BrokerType, CarrierMaterialSearch,
	DEFAULT_TIME, MarketFound, MarketOrder, MarketSearch, Measurement, ModuleFilter, Near, Pad,
	SearchError, Side, StationBroker, StationFound, StationRow, StationSearch,
	find_carrier_materials, find_markets, find_stations,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::sync::Arc;

/// The text of a refusal.
fn refusal<T>(answer: Result<T, SearchError>) -> String {
	match answer {
		Err(SearchError::Refused(refused)) => refused.0,
		Err(SearchError::Execution(cause)) => panic!("{cause:#}"),
		Ok(_) => panic!("answered"),
	}
}

struct Galaxy {
	_database: IsolatedDatabase,
	_server: IsolatedPostgres,
	db: PgConnection,
	writer: Writer,
}

impl Galaxy {
	/// A database that has only the typed tables.
	async fn new(systems: &[Value]) -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let mut writer = Writer::new(database.connect().await?).await?;
		let reports = systems
			.iter()
			.map(|system| spansh::read(system.to_string().as_bytes()))
			.collect::<Result<Vec<_>, _>>()?;
		writer.reports(reports).await?;
		Ok(Self {
			db,
			writer,
			_database: database,
			_server: server,
		})
	}

	async fn say(&mut self, schema: &str, at: &str, message: &Value) -> Result<()> {
		let mut message = message.clone();
		message["timestamp"] = json!(at);
		let envelope = json!({
			"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
			"header": {"gameversion": "4.5.0.0"}, "message": message,
		});
		let message: Message = eddn::read(envelope.to_string().as_bytes())?;
		self.writer.messages(vec![message]).await?;
		Ok(())
	}
}

/// Numbers that look random and are the same each time.
struct Dice(u32);

impl Dice {
	fn roll(&mut self, sides: u32) -> u32 {
		self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
		(self.0 >> 8) % sides
	}

	fn pick<T: Clone>(&mut self, from: &[T]) -> T {
		from[self.roll(u32::try_from(from.len()).unwrap()) as usize].clone()
	}
}

/// What one made-up station is like.
#[derive(Clone, Debug)]
struct Station {
	id: i64,
	system: u64,
	at: [f64; 3],
	kind: Option<&'static str>,
	/// Small, medium and large.
	pads: Option<[i32; 3]>,
	arrival_ls: Option<f64>,
	services: Vec<&'static str>,
	hours_ago: i32,
	/// How old the lists of modules and ships are, which is no less.
	goods_hours_ago: i32,
	/// Prices to buy and sell at, supply and demand of gold.
	gold: Option<[i32; 4]>,
	modules: Option<Vec<&'static str>>,
	ships: Option<Vec<&'static str>>,
}

const SERVICES: [&str; 4] = ["Vista Genomics", "Repair", "Shipyard", "Black Market"];
const KINDS: [Option<&str>; 8] = [
	Some("Coriolis Starport"),
	Some("Orbis Starport"),
	Some("Outpost"),
	Some("Planetary Port"),
	Some("Settlement"),
	Some("Drake-Class Carrier"),
	Some("Mega ship"),
	None,
];
const MODULES: [&str; 3] = [
	"int_hyperdrive_size5_class5",
	"int_fuelscoop_size4_class5",
	"hpt_pulselaser_fixed_small",
];

impl Station {
	fn roll(dice: &mut Dice, id: i64, system: u64, at: [f64; 3]) -> Self {
		let mut some = |from: &[&'static str]| -> Vec<&'static str> {
			from.iter().filter(|_| dice.roll(2) == 0).copied().collect()
		};
		let (services, modules, ships) = (
			some(&SERVICES),
			some(&MODULES),
			some(&["anaconda", "python"]),
		);
		let hours_ago = dice.pick(&[1, 20, 200, 2000]);
		Self {
			id,
			system,
			at,
			kind: dice.pick(&KINDS),
			pads: dice.pick(&[
				None,
				None,
				Some([1, 0, 0]),
				Some([2, 1, 0]),
				Some([4, 2, 1]),
			]),
			arrival_ls: dice.pick(&[None, Some(0.0), Some(10.0), Some(500.0), Some(90_000.0)]),
			services,
			hours_ago,
			goods_hours_ago: hours_ago * dice.pick(&[1, 1, 30]),
			gold: (dice.roll(5) > 0).then(|| {
				[
					dice.pick(&[0, 9000, 9100]),
					dice.pick(&[0, 8000, 8500, 9900]),
					dice.pick(&[0, 1, 400]),
					dice.pick(&[0, 1, 700]),
				]
			}),
			modules: (dice.roll(3) > 0).then_some(modules),
			ships: (dice.roll(3) > 0).then_some(ships),
		}
	}

	fn record(&self, now: chrono::DateTime<chrono::Utc>) -> Value {
		let ago = |hours: i32| {
			let time = now - chrono::Duration::hours(hours.into());
			time.format("%Y-%m-%dT%H:%M:%SZ").to_string()
		};
		let (time, goods) = (ago(self.hours_ago), ago(self.goods_hours_ago));
		let mut station = json!({
			"id": self.id, "name": format!("Port {}", self.id), "updateTime": time,
			"services": self.services,
		});
		let mut put = |field: &str, value: Option<Value>| {
			if let Some(value) = value {
				station[field] = value;
			}
		};
		put("type", self.kind.map(Into::into));
		put("distanceToArrival", self.arrival_ls.map(Into::into));
		put(
			"landingPads",
			self.pads.map(
				|[small, medium, large]| json!({"small": small, "medium": medium, "large": large}),
			),
		);
		put(
			"market",
			self.gold.map(|[buy, sell, supply, demand]| {
				json!({"updateTime": time, "commodities": [{"symbol": "Gold", "name": "Gold",
					"buyPrice": buy, "sellPrice": sell, "supply": supply, "demand": demand}]})
			}),
		);
		let symbols = |list: &Vec<&str>| -> Vec<Value> {
			list.iter()
				.map(|symbol| json!({"symbol": symbol, "name": symbol}))
				.collect()
		};
		put(
			"outfitting",
			self.modules
				.as_ref()
				.map(|list| json!({"updateTime": goods, "modules": symbols(list)})),
		);
		put(
			"shipyard",
			self.ships
				.as_ref()
				.map(|list| json!({"updateTime": goods, "ships": symbols(list)})),
		);
		station
	}

	fn distance(&self, center: [f64; 3]) -> f64 {
		(0..3)
			.map(|axis| (self.at[axis] - center[axis]).powi(2))
			.sum::<f64>()
			.sqrt()
	}

	/// The size of its largest pad, from 1 to 3.
	fn largest_pad(&self) -> Option<usize> {
		match (self.pads, self.kind) {
			(Some(pads), _) => (1..=3).rev().find(|size| pads[size - 1] > 0),
			(
				None,
				Some(
					"Coriolis Starport"
					| "Orbis Starport"
					| "Planetary Port"
					| "Drake-Class Carrier",
				),
			) => Some(3),
			(None, Some("Outpost")) => Some(2),
			_ => None,
		}
	}

	fn matches(&self, search: &StationSearch) -> bool {
		let has = |list: &Option<Vec<&str>>, wanted: &str| {
			list.as_ref().is_some_and(|list| list.contains(&wanted))
		};
		(search.include_carriers || self.kind != Some("Drake-Class Carrier"))
			&& search
				.services
				.iter()
				.all(|service| self.services.contains(&service.as_str()))
			&& search
				.modules
				.iter()
				.all(|module| has(&self.modules, &module.name))
			&& search.ships.iter().all(|ship| has(&self.ships, ship))
			&& search
				.min_pad
				.is_none_or(|pad| self.largest_pad().is_some_and(|size| size >= pad as usize))
			&& search.max_arrival_ls.is_none_or(|most| {
				self.arrival_ls
					.is_some_and(|arrival| arrival <= f64::from(most))
			})
			&& search.max_age_hours.is_none_or(|hours| {
				let goods = search.modules.len() + search.ships.len() > 0;
				// Without a complete report the time of the services is unknown.
				let complete = self.kind.is_some() && self.pads.is_some();
				self.hours_ago < hours
					&& (!goods || self.goods_hours_ago < hours)
					&& (search.services.is_empty() || complete)
			})
	}
}

fn roll_search(dice: &mut Dice) -> StationSearch {
	let pick = |from: &[&str], dice: &mut Dice| -> Vec<String> {
		from.iter()
			.filter(|_| dice.roll(6) == 0)
			.map(ToString::to_string)
			.collect()
	};
	StationSearch {
		services: pick(&SERVICES, dice),
		modules: pick(&MODULES, dice)
			.into_iter()
			.map(|name| ModuleFilter {
				name,
				..ModuleFilter::default()
			})
			.collect(),
		ships: pick(&["anaconda", "python"], dice),
		min_pad: dice.pick(&[
			None,
			None,
			Some(Pad::Small),
			Some(Pad::Medium),
			Some(Pad::Large),
		]),
		max_arrival_ls: dice.pick(&[None, None, Some(10.0), Some(1000.0)]),
		include_carriers: dice.roll(2) == 0,
		max_age_hours: dice.pick(&[None, None, Some(24), Some(500)]),
		..StationSearch::default()
	}
}

fn address([x, y, z]: [f64; 3], number: u64) -> SystemAddress {
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "places are near Sol"
	)]
	let cube = |at: f64, corner: f64| ((at + corner) / 1280.0) as u16;
	let cube = Cube::new(7, [cube(x, 49_985.0), cube(y, 40_985.0), cube(z, 24_105.0)]).unwrap();
	SystemAddress::from_parts(cube, number).unwrap()
}

fn system(name: &str, number: u64, at: [f64; 3], date: &str, stations: &[Value]) -> Value {
	json!({
		"id64": address(at, number).get(), "name": name, "date": date,
		"coords": {"x": at[0], "y": at[1], "z": at[2]}, "stations": stations,
	})
}

fn scatter(dice: &mut Dice, systems: u64) -> (Vec<Value>, Vec<Station>) {
	let now = chrono::Utc::now();
	let mut stations = Vec::new();
	let records = (0..systems)
		.map(|number| {
			let at = [0; 3].map(|_| f64::from(dice.roll(300)) - 150.0);
			let first = stations.len();
			for _ in 0..dice.roll(5) {
				let id = 1000 + i64::try_from(stations.len()).unwrap();
				stations.push(Station::roll(dice, id, address(at, number).get(), at));
			}
			let reported: Vec<_> = stations[first..]
				.iter()
				.map(|station| station.record(now))
				.collect();
			let date = "2026-01-01T00:00:00Z";
			system(&format!("Star {number}"), number, at, date, &reported)
		})
		.collect();
	(records, stations)
}

fn ids(found: &StationFound) -> Vec<i64> {
	found.rows.iter().map(|row| row.station.id.get()).collect()
}

fn market_ids(found: &MarketFound) -> Vec<i64> {
	found.rows.iter().map(|row| row.station.id.get()).collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn searches_agree_with_a_plain_filter() -> Result<()> {
	let mut dice = Dice(7);
	let (records, stations) = scatter(&mut dice, 400);
	let mut galaxy = Galaxy::new(&records).await?;
	let db = &mut galaxy.db;
	let mut sizes = Vec::new();
	for _ in 0..120 {
		let near = Near::new(
			[0; 3].map(|_| f64::from(dice.roll(200)) - 100.0),
			dice.pick(&[30.0, 80.0, 250.0]),
			dice.pick(&[1, 5, 100]),
		)
		.unwrap();
		let search = roll_search(&mut dice);
		let mut expected: Vec<_> = stations
			.iter()
			.filter(|station| station.distance(near.center()) <= near.radius_ly())
			.filter(|station| station.matches(&search))
			.collect();
		expected.sort_by(|a, b| {
			a.distance(near.center())
				.total_cmp(&b.distance(near.center()))
				.then(a.system.cmp(&b.system))
				.then(a.id.cmp(&b.id))
		});
		let first = |expected: &[&Station]| -> Vec<i64> {
			let first = expected.iter().take(near.limit());
			first.map(|station| station.id).collect()
		};
		let found = find_stations(db, &search, &near, DEFAULT_TIME).await?;
		assert!(found.search_complete);
		assert_eq!(ids(&found), first(&expected), "{near:?} {search:?}");
		sizes.push(expected.len());

		let side = dice.pick(&[Side::Buy, Side::Sell]);
		let market = MarketSearch {
			commodity: Some("gold".into()),
			side,
			order: dice.pick(&[MarketOrder::Price, MarketOrder::Distance]),
			min_quantity: dice.pick(&[None, Some(0), Some(300)]),
			max_market_age_hours: dice.pick(&[None, Some(100)]),
			station: search,
			..MarketSearch::default()
		};
		let offer = |station: &Station| {
			let [buy, sell, supply, demand] = station.gold?;
			let (price, quantity) = match side {
				Side::Buy => (-buy, supply),
				Side::Sell => (sell, demand),
			};
			let recent = market
				.max_market_age_hours
				.is_none_or(|hours| station.hours_ago < hours);
			(price != 0 && quantity >= market.min_quantity.unwrap_or(1) && recent).then_some(price)
		};
		expected.retain(|station| offer(station).is_some());
		if market.order == MarketOrder::Price {
			expected.sort_by_key(|station| std::cmp::Reverse(offer(station)));
		}
		let found = find_markets(db, &market, &near, DEFAULT_TIME).await?;
		assert!(found.search_complete);
		assert_eq!(market_ids(&found), first(&expected), "{near:?} {market:?}");
		sizes.push(expected.len());
	}
	assert!(sizes.contains(&0));
	assert!(sizes.iter().filter(|&&size| size > 0).count() > 100);
	assert!(sizes.iter().any(|&size| size > 100));
	Ok(())
}

const HOME: [f64; 3] = [10.0, 0.0, 0.0];
const AWAY: [f64; 3] = [0.0, 20.0, 0.0];

fn homes() -> Vec<Value> {
	let date = "2026-01-01T00:00:00Z";
	vec![
		system("Home", 1, HOME, date, &[]),
		system("Away", 2, AWAY, date, &[]),
	]
}

fn docked(name: &str, place: [f64; 3], number: u64, kind: &str) -> Value {
	json!({
		"event": "Docked", "StarSystem": name, "SystemAddress": address(place, number).get(),
		"StarPos": place, "MarketID": 3_700_000_000_u64, "StationName": "A1B-C2D", "StationType": kind,
		"DistFromStarLS": 5.0, "StationServices": ["vistagenomics"],
	})
}

fn gold(system: &str) -> Value {
	json!({
		"systemName": system, "stationName": "A1B-C2D", "marketId": 3_700_000_000_u64,
		"commodities": [{"name": "gold", "buyPrice": 9000, "sellPrice": 0, "stock": 50, "demand": 0}],
	})
}

fn near(radius_ly: f64) -> Near {
	Near::new([0.0; 3], radius_ly, 100).unwrap()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_market_counts_where_it_was_reported() -> Result<()> {
	let stations = StationSearch {
		include_carriers: true,
		services: vec!["Vista Genomics".into()],
		..StationSearch::default()
	};
	let markets = MarketSearch {
		commodity: Some("gold".into()),
		station: StationSearch {
			include_carriers: true,
			..StationSearch::default()
		},
		..MarketSearch::default()
	};
	let place = |row: &StationRow| {
		let system = row.station.system.as_ref();
		system
			.and_then(|system| system.name.clone())
			.unwrap_or_default()
	};
	let home = docked("Home", HOME, 1, "FleetCarrier");
	let away = docked("Away", AWAY, 2, "FleetCarrier");
	for (messages, station, market) in [
		// A message about a market names its system without the address.
		(
			vec![
				("journal/1", "01", &home),
				("commodity/3", "02", &gold("Home")),
			],
			"Home",
			Some("Home"),
		),
		(
			vec![
				("commodity/3", "01", &gold("Home")),
				("journal/1", "02", &home),
			],
			"Home",
			Some("Home"),
		),
		(
			vec![
				("journal/1", "01", &home),
				("commodity/3", "02", &gold("Away")),
			],
			"Away",
			Some("Away"),
		),
		// It has jumped since, and nobody has seen its market there.
		(
			vec![
				("commodity/3", "01", &gold("Home")),
				("journal/1", "02", &away),
			],
			"Away",
			None,
		),
	] {
		for backward in [false, true] {
			let mut messages = messages.clone();
			if backward {
				messages.reverse();
			}
			let mut galaxy = Galaxy::new(&homes()).await?;
			for (schema, day, message) in &messages {
				let at = format!("2026-01-{day}T12:00:00Z");
				galaxy.say(schema, &at, message).await?;
			}
			let db = &mut galaxy.db;
			let found = find_stations(db, &stations, &near(50.0), DEFAULT_TIME).await?;
			let places: Vec<_> = found.rows.iter().map(place).collect();
			assert_eq!(places, [station], "{messages:?}");
			let found = find_markets(db, &markets, &near(50.0), DEFAULT_TIME).await?;
			let places = found.rows.iter().map(|row| row.station.system.as_ref());
			let places: Vec<_> = places.map(|system| system?.name.as_deref()).collect();
			assert_eq!(places, Vec::from_iter(market.map(Some)), "{messages:?}");
		}
	}

	// The same jump, where the market is from before its place was recorded.
	let mut galaxy = Galaxy::new(&homes()).await?;
	galaxy
		.say("commodity/3", "2026-01-01T12:00:00Z", &gold("Home"))
		.await?;
	sqlx::raw_sql("UPDATE galaxy.station SET market_system = NULL")
		.execute(&mut galaxy.db)
		.await?;
	let found = find_markets(&mut galaxy.db, &markets, &near(50.0), DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 1);
	galaxy
		.say("journal/1", "2026-01-02T12:00:00Z", &away)
		.await?;
	let found = find_markets(&mut galaxy.db, &markets, &near(50.0), DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 0);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn carriers_are_known_by_type_or_by_who_may_dock() -> Result<()> {
	let time = "2026-01-02T00:00:00Z";
	let station = |id: i64, fields: &Value| {
		let mut station = json!({"id": id, "name": format!("Port {id}"), "updateTime": time,
			"services": ["Vista Genomics"]});
		let fields = fields.as_object().unwrap().clone();
		station.as_object_mut().unwrap().extend(fields);
		station
	};
	let stations = [
		station(1, &json!({"type": "Orbis Starport"})),
		station(2, &json!({"type": "Drake-Class Carrier"})),
		station(3, &json!({"type": "SquadronCarrier"})),
		station(4, &json!({"carrierDockingAccess": "all"})),
		station(5, &json!({})),
	];
	let mut galaxy = Galaxy::new(&[system("Home", 1, HOME, time, &stations)]).await?;
	for (include_carriers, expected) in [(false, vec![1, 5]), (true, vec![1, 2, 3, 4, 5])] {
		let search = StationSearch {
			include_carriers,
			..StationSearch::default()
		};
		let found = find_stations(&mut galaxy.db, &search, &near(50.0), DEFAULT_TIME).await?;
		assert_eq!(ids(&found), expected);
	}
	let found = find_stations(
		&mut galaxy.db,
		&StationSearch {
			min_pad: Some(Pad::Large),
			..StationSearch::default()
		},
		&near(50.0),
		DEFAULT_TIME,
	)
	.await?;
	assert_eq!(ids(&found), [1]);
	let station = &found.rows[0].station;
	assert_eq!(station.largest_pad, Some(Pad::Large));
	assert_eq!(station.pads.large, None, "nobody counted");
	assert_eq!(station.docked_at, None);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_station_is_in_space_or_on_the_ground_or_nobody_knows() -> Result<()> {
	let mut galaxy = Galaxy::new(&homes()).await?;
	sqlx::raw_sql(
		"INSERT INTO galaxy.station (id, system_address, updated_at, x, y, z, source, kind, body_id,
			latitude_deg, longitude_deg, name, given_name)
		SELECT t.id, s.address, now(), s.x, s.y, s.z, 3, t.kind, t.body, t.latitude, 0, t.name, t.given
		FROM (SELECT * FROM galaxy.system ORDER BY address LIMIT 1) AS s, (VALUES
			(1, 1, NULL::smallint, NULL::real, 'Starport', NULL),
			(2, 10, 4, 1.5, 'Port', NULL),
			(3, 11, NULL, NULL, 'Outpost on the ground', NULL),
			(4, 11, 4, NULL, 'System Colonisation Ship', NULL),
			(5, 11, NULL, NULL, '$EXT_PANEL_ColonisationShip; Example', 'Example Reach'),
			(6, 11, 4, NULL, 'Stronghold Carrier', NULL),
			(7, NULL, 4, NULL, 'Refinery without a type', NULL),
			(8, NULL, NULL, 0, 'Site on the equator', NULL),
			(9, NULL, NULL, NULL, 'Anything', NULL),
			(10, 6, 4, 1.5, 'Outpost that somebody saw below', NULL)
		) AS t (id, kind, body, latitude, name, given)",
	)
	.execute(&mut galaxy.db)
	.await?;
	let mut found = Vec::new();
	for surface in [Some(false), Some(true), None] {
		let search = StationSearch {
			surface,
			..StationSearch::default()
		};
		let rows = find_stations(&mut galaxy.db, &search, &near(100.0), DEFAULT_TIME).await?;
		found.push(rows);
	}
	assert_eq!(ids(&found[0]), [1, 4, 5, 6]);
	assert_eq!(ids(&found[1]), [2, 3, 7, 8, 10]);
	assert_eq!(ids(&found[2]).len(), 10);
	let [first, second] = [0, 1].map(|row| &found[1].rows[row].station);
	let degrees = |angle: &Option<Measurement>| angle.as_ref().map(Measurement::get);
	assert_eq!(degrees(&first.latitude_deg), Some(1.5));
	assert_eq!(degrees(&first.longitude_deg), Some(0.0));
	assert_eq!(second.latitude_deg, None);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn what_few_stations_sell_is_found_at_any_distance() -> Result<()> {
	let time = "2026-01-02T00:00:00Z";
	let port = |id: i64, modules: &[&str], goods: &Value| {
		let modules: Vec<_> = modules
			.iter()
			.map(|symbol| json!({"symbol": symbol, "name": symbol}))
			.collect();
		json!({
			"id": id, "name": format!("Port {id}"), "type": "Orbis Starport", "updateTime": time,
			"outfitting": {"updateTime": time, "modules": modules},
			"market": {"updateTime": time, "commodities": goods},
		})
	};
	let common = "int_hyperdrive_size5_class5";
	let rare = "int_fuelscoop_size4_class5";
	let goods = json!([{"symbol": "LavianBrandy", "name": "Lavian Brandy", "buyPrice": 70,
		"sellPrice": 60, "supply": 10, "demand": 0}]);
	let far = [0.0, 0.0, 9000.0];
	let mut galaxy = Galaxy::new(&[
		system("Home", 1, HOME, time, &[port(1, &[common], &json!([]))]),
		system("Away", 2, AWAY, time, &[port(2, &[], &json!([]))]),
		system("Far", 3, far, time, &[port(3, &[common, rare], &goods)]),
	])
	.await?;
	let db = &mut galaxy.db;
	let selling = |module: &str| StationSearch {
		modules: vec![ModuleFilter {
			name: module.into(),
			..ModuleFilter::default()
		}],
		..StationSearch::default()
	};
	let anywhere = near(50_000.0);
	for (search, expected) in [
		(selling(common), vec![1, 3]),
		(selling(rare), vec![3]),
		(selling("hpt_pulselaser_fixed_small"), vec![]),
	] {
		let found = find_stations(db, &search, &anywhere, DEFAULT_TIME).await?;
		assert!(found.search_complete, "{search:?}");
		assert_eq!(ids(&found), expected, "{search:?}");
		for row in &found.rows {
			let modules_at = row.station.modules_at.as_ref().unwrap();
			assert_eq!(modules_at.as_str(), "2026-01-02T00:00:00+00:00");
		}
	}
	let found = find_stations(db, &selling(rare), &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(ids(&found), [] as [i64; 0], "too far away");
	let unknown = find_stations(db, &selling("warp core"), &anywhere, DEFAULT_TIME).await;
	assert_eq!(refusal(unknown), "no module is like \"warp core\"");

	let brandy = MarketSearch {
		commodity: Some("Lavian Brandy".into()),
		..MarketSearch::default()
	};
	let found = find_markets(db, &brandy, &anywhere, DEFAULT_TIME).await?;
	assert!(found.search_complete);
	assert_eq!(market_ids(&found), [3]);
	let row = found.rows.first().context("a market")?;
	assert_eq!((row.buy_price, row.supply), (70, 10));
	assert_eq!(row.commodity, "Lavian Brandy");
	Ok(())
}

/// How many rows of a table were read so far.
async fn reads(db: &mut PgConnection, table: &str) -> Result<i64> {
	sqlx::raw_sql("SELECT pg_stat_force_next_flush()")
		.execute(&mut *db)
		.await?;
	Ok(sqlx::query_scalar(
		"SELECT seq_tup_read + idx_tup_fetch FROM pg_stat_user_tables
		WHERE schemaname = 'galaxy' AND relname = $1",
	)
	.bind(table)
	.fetch_one(db)
	.await?)
}

/// Every station trades steel, so a wide radius has far more markets than a search
/// can read, and carriers, which do not count, have the best prices.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn what_every_station_trades_is_ranked_at_any_distance() -> Result<()> {
	const PRICES: &str = "INSERT INTO galaxy.market (station_id, commodity_id, buy_price,
			sell_price, supply, demand)
		SELECT s, c, CASE WHEN s % 3 = 0 THEN 1 ELSE 3000 + s * 7919 % 5000 END,
			CASE WHEN s % 3 = 0 THEN 99999 ELSE 2000 + s * 6151 % 5000 END, s % 4 * 500, s % 5 * 500
		FROM generate_series(1, 40000) AS s, unnest($1) AS c";
	let mut galaxy = Galaxy::new(&[]).await?;
	let db = &mut galaxy.db;
	sqlx::raw_sql(
		"INSERT INTO galaxy.station (id, system_address, updated_at, market_at, x, y, z, kind,
			source, large_pads, medium_pads, small_pads)
		SELECT s, s, now(), now(), s * 31 % 601 - 300, s * 17 % 201 - 100, s * 7 % 503 - 250,
			CASE WHEN s % 3 = 0 THEN 8 ELSE 1 END, 1, s % 2, 1, 1
		FROM generate_series(1, 40000) AS s",
	)
	.execute(&mut *db)
	.await?;
	let steel: Vec<i16> =
		sqlx::query_scalar("SELECT id FROM galaxy.commodity WHERE lower(symbol) = 'steel'")
			.fetch_all(&mut *db)
			.await?;
	let rares: Vec<i16> =
		sqlx::query_scalar("SELECT id FROM galaxy.commodity WHERE rare ORDER BY id LIMIT 2")
			.fetch_all(&mut *db)
			.await?;
	assert_eq!((steel.len(), rares.len()), (1, 2));
	sqlx::query(PRICES)
		.bind([steel.clone(), rares.clone()].concat())
		.execute(&mut *db)
		.await?;
	sqlx::raw_sql("ANALYZE galaxy.station")
		.execute(&mut *db)
		.await?;
	// An index tells only of pages that were vacuumed which rows are there.
	sqlx::raw_sql("VACUUM (ANALYZE) galaxy.market")
		.execute(&mut *db)
		.await?;
	for (radius_ly, rare, side, order) in [
		(50_000.0, false, Side::Buy, MarketOrder::Price),
		(50_000.0, false, Side::Sell, MarketOrder::Price),
		(50_000.0, false, Side::Buy, MarketOrder::Distance),
		(50_000.0, true, Side::Sell, MarketOrder::Price),
		(120.0, false, Side::Sell, MarketOrder::Price),
	] {
		let search = MarketSearch {
			commodity: (!rare).then(|| "Steel".into()),
			rare,
			side,
			order,
			station: StationSearch {
				min_pad: Some(Pad::Large),
				..StationSearch::default()
			},
			..MarketSearch::default()
		};
		let (price, quantity) = match side {
			Side::Buy => ("buy_price", "supply"),
			Side::Sell => ("-sell_price", "demand"),
		};
		let first = match order {
			MarketOrder::Price => price,
			MarketOrder::Distance => "kind",
		};
		let expected: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT station_id FROM galaxy.market AS m JOIN galaxy.station AS t ON t.id = station_id
			WHERE commodity_id = ANY($1) AND {quantity} > 0 AND kind = 1 AND large_pads > 0
				AND sqrt(t.x::float8 ^ 2 + t.y::float8 ^ 2 + t.z::float8 ^ 2) <= $2
			ORDER BY {first}, sqrt(t.x::float8 ^ 2 + t.y::float8 ^ 2 + t.z::float8 ^ 2),
				system_address, commodity_id LIMIT 100",
		)))
		.bind(if rare { &rares } else { &steel })
		.bind(radius_ly)
		.fetch_all(&mut *db)
		.await?;
		let start = std::time::Instant::now();
		let before = reads(db, "market").await?;
		let found = find_markets(db, &search, &near(radius_ly), DEFAULT_TIME).await?;
		assert!(found.search_complete, "{search:?}");
		let most = DEFAULT_TIME + std::time::Duration::from_secs(1);
		assert!(start.elapsed() <= most, "{search:?}");
		assert_eq!(market_ids(&found), expected, "{search:?}");
		assert_eq!(expected.len(), 100);
		// The third of the stations that are carriers have the best prices. It passes
		// them in the index, and reads little more than the answer.
		let read = reads(db, "market").await? - before;
		assert!(read <= 400, "{search:?} read {read}");
	}
	Ok(())
}

/// A made-up carrier and what it sells and buys of one material: price and number.
struct Carrier {
	id: i64,
	at: [f64; 3],
	sale: Option<(i32, i32)>,
	purchase: Option<(i32, i32)>,
}

impl Carrier {
	fn roll(dice: &mut Dice, number: i64) -> Self {
		let mut offer = || {
			let price = dice.pick(&[None, Some(100), Some(200), Some(300)])?;
			Some((price, dice.pick(&[1, 5, 50])))
		};
		Self {
			id: 3_700_000_000 + number,
			// No two are equally far away.
			at: [
				f64::from(i32::try_from(number * 37 % 401).unwrap()),
				5.0,
				0.0,
			],
			sale: offer(),
			purchase: offer(),
		}
	}

	/// Its list, with a second material so that mixed up prices are noticed.
	fn message(&self) -> Value {
		let mut sales = json!({"9": {"name": "Graphene", "price": 7, "stock": 900}});
		if let Some((price, stock)) = self.sale {
			sales["8"] = json!({"name": "Aerogel", "price": price, "stock": stock});
		}
		let mut purchases = vec![json!({"name": "Graphene", "price": 7, "outstanding": 900})];
		if let Some((price, left)) = self.purchase {
			purchases.push(json!({"name": "Aerogel", "price": price, "outstanding": left}));
		}
		json!({"event": "FCMaterials", "MarketID": self.id, "CarrierID": "A1B-C2D",
			"Items": {"sales": sales, "purchases": purchases}})
	}
}

/// The IDs, prices and numbers that a plain filter finds.
fn filter_carriers(
	carriers: &[Carrier],
	search: &CarrierMaterialSearch,
	near: &Near,
) -> Vec<(i64, i32, i32)> {
	let is_sale = search.side == Side::Buy;
	let mut found: Vec<_> = carriers
		.iter()
		.filter_map(|carrier| {
			let offer = if is_sale {
				carrier.sale
			} else {
				carrier.purchase
			};
			let (price, quantity) = offer?;
			// What is better is less.
			let sign = if is_sale { 1 } else { -1 };
			let distance = carrier.at[0].hypot(carrier.at[1]);
			let fits = distance <= near.radius_ly()
				&& quantity >= search.min_quantity.unwrap_or(1)
				&& search
					.price_limit
					.is_none_or(|limit| price * sign <= limit * sign);
			let rank = match search.order {
				MarketOrder::Distance => 0,
				MarketOrder::Price => price * sign,
			};
			fits.then_some((rank, distance, (carrier.id, price, quantity)))
		})
		.collect();
	found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
	found.truncate(near.limit());
	found.into_iter().map(|(.., offer)| offer).collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn carriers_are_found_by_what_their_bar_trades() -> Result<()> {
	let mut dice = Dice(11);
	let time = "2026-01-02T00:00:00Z";
	let carriers: Vec<_> = (0..150)
		.map(|number| Carrier::roll(&mut dice, number))
		.collect();
	let records: Vec<_> = (0..)
		.zip(&carriers)
		.map(|(number, carrier)| {
			let station = json!({"id": carrier.id, "name": format!("A1B-{number:03}"),
				"type": "Drake-Class Carrier", "updateTime": time});
			let name = format!("Star {number}");
			system(&name, number, carrier.at, time, &[station])
		})
		.collect();
	let mut galaxy = Galaxy::new(&records).await?;
	let later = "2026-01-03T00:00:00Z";
	for carrier in &carriers {
		let message = carrier.message();
		galaxy.say("fcmaterials_capi/1", later, &message).await?;
	}
	let db = &mut galaxy.db;
	for _ in 0..80 {
		let near = near(dice.pick(&[30.0, 100.0, 5_000.0]))
			.with_limit(dice.pick(&[1, 5, 100]))
			.unwrap();
		let search = CarrierMaterialSearch {
			material: dice.pick(&["Aerogel", "aerogel"]).into(),
			side: dice.pick(&[Side::Buy, Side::Sell]),
			min_quantity: dice.pick(&[None, Some(5), Some(20)]),
			price_limit: dice.pick(&[None, None, Some(200)]),
			order: dice.pick(&[MarketOrder::Price, MarketOrder::Distance]),
			max_age_hours: None,
		};
		let found = find_carrier_materials(db, &search, &near, DEFAULT_TIME).await?;
		assert!(found.search_complete);
		let offers: Vec<_> = found
			.rows
			.iter()
			.map(|row| (row.station.id.get(), row.price, row.quantity))
			.collect();
		let expected = filter_carriers(&carriers, &search, &near);
		assert_eq!(offers, expected, "{near:?} {search:?}");
		for row in &found.rows {
			assert_eq!(row.material, "Aerogel");
			assert_eq!(row.materials_at.as_str(), "2026-01-03T00:00:00+00:00");
			assert_eq!(row.placed_at.as_str(), "2026-01-02T00:00:00+00:00");
		}
	}
	// Keep all four ordering/side combinations explicit, independently of the
	// randomized smaller-radius, quantity and price-filter cases above.
	for side in [Side::Buy, Side::Sell] {
		for order in [MarketOrder::Price, MarketOrder::Distance] {
			let search = CarrierMaterialSearch {
				material: "Aerogel".into(),
				side,
				order,
				..CarrierMaterialSearch::default()
			};
			let near = near(5_000.0);
			let found = find_carrier_materials(db, &search, &near, DEFAULT_TIME).await?;
			assert!(found.search_complete);
			let offers: Vec<_> = found
				.rows
				.iter()
				.map(|row| (row.station.id.get(), row.price, row.quantity))
				.collect();
			assert_eq!(offers, filter_carriers(&carriers, &search, &near));
		}
	}
	let stale = CarrierMaterialSearch {
		material: "aerogel".into(),
		max_age_hours: Some(1),
		..CarrierMaterialSearch::default()
	};
	let found = find_carrier_materials(db, &stale, &near(5_000.0), DEFAULT_TIME).await?;
	assert_eq!(found.rows, [] as [edd_galaxy_search::CarrierMaterialRow; 0]);
	let unknown = CarrierMaterialSearch::default();
	let unknown = find_carrier_materials(db, &unknown, &near(50.0), DEFAULT_TIME).await;
	assert_eq!(refusal(unknown), "unknown onfoot material \"\"");
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn the_best_of_many_carriers_are_looked_up_first() -> Result<()> {
	let mut galaxy = Galaxy::new(&[]).await?;
	let db = &mut galaxy.db;
	sqlx::raw_sql(
		"INSERT INTO galaxy.station (id, system_address, updated_at, x, y, z, kind, source)
		SELECT s, s, now(), s * 31 % 601 - 300, s * 17 % 201 - 100, s * 7 % 503 - 250, 8, 1
		FROM generate_series(1, 20000) AS s;
		INSERT INTO galaxy.carrier_material (station_id, observed_at, is_sale, materials, prices, quantities)
		SELECT s, now(), true, ARRAY[m.id], ARRAY[1000 + s * 7919 % 20000], ARRAY[5]
		FROM generate_series(1, 20000) AS s, galaxy.onfoot_material AS m WHERE m.symbol = 'aerogel';
		ANALYZE galaxy.station; ANALYZE galaxy.carrier_material",
	)
	.execute(&mut *db)
	.await?;
	let search = CarrierMaterialSearch {
		material: "Aerogel".into(),
		..CarrierMaterialSearch::default()
	};
	let before = reads(db, "station").await?;
	let found = find_carrier_materials(db, &search, &near(50_000.0), DEFAULT_TIME).await?;
	let read = reads(db, "station").await? - before;
	assert!(found.search_complete);
	assert_eq!(found.rows.len(), 100);
	assert_eq!(found.rows[99].price, 1099);
	// These station records have no separate placed_at or matching system row.
	// The original query's timestamp fallback and null system must survive.
	for row in &found.rows {
		assert_eq!(row.placed_at, row.station.updated_at);
		assert!(row.station.system.is_none());
		let wire = serde_json::to_value(row)?;
		assert!(wire["system"].is_null());
		assert!(wire["id"].is_string());
		assert!(wire.get("station").is_none());
	}
	assert!(read < 1_000, "read {read} carriers");
	Ok(())
}

/// Stations with brokers, 1 the nearest and 4 the farthest.
async fn brokers() -> Result<Galaxy> {
	let time = "2026-01-02T00:00:00Z";
	let broker = |id: i64| {
		json!({"id": id, "name": format!("Port {id}"), "type": "Coriolis Starport",
			"updateTime": time, "services": ["Technology Broker"]})
	};
	Galaxy::new(&[
		system("One", 1, [1.0, 0.0, 0.0], time, &[broker(1)]),
		system("Two", 2, [2.0, 0.0, 0.0], time, &[broker(2)]),
		system("Three", 3, [3.0, 0.0, 0.0], time, &[broker(3)]),
		system("Four", 4, [4.0, 0.0, 0.0], time, &[broker(4)]),
	])
	.await
}

/// Station 2 has no report, and an older one of station 1 disagrees.
fn broker_reports() -> Arc<BrokerReports> {
	let report = |kind, source, at: &str| BrokerEvidence {
		broker_type: kind,
		source,
		observed_at: at.parse().unwrap(),
	};
	let station = |evidence| StationBroker {
		evidence,
		observed_unlocks: Vec::new(),
	};
	Arc::new(BrokerReports {
		stations: [
			(
				1,
				station(vec![
					report(
						BrokerType::Human,
						BrokerSource::JournalUnlock,
						"2026-05-01T00:00:00Z",
					),
					report(
						BrokerType::Guardian,
						BrokerSource::JournalUnlock,
						"2025-01-01T00:00:00Z",
					),
				]),
			),
			(
				3,
				station(vec![report(
					BrokerType::Human,
					BrokerSource::JournalUnlock,
					"2026-05-20T00:00:00Z",
				)]),
			),
			(
				4,
				station(vec![report(
					BrokerType::Guardian,
					BrokerSource::JournalUnlock,
					"2026-05-10T00:00:00Z",
				)]),
			),
		]
		.into(),
		coverage: json!({}),
	})
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_kind_of_broker_is_chosen_before_the_nearest() -> Result<()> {
	let mut galaxy = brokers().await?;
	let reports = broker_reports();
	let one = near(50.0).with_limit(1).unwrap();
	for (kind, expected) in [
		(BrokerType::Guardian, vec![4]),
		(BrokerType::Human, vec![1]),
	] {
		let search = StationSearch {
			technology_broker_type: Some(kind),
			broker_reports: Some(Arc::clone(&reports)),
			..StationSearch::default()
		};
		let found = find_stations(&mut galaxy.db, &search, &one, DEFAULT_TIME).await?;
		assert!(found.search_complete, "{kind:?}");
		assert_eq!(ids(&found), expected, "{kind:?}");
		let broker = found.rows[0].technology_broker.as_ref().unwrap();
		assert_eq!(broker.verdict.status, BrokerStatus::Verified);
		assert_eq!(broker.verdict.contradicted, kind == BrokerType::Human);
	}
	let generic = StationSearch {
		services: vec!["technology_broker".into()],
		broker_reports: Some(Arc::clone(&reports)),
		..StationSearch::default()
	};
	let found = find_stations(&mut galaxy.db, &generic, &near(50.0), DEFAULT_TIME).await?;
	assert_eq!(ids(&found), [1, 2, 3, 4]);
	let broker = found.rows[1].technology_broker.as_ref().unwrap();
	assert_eq!(broker.verdict.status, BrokerStatus::Unknown);
	let unreported = StationSearch {
		technology_broker_type: Some(BrokerType::Guardian),
		..StationSearch::default()
	};
	let refused = find_stations(&mut galaxy.db, &unreported, &one, DEFAULT_TIME).await;
	assert!(matches!(refused, Err(SearchError::Refused(_))));
	Ok(())
}

/// An offer has the verdict on the broker, if a kind was asked for.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn offers_say_which_kind_of_broker_the_station_has() -> Result<()> {
	let mut galaxy = brokers().await?;
	let one = near(50.0).with_limit(1).unwrap();
	sqlx::raw_sql(
		"UPDATE galaxy.station SET market_at = updated_at;
		INSERT INTO galaxy.market (station_id, commodity_id, buy_price, sell_price, supply, demand)
			SELECT s.id, c.id, 9000, 0, 50, 0 FROM galaxy.station AS s, galaxy.commodity AS c
			WHERE lower(c.symbol) = 'gold'",
	)
	.execute(&mut galaxy.db)
	.await?;
	let mut gold = MarketSearch {
		commodity: Some("gold".into()),
		station: StationSearch {
			technology_broker_type: Some(BrokerType::Human),
			broker_reports: Some(broker_reports()),
			..StationSearch::default()
		},
		..MarketSearch::default()
	};
	let found = find_markets(&mut galaxy.db, &gold, &one, DEFAULT_TIME).await?;
	assert_eq!(market_ids(&found), [1]);
	let broker = found.rows[0].technology_broker.as_ref().context("broker")?;
	assert_eq!(broker.broker_type, Some(BrokerType::Human));
	assert_eq!(broker.status, BrokerStatus::Verified);
	assert!(broker.contradicted && broker.age_hours.is_some());
	gold.station.technology_broker_type = None;
	let found = find_markets(&mut galaxy.db, &gold, &one, DEFAULT_TIME).await?;
	assert_eq!(found.rows[0].technology_broker, None);
	Ok(())
}
