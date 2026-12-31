#![cfg(unix)]
//! Searches in a small made-up galaxy in a PostgreSQL server of the test's own.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	eddn,
	names::generated_name,
	spansh,
};
use edd_galaxy_search::{
	BatchRead, BodyCount, BodyOrder, BodySearch, ChangeSearch, Checkpoint, DEFAULT_TIME, Execution,
	FarmingOrder, Found, HistorySearch, HotspotAnswer, HotspotSearch, MarketFound, MarketOrder,
	MarketSearch, MaterialFilter, MaterialSearch, ModuleFilter, Near, Pad, Refused, SearchError,
	Side, SignalFilter, StationFound, StationId, StationRead, StationSearch, SystemRead,
	SystemSearch, TradeSearch, Trader, find_bodies, find_changes, find_hotspot_rings,
	find_hotspots, find_markets, find_material_farms, find_materials, find_stations, find_systems,
	find_systems_with_execution, find_trades,
	governor::{Account, Decision, Limits, Outcome, Shadow},
	list_terms, positions, read_batch, read_history, read_station, read_station_facts, read_system,
	read_systems, search_hotspots,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::Duration;

const AT: &str = "2026-01-02T00:00:00Z";

struct Galaxy {
	_database: IsolatedDatabase,
	_server: IsolatedPostgres,
	db: PgConnection,
	writer: Writer,
}

impl Galaxy {
	async fn new(systems: &[Value]) -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let mut galaxy = Self {
			writer: Writer::new(database.connect().await?).await?,
			db,
			_database: database,
			_server: server,
		};
		galaxy.write(systems).await?;
		Ok(galaxy)
	}

	async fn write(&mut self, systems: &[Value]) -> Result<()> {
		let reports = systems
			.iter()
			.map(|system| spansh::read(system.to_string().as_bytes()))
			.collect::<Result<Vec<_>, _>>()?;
		self.writer.reports(reports).await?;
		Ok(())
	}
}

fn near(radius_ly: f64) -> Near {
	Near::new([0.0; 3], radius_ly, 10).unwrap()
}

/// A system with the addresses of its bodies, which contain its own.
fn system(name: &str, number: u64, at: [f64; 3], fields: &Value) -> Value {
	let address = address(at, number).get();
	let mut system = with(
		json!({
			"id64": address, "name": name, "date": AT,
			"coords": {"x": at[0], "y": at[1], "z": at[2]},
		}),
		fields,
	);
	for body in system["bodies"].as_array_mut().into_iter().flatten() {
		body["id64"] = json!(address + (body["bodyId"].as_u64().unwrap() << 55));
	}
	system
}

/// An address for the place, with a number of the system's own.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "places are near Sol"
)]
fn address([x, y, z]: [f64; 3], number: u64) -> SystemAddress {
	let cube = |at: f64, corner: f64| ((at + corner) / 1280.0) as u16;
	let cube = Cube::new(7, [cube(x, 49_985.0), cube(y, 40_985.0), cube(z, 24_105.0)]).unwrap();
	SystemAddress::from_parts(cube, number).unwrap()
}

fn with(mut value: Value, fields: &Value) -> Value {
	value
		.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	value
}

fn planet(system: &str, id: u8, fields: &Value) -> Value {
	with(
		json!({
			"bodyId": id, "name": format!("{system} {id}"), "type": "Planet", "subType": "Rocky body",
			"parents": [{"Star": 0}], "updateTime": AT, "earthMasses": 0.5, "isLandable": true,
			"gravity": 0.2, "distanceToArrival": 100.0 * f64::from(id),
		}),
		fields,
	)
}

fn station(name: &str, id: u32, fields: &Value) -> Value {
	with(
		json!({
			"id": id, "name": name, "type": "Coriolis Starport", "updateTime": AT,
			"primaryEconomy": "Refinery", "economies": {"Refinery": 100.0}, "government": "Democracy",
			"controllingFaction": "Red", "distanceToArrival": 50.0, "services": ["Dock", "Market"],
			"landingPads": {"small": 1, "medium": 2, "large": 3},
		}),
		fields,
	)
}

/// Goods as symbol, price to buy, price to sell, supply and demand.
fn market(at: &str, goods: &[(&str, i32, i32, i32, i32)]) -> Value {
	let goods: Vec<_> = goods
		.iter()
		.map(|(symbol, buy, sell, supply, demand)| {
			json!({"symbol": symbol, "name": symbol, "buyPrice": buy, "sellPrice": sell,
				"supply": supply, "demand": demand})
		})
		.collect();
	json!({"updateTime": at, "commodities": goods, "prohibitedCommodities": ["Slaves"]})
}

fn names(rows: &[Value]) -> Vec<&str> {
	rows.iter()
		.map(|row| row["name"].as_str().unwrap_or_default())
		.collect()
}

fn station_names(found: &StationFound) -> Vec<&str> {
	let names = found.rows.iter().map(|row| row.station.name.as_deref());
	names.map(Option::unwrap_or_default).collect()
}

fn market_names(found: &MarketFound) -> Vec<&str> {
	let names = found.rows.iter().map(|row| row.station.name.as_deref());
	names.map(Option::unwrap_or_default).collect()
}

fn texts(values: &[&str]) -> Vec<String> {
	values.iter().map(ToString::to_string).collect()
}

/// Inhabited Alpha with stations, empty Beta with rings and Gamma without
/// anything nearby, and Delta far away.
fn example() -> Vec<Value> {
	let ring = |system: &str, letter: &str, class: &str| {
		json!({"name": format!("{system} 2 {letter} Ring"), "type": class, "mass": 1.0,
			"innerRadius": 2000.0, "outerRadius": 3000.0})
	};
	vec![
		system(
			"Alpha",
			1,
			[10.0, 0.0, 0.0],
			&json!({
				"population": 5_000, "allegiance": "Federation", "government": "Democracy",
				"primaryEconomy": "Refinery", "security": "Low", "bodyCount": 2,
				"controllingFaction": {"name": "Red"},
				"factions": [
					{"name": "Red", "influence": 0.6, "state": "War", "government": "Democracy", "allegiance": "Federation"},
					{"name": "Blue", "influence": 0.4, "state": "None", "government": "Anarchy", "allegiance": "Independent"},
				],
				"bodies": [
					{"bodyId": 0, "name": "Alpha", "type": "Star", "subType": "K (Yellow-Orange) Star",
						"mainStar": true, "updateTime": AT, "distanceToArrival": 0.0},
					planet("Alpha", 1, &json!({"materials": {"Iron": 20.0, "Polonium": 0.5}})),
				],
				"stations": [
					station("Port", 1000, &json!({
						"services": ["Dock", "Market", "Material Trader", "Shipyard"],
						"market": market(AT, &[("Gold", 100, 90, 500, 0), ("Platinum", 0, 900, 0, 50)]),
						"shipyard": {"updateTime": AT, "ships": [{"symbol": "Anaconda", "name": "Anaconda"}]},
						"outfitting": {"updateTime": AT, "modules": [{"symbol": "Int_Hyperdrive_Size5_Class5",
							"name": "Frame Shift Drive", "class": 5, "rating": "A", "category": "standard"}]},
					})),
					station("Outpost", 1001, &json!({
						"type": "Outpost", "landingPads": {"small": 1, "medium": 1, "large": 0},
						"controllingFaction": "Blue",
						"market": market(AT, &[("Gold", 0, 250, 0, 500), ("LavianBrandy", 70, 60, 10, 0)]),
					})),
				],
			}),
		),
		system(
			"Beta",
			2,
			[0.0, 22.0, 0.0],
			&json!({
				"population": 0, "bodyCount": 2,
				"bodies": [
					planet("Beta", 1, &json!({
						"materials": {"Iron": 18.0, "Polonium": 0.9}, "gravity": 1.5,
						"atmosphereType": "Thin Argon", "surfacePressure": 0.0625,
						"volcanismType": "Major Silicate Vapour Geysers",
						"signals": {"signals": {"$SAA_SignalType_Biological;": 4},
							"genuses": ["$Codex_Ent_Bacterial_Genus_Name;"], "updateTime": AT},
					})),
					planet("Beta", 2, &json!({
						"subType": "Class I gas giant", "isLandable": false, "reserveLevel": "Pristine",
						"rings": [
							with(ring("Beta", "A", "Metallic"), &json!({"signals": {"signals": {"Platinum": 2}, "updateTime": AT}})),
							with(ring("Beta", "B", "Icy"), &json!({"signals": {"signals": {"Alexandrite": 1}, "updateTime": AT}})),
						],
					})),
				],
			}),
		),
		system("Gamma", 3, [0.0, 0.0, -60.0], &json!({"population": 0})),
		system(
			"Delta",
			4,
			[-70.0, 0.0, 0.0],
			&json!({
				"population": 9_000, "allegiance": "Empire", "government": "Patronage",
				"primaryEconomy": "Industrial", "security": "High",
				"stations": [
					station("Camp", 1002, &json!({
						"type": "Settlement", "primaryEconomy": "Industrial", "government": "Patronage",
						"services": ["Dock", "Material Trader"],
						"market": market(AT, &[("Gold", 120, 110, 500, 500), ("Platinum", 0, 1200, 0, 5)]),
					})),
					station("K2A-B3C", 1003, &json!({"type": "Drake-Class Carrier", "controllingFaction": "FleetCarrier",
						"primaryEconomy": "Private Enterprise", "carrierName": "EXAMPLE SHIP"})),
				],
			}),
		),
	]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
#[expect(
	clippy::too_many_lines,
	reason = "a list of filters with what they find"
)]
async fn bodies_match_every_filter() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let material = |name: &str, min_percent| MaterialFilter {
		name: name.into(),
		min_percent,
	};
	let signal = |name: &str, min_count| SignalFilter {
		name: name.into(),
		min_count,
		include_unconfirmed: false,
	};
	let any = BodySearch::default;
	for (search, expected) in [
		(any(), vec!["Alpha", "Alpha 1", "Beta 1", "Beta 2"]),
		(
			BodySearch {
				landable: Some(true),
				..any()
			},
			vec!["Alpha 1", "Beta 1"],
		),
		(
			BodySearch {
				classes: texts(&["K"]),
				..any()
			},
			vec!["Alpha"],
		),
		(
			BodySearch {
				materials: vec![material("Polonium", 0.4)],
				order: BodyOrder::Material,
				..any()
			},
			vec!["Beta 1", "Alpha 1"],
		),
		(
			BodySearch {
				materials: vec![material("polonium", 0.6)],
				..any()
			},
			vec!["Beta 1"],
		),
		(
			BodySearch {
				max_gravity_g: Some(1.0),
				landable: Some(true),
				..any()
			},
			vec!["Alpha 1"],
		),
		(
			BodySearch {
				volcanic: Some(true),
				..any()
			},
			vec!["Beta 1"],
		),
		(
			BodySearch {
				signals: vec![signal("biological", Some(3)), signal("bacterium", None)],
				..any()
			},
			vec!["Beta 1"],
		),
		(
			BodySearch {
				signals: vec![signal("platinum", Some(2))],
				ring_classes: texts(&["metallic"]),
				reserves: texts(&["pristine"]),
				..any()
			},
			vec!["Beta 2"],
		),
		// The mineral is in the other ring.
		(
			BodySearch {
				signals: vec![signal("platinum", None)],
				ring_classes: texts(&["icy"]),
				..any()
			},
			vec![],
		),
		(
			BodySearch {
				max_arrival_ls: Some(150.0),
				landable: Some(true),
				..any()
			},
			vec!["Alpha 1", "Beta 1"],
		),
	] {
		let found = find_bodies(
			db,
			&edd_galaxy_search::ResolvedBodySearch::include_all(&search)?,
			&near(100.0),
			DEFAULT_TIME,
		)
		.await?;
		assert!(found.search_complete);
		let mut found = names(&found.rows);
		if search.order == BodyOrder::Distance {
			found.sort_unstable();
		}
		assert_eq!(found, expected, "{search:?}");
	}
	let found = find_bodies(
		db,
		&edd_galaxy_search::ResolvedBodySearch::include_all(&any())?,
		&near(15.0),
		DEFAULT_TIME,
	)
	.await?;
	assert_eq!(found.rows.len(), 2, "Beta is farther away");
	// A pressure that nobody reported is null, not 0.
	let found = find_bodies(
		db,
		&edd_galaxy_search::ResolvedBodySearch::include_all(&any())?,
		&near(100.0),
		DEFAULT_TIME,
	)
	.await?;
	let air = |name: &str| {
		let row = found.rows.iter().find(|row| row["name"] == name)?;
		Some((
			row.get("atmosphere")?.clone(),
			row.get("pressure_atm")?.clone(),
		))
	};
	assert_eq!(air("Beta 1"), Some((json!("thin_argon"), json!(0.0625))));
	assert_eq!(air("Beta 2"), Some((Value::Null, Value::Null)));
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn untouched_bodies_and_unreported_pads() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let untouched = BodySearch {
		no_footfall: true,
		..BodySearch::default()
	};
	// Alpha is inhabited, and Beta 2 is not landable.
	sqlx::raw_sql(
		"INSERT INTO galaxy.body_claim (system_address, observed_at, body_id, footfall)
		SELECT system_address, now(), body_id, false FROM galaxy.body",
	)
	.execute(&mut *db)
	.await?;
	let found = find_bodies(
		db,
		&edd_galaxy_search::ResolvedBodySearch::include_all(&untouched)?,
		&near(100.0),
		DEFAULT_TIME,
	)
	.await?;
	assert_eq!(names(&found.rows), ["Beta 1"]);
	// Whoever samples an organism has walked there.
	sqlx::raw_sql(
		"INSERT INTO galaxy.body_organism
			(system_address, first_observed_at, last_observed_at, body_id, species)
		SELECT system_address, now(), now(), body_id, 'example' FROM galaxy.body",
	)
	.execute(&mut *db)
	.await?;
	let found = find_bodies(
		db,
		&edd_galaxy_search::ResolvedBodySearch::include_all(&untouched)?,
		&near(100.0),
		DEFAULT_TIME,
	)
	.await?;
	assert_eq!(found.rows.len(), 0);

	let search = |pad| StationSearch {
		min_pad: Some(pad),
		..StationSearch::default()
	};
	let found = find_stations(db, &search(Pad::Large), &near(15.0), DEFAULT_TIME).await?;
	assert_eq!(station_names(&found), ["Port"]);
	// Without a report the type decides.
	sqlx::raw_sql(
		"UPDATE galaxy.station \
		SET small_pads = NULL, medium_pads = NULL, large_pads = NULL",
	)
	.execute(&mut *db)
	.await?;
	let found = find_stations(db, &search(Pad::Large), &near(15.0), DEFAULT_TIME).await?;
	assert_eq!(station_names(&found), ["Port"]);
	let found = find_stations(db, &search(Pad::Medium), &near(15.0), DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 2);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn systems_match_every_filter() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let any = SystemSearch::default;
	for (search, expected) in [
		(any(), vec!["Alpha", "Beta", "Gamma", "Delta"]),
		(
			SystemSearch {
				min_population: Some(6_000),
				..any()
			},
			vec!["Delta"],
		),
		(
			SystemSearch {
				max_population: Some(0),
				..any()
			},
			vec!["Beta", "Gamma"],
		),
		(
			SystemSearch {
				allegiances: texts(&["federation", "alliance"]),
				..any()
			},
			vec!["Alpha"],
		),
		(
			SystemSearch {
				economies: texts(&["industrial"]),
				securities: texts(&["high"]),
				..any()
			},
			vec!["Delta"],
		),
		(
			SystemSearch {
				star_classes: texts(&["K"]),
				..any()
			},
			vec!["Alpha"],
		),
		(
			SystemSearch {
				faction: Some("blue".into()),
				min_influence_percent: Some(30.0),
				..any()
			},
			vec!["Alpha"],
		),
		(
			SystemSearch {
				faction: Some("Blue".into()),
				min_influence_percent: Some(50.0),
				..any()
			},
			vec![],
		),
		// Beta is 24 light-years from Alpha, and nobody is near Gamma.
		(
			SystemSearch {
				colonizable: true,
				..any()
			},
			vec![],
		),
		(
			SystemSearch {
				bodies: vec![BodyCount {
					like: BodySearch {
						landable: Some(true),
						..BodySearch::default()
					},
					min_count: 1,
				}],
				max_population: Some(0),
				..any()
			},
			vec!["Beta"],
		),
	] {
		let found = find_systems(db, &search, &near(100.0), DEFAULT_TIME).await?;
		assert!(found.search_complete);
		assert_eq!(names(&found.rows), expected, "{search:?}");
	}
	galaxy
		.write(&[system(
			"Epsilon",
			5,
			[0.0, 10.0, 0.0],
			&json!({"population": 3}),
		)])
		.await?;
	let search = SystemSearch {
		colonizable: true,
		..any()
	};
	let found = find_systems(&mut galaxy.db, &search, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(names(&found.rows), ["Beta"]);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn stations_match_every_filter() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let any = StationSearch::default;
	for (search, expected) in [
		(any(), vec!["Camp", "Outpost", "Port"]),
		(
			StationSearch {
				types: texts(&["fleet_carrier"]),
				..any()
			},
			vec!["EXAMPLE SHIP K2A-B3C"],
		),
		(
			StationSearch {
				surface: Some(true),
				..any()
			},
			vec!["Camp"],
		),
		(
			StationSearch {
				min_pad: Some(Pad::Large),
				surface: Some(false),
				..any()
			},
			vec!["Port"],
		),
		(
			StationSearch {
				material_trader: Some(Trader::Manufactured),
				..any()
			},
			vec!["Camp"],
		),
		(
			StationSearch {
				ships: texts(&["anaconda"]),
				modules: vec![ModuleFilter {
					name: "frame shift drive".into(),
					class: Some(5),
					rating: Some("a".into()),
				}],
				..any()
			},
			vec!["Port"],
		),
		(
			StationSearch {
				faction: Some("Blue".into()),
				..any()
			},
			vec!["Outpost"],
		),
		(
			StationSearch {
				name: Some("example".into()),
				..any()
			},
			vec!["EXAMPLE SHIP K2A-B3C"],
		),
	] {
		let found = find_stations(db, &search, &near(100.0), DEFAULT_TIME).await?;
		let mut found = station_names(&found);
		found.sort_unstable();
		assert_eq!(found, expected, "{search:?}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn markets_pair_and_rank() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let sell = |order, commodity: &str, min_quantity| MarketSearch {
		commodity: Some(commodity.into()),
		side: Side::Sell,
		min_quantity: Some(min_quantity),
		order,
		..MarketSearch::default()
	};
	for (search, expected) in [
		(
			sell(MarketOrder::Price, "platinum", 1),
			vec!["Camp", "Port"],
		),
		(
			sell(MarketOrder::Distance, "platinum", 1),
			vec!["Port", "Camp"],
		),
		(sell(MarketOrder::Price, "Platinum", 20), vec!["Port"]),
		(
			MarketSearch {
				commodity: Some("gold".into()),
				..MarketSearch::default()
			},
			vec!["Port", "Camp"],
		),
		(
			MarketSearch {
				rare: true,
				..MarketSearch::default()
			},
			vec!["Outpost"],
		),
	] {
		let found = find_markets(db, &search, &near(100.0), DEFAULT_TIME).await?;
		assert_eq!(market_names(&found), expected, "{search:?}");
	}

	let trades = TradeSearch {
		max_hop_ly: 100.0,
		max_market_age_hours: 87_600,
		..TradeSearch::default()
	};
	let found = find_trades(db, &trades, &near(100.0), DEFAULT_TIME).await?;
	let best = &found.rows[0];
	assert_eq!(best["profit_per_ton"], 150);
	assert_eq!(best["there"]["commodity"], "Gold");
	assert_eq!(best["there"]["sell_price"], 250);
	assert_eq!(best["first"]["type"], "coriolis");

	let hotspots = HotspotSearch {
		mineral: "platinum".into(),
		..HotspotSearch::default()
	};
	let found = find_hotspots(db, &hotspots, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(names(&found.hotspots.rows), ["Beta 2"]);
	assert_eq!(market_names(&found.markets), ["Camp", "Port"]);

	let materials = MaterialSearch {
		materials: vec![MaterialFilter {
			name: "polonium".into(),
			min_percent: 0.0,
		}],
		..MaterialSearch::default()
	};
	let found = find_materials(db, &materials, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(names(&found.rows), ["Beta 1", "Alpha 1"]);
	// Camp trades manufactured materials.
	for row in &found.rows {
		assert_eq!(row["raw_material_trader"]["station"]["name"], "Port");
	}
	let farming = MaterialSearch {
		farming: true,
		..materials.clone()
	};
	let farms = find_material_farms(db, &farming, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(names(&farms.candidates.rows), ["Beta 1", "Alpha 1"]);
	assert_eq!(farms.documented_farms, []);
	for row in &farms.candidates.rows {
		assert_eq!(row["farming"]["evidence"], "catalog_candidate");
		assert!(row["farming"]["pool_share_percent"].is_null());
	}
	find_materials(db, &farming, &near(100.0), DEFAULT_TIME)
		.await
		.unwrap_err();
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn trades_compare_more_stations_than_they_answer() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let trades = TradeSearch {
		max_hop_ly: 100.0,
		max_market_age_hours: 87_600,
		..TradeSearch::default()
	};
	// Camp is here, and Port and Outpost are 80 light-years away.
	let all = Near::new([-70.0, 0.0, 0.0], 100.0, 100).unwrap();
	let found = find_trades(db, &trades, &all, DEFAULT_TIME).await?;
	let profits = found.rows.iter().map(|row| &row["profit_per_ton"]);
	assert_eq!(Vec::from_iter(profits), [150, 130, 10]);

	// One answer still needs both stations that are not the nearest.
	let one = all.with_limit(1).unwrap();
	let best = find_trades(db, &trades, &one, DEFAULT_TIME).await?;
	assert!(best.search_complete);
	assert_eq!(best.rows, found.rows[..1]);
	assert_eq!(best.rows[0]["first"]["station"], "Port");
	assert_eq!(best.rows[0]["second"]["station"], "Outpost");
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn hotspot_rings_carry_the_best_sell_nearby() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let db = &mut galaxy.db;
	let hotspots = HotspotSearch {
		mineral: "platinum".into(),
		..HotspotSearch::default()
	};
	let lists = search_hotspots(db, &hotspots, &near(100.0), DEFAULT_TIME).await?;
	assert!(matches!(lists, HotspotAnswer::Lists(_)));
	let with_radius = HotspotSearch {
		sell_radius_ly: Some(30.0),
		..hotspots.clone()
	};
	find_hotspots(db, &with_radius, &near(100.0), DEFAULT_TIME)
		.await
		.unwrap_err();
	// Beta is 22 ly from Sol and 24.2 from Alpha, whose Port buys platinum. Its
	// B ring has only alexandrite and is left out.
	let rings = find_hotspot_rings(db, &with_radius, &near(100.0), DEFAULT_TIME).await?;
	assert!(rings.search_complete);
	let [ring] = rings.rings.as_slice() else {
		panic!("one ring: {:?}", rings.rings);
	};
	assert_eq!(ring["body_name"], "Beta 2");
	assert_eq!(ring["ring"]["ordinal"], 1);
	assert_eq!(ring["ring"]["class"], "metallic");
	assert!(ring["ring"]["signals_at"].is_string());
	assert_eq!(ring["reserve"], "pristine");
	assert_eq!(ring["hotspot_count"], 2);
	assert_eq!(ring["other_hotspot_count"], 0);
	assert_eq!(ring["sell"]["status"], "found");
	assert_eq!(ring["sell"]["best"]["station"]["name"], "Port");
	assert_eq!(ring["sell"]["best"]["sell_price"], 900);
	assert_eq!(ring["sell"]["best"]["demand"], 50);
	assert!(ring["sell"]["best"]["age_hours"].as_f64().is_some());
	assert_eq!(rings.sell_coverage.found, 1);
	assert!(rings.sell_coverage.complete);
	// Within 10 ly of Beta nobody buys it, and the search said so completely.
	let near_only = HotspotSearch {
		sell_radius_ly: Some(10.0),
		..hotspots.clone()
	};
	let rings = find_hotspot_rings(db, &near_only, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(rings.rings[0]["sell"]["status"], "no_sell_in_range");
	assert!(rings.rings[0]["sell"]["best"].is_null());
	assert_eq!(rings.sell_coverage.no_sell_in_range, 1);
	// Rings without the mineral are excluded.
	let painite = HotspotSearch {
		mineral: "painite".into(),
		sell_radius_ly: Some(30.0),
		..HotspotSearch::default()
	};
	let rings = find_hotspot_rings(db, &painite, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(rings.rings, Vec::<Value>::new());
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn rings_rank_before_the_limit_and_share_a_sell_search() -> Result<()> {
	let mut systems = example();
	let rings = &mut systems[1]["bodies"][1]["rings"];
	rings[0]["signals"]["signals"]["Painite"] = json!(2);
	rings[1]["signals"]["signals"]["Platinum"] = json!(2);
	let mut far = rings[0].clone();
	far["name"] = json!("Gamma 2 A Ring");
	far["signals"]["signals"] = json!({"Platinum": 3});
	systems[2] = system(
		"Gamma",
		3,
		[0.0, 0.0, -60.0],
		&json!({
			"population": 0, "bodies": [planet("Gamma", 2, &json!({"rings": [far]}))]
		}),
	);
	let mut galaxy = Galaxy::new(&systems).await?;
	let db = &mut galaxy.db;
	let mut search = HotspotSearch {
		mineral: "platinum".into(),
		sell_radius_ly: Some(30.0),
		..HotspotSearch::default()
	};
	let mut area = near(100.0).with_limit(1).unwrap();
	let best = find_hotspot_rings(db, &search, &area, DEFAULT_TIME).await?;
	assert_eq!(best.rings.len(), 1);
	assert_eq!(best.rings[0]["body_name"], "Gamma 2");
	area = area.with_limit(3).unwrap();
	let all = find_hotspot_rings(db, &search, &area, DEFAULT_TIME).await?;
	assert_eq!(all.rings.len(), 3);
	assert_eq!(all.rings[1]["ring"]["ordinal"], 1);
	assert_eq!(all.rings[1]["other_hotspot_count"], 2);
	assert_eq!(all.rings[2]["other_hotspot_count"], 1);
	assert_eq!(all.rings[1]["sell"], all.rings[2]["sell"]);
	assert_eq!(all.sell_coverage.found, 1);
	assert_eq!(all.sell_coverage.no_sell_in_range, 1);
	search.ring_classes = texts(&["metallic"]);
	let filtered = find_hotspot_rings(db, &search, &area, DEFAULT_TIME).await?;
	assert_eq!(filtered.rings.len(), 2);
	assert_eq!(filtered.rings[1]["ring"]["ordinal"], 1);
	search.min_count = Some(3);
	let rich = find_hotspot_rings(db, &search, &area, DEFAULT_TIME).await?;
	assert_eq!(rich.rings.len(), 1);
	assert_eq!(rich.rings[0]["hotspot_count"], 3);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn selenium_rank_precedes_the_limit_and_keeps_reports_separate() -> Result<()> {
	let site = |name: &str, id, distance, composition: Value| {
		let body = planet(
			name,
			1,
			&json!({
				"materials": composition,
				"signals": {"signals": {"$SAA_SignalType_Geological;": 2}, "updateTime": AT},
			}),
		);
		system(name, id, [distance, 0.0, 0.0], &json!({"bodies": [body]}))
	};
	let mut galaxy = Galaxy::new(&[
		site(
			"Rich",
			1,
			5.0,
			json!({"Selenium": 4.0, "Zinc": 6.0, "Chromium": 6.0}),
		),
		site("Lean", 2, 9.0, json!({"Selenium": 1.5, "Zinc": 1.5})),
		system("HR 3230", 3, [12.0, 0.0, 0.0], &json!({})),
	])
	.await?;
	let request = MaterialSearch {
		materials: vec![MaterialFilter {
			name: "Selenium".into(),
			min_percent: 0.0,
		}],
		farming: true,
		..MaterialSearch::default()
	};
	let area = near(20.0).with_limit(1).unwrap();
	let answer = find_material_farms(&mut galaxy.db, &request, &area, DEFAULT_TIME).await?;
	assert_eq!(names(&answer.candidates.rows), ["Lean 1"]);
	let facts = &answer.candidates.rows[0]["farming"];
	assert_eq!(facts["pool_share_percent"], 50.0);
	assert_eq!(facts["competing_materials"][0]["name"], "zinc");
	assert_eq!(facts["method"]["collect"], "Crystalline Fragments");
	assert!(answer.farm_lookup_complete);
	let farm = serde_json::to_value(&answer.documented_farms[0])?;
	assert_eq!(farm["farm"]["body"], "HR 3230 3 a a");
	assert_eq!(farm["farm"]["coordinates"], json!([17.89, 173.34]));
	assert_eq!(farm["farm"]["source"]["published"], "2025-04-18");
	assert_eq!(farm["verified_by_eddington"], false);
	assert_eq!(farm["distance_ly"], 12.0);
	assert!(farm["system_address"].is_string());
	assert_eq!(answer.documented_farms[1].distance_ly, None);

	let nearest = MaterialSearch {
		farming_order: FarmingOrder::Distance,
		..request
	};
	let closer = area.with_radius(10.0).unwrap();
	let answer = find_material_farms(&mut galaxy.db, &nearest, &closer, DEFAULT_TIME).await?;
	assert_eq!(names(&answer.candidates.rows), ["Rich 1"]);
	assert_eq!(
		answer.candidates.rows[0]["farming"]["pool_share_percent"],
		25.0
	);
	assert!(
		answer
			.documented_farms
			.iter()
			.all(|farm| farm.distance_ly.is_none())
	);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn reads_give_everything() -> Result<()> {
	let place = [30.0, 30.0, 30.0];
	let generated = generated_name(address(place, 77), None).context("a name")?;
	let mut systems = example();
	systems.push(system(&generated, 77, place, &json!({"population": 0})));
	let mut galaxy = Galaxy::new(&systems).await?;
	let db = &mut galaxy.db;
	let request = SystemRead {
		systems: vec![
			generated.to_lowercase(),
			"beta".into(),
			"Nowhere".into(),
			address([10.0, 0.0, 0.0], 1).get().to_string(),
		],
		bodies: true,
		stations: true,
		..SystemRead::default()
	};
	let found = read_systems(db, &request).await?;
	assert_eq!(names(&found), [&generated, "Beta", "", "Alpha"]);
	assert!(found[2].is_null());
	let bodies = found[1]["bodies"].as_array().context("bodies")?;
	let planet = bodies
		.iter()
		.find(|body| body["name"] == "Beta 1")
		.context("a planet")?;
	assert_eq!(planet["kind"], "planet");
	assert_eq!(planet["mass_earths"], 0.5);
	assert!(planet["materials_percent"]["polonium"].is_number());
	assert!(planet.get("material_polonium_pct").is_none());
	let stations = found[3]["stations"].as_array().context("stations")?;
	assert_eq!(names(stations), ["Port", "Outpost"]);

	let request = StationRead {
		id: "1000".into(),
		market: true,
		outfitting: true,
	};
	let port = read_station(db, &request).await?.context("a station")?;
	assert_eq!(port["system"]["name"], "Alpha");
	assert_eq!(port["market"].as_array().map(Vec::len), Some(2));
	assert_eq!(port["prohibited"], json!(["Slaves"]));
	assert_eq!(port["ships"], json!(["Anaconda"]));
	assert_eq!(port["modules"][0]["class"], 5);
	let facts = read_station_facts(db, StationId::new(1000)).await?;
	let facts = facts.context("a station")?;
	assert_eq!(facts.largest_pad, Some(Pad::Large));
	// The same station without its goods.
	let request = StationRead {
		id: request.id,
		..StationRead::default()
	};
	let port = read_station(db, &request).await?.context("a station")?;
	assert_eq!(serde_json::to_value(facts)?, port);
	assert_eq!(read_station_facts(db, StationId::new(5)).await?, None);
	let nobody = StationRead {
		id: "5".into(),
		..StationRead::default()
	};
	assert_eq!(read_station(db, &nobody).await?, None);

	assert!(
		list_terms(db, "station_service")
			.await?
			.contains(&"material_trader".into())
	);
	assert!(list_terms(db, "commodity").await?.contains(&"Gold".into()));
	assert!(
		list_terms(db, "onfoot_material")
			.await?
			.contains(&"Aerogel".into())
	);
	let unknown = list_terms(db, "color").await;
	assert!(matches!(unknown, Err(SearchError::Refused(_))));
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn changes_compare_before_with_now() -> Result<()> {
	let mut galaxy = Galaxy::new(&example()).await?;
	let ago: String = sqlx::query_scalar(
		"SELECT to_char((now() - interval '5 hours') AT TIME ZONE 'UTC', \
		'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
	)
	.fetch_one(&mut galaxy.db)
	.await?;
	let mut later = example().remove(0);
	later["date"] = json!(ago);
	later["population"] = json!(6_000);
	later["factions"][0]["influence"] = json!(0.5);
	later["factions"][1]["influence"] = json!(0.41);
	let port = &mut later["stations"][0];
	port["updateTime"] = json!(ago);
	port["market"] = market(
		&ago,
		&[("Gold", 100, 90, 1, 0), ("Platinum", 0, 1800, 0, 50)],
	);
	galaxy.write(&[later]).await?;

	let db = &mut galaxy.db;
	let search = ChangeSearch {
		hours: 10,
		..ChangeSearch::default()
	};
	let found = find_changes(db, &search, &near(100.0), DEFAULT_TIME).await?;
	let [alpha] = &found.rows[..] else {
		panic!("one system changed: {found:?}")
	};
	assert_eq!(alpha["system"]["name"], "Alpha");
	assert_eq!(alpha["population"], json!({"before": 5000, "now": 6000}));
	let influence = alpha["influence"].as_array().context("influence")?;
	assert_eq!(influence.len(), 1, "one point is not worth a row");
	assert_eq!(influence[0]["faction"], "Red");
	assert_eq!(influence[0]["before_percent"], 60.0);
	assert_eq!(influence[0]["now_percent"], 50.0);
	let prices = alpha["prices"].as_array().context("prices")?;
	assert_eq!(prices.len(), 1);
	assert_eq!(prices[0]["commodity"], "Platinum");
	assert_eq!(prices[0]["sell_price"], json!({"before": 900, "now": 1800}));
	let search = ChangeSearch {
		hours: 1,
		..ChangeSearch::default()
	};
	let found = find_changes(db, &search, &near(100.0), DEFAULT_TIME).await?;
	assert_eq!(found.rows, [] as [Value; 0]);
	assert!(found.search_complete);
	assert_eq!(found.searched_radius_ly, 100.0);
	changes_error_and_coverage(db, &search).await?;

	let history = HistorySearch {
		system: Some("Alpha".into()),
		days: 1,
		..HistorySearch::default()
	};
	let found = read_history(db, &history).await?.context("a system")?;
	let population: Vec<_> = found["population"]
		.as_array()
		.context("population")?
		.iter()
		.map(|row| row["population"].clone())
		.collect();
	assert_eq!(population, [5000, 6000], "with the one from before");
	assert_eq!(found["influence"].as_array().map(Vec::len), Some(2));
	let red = &found["influence"][1];
	assert_eq!(red["faction"], "Red");
	assert_eq!(red["changes"][0]["influence_percent"], 60.0);
	assert_eq!(red["changes"][1]["influence_percent"], 50.0);
	assert_eq!(
		found["influence_since"], red["changes"][0]["at"],
		"the first change that is stored"
	);
	assert_eq!(
		found["factions_at"], red["changes"][1]["at"],
		"the last report"
	);
	let history = HistorySearch {
		system: Some("Beta".into()),
		..HistorySearch::default()
	};
	let found = read_history(db, &history).await?.context("a system")?;
	assert_eq!(found["influence"], Value::Null, "nothing changed");
	assert_eq!(found["influence_since"], Value::Null);
	let history = HistorySearch {
		station_id: Some("1000".into()),
		commodity: Some("platinum".into()),
		..HistorySearch::default()
	};
	let found = read_history(db, &history).await?.context("a station")?;
	assert_eq!(found["prices"].as_array().map(Vec::len), Some(1));
	assert_eq!(found["prices"][0]["changes"][1]["sell_price"], 1800);
	let both = HistorySearch::default();
	let refused = read_history(db, &both).await;
	assert!(matches!(refused, Err(SearchError::Refused(_))));

	changes_execution_failure(db, &search).await?;
	Ok(())
}

/// Check the typed categories and budget semantics independently of the history rows.
async fn changes_error_and_coverage(db: &mut PgConnection, search: &ChangeSearch) -> Result<()> {
	let invalid = ChangeSearch {
		hours: 0,
		..search.clone()
	};
	assert!(matches!(
		find_changes(db, &invalid, &near(100.0), DEFAULT_TIME).await,
		Err(SearchError::Refused(Refused(detail))) if detail == "ask for 1 to 87600 hours"
	));
	let incomplete = find_changes(db, search, &near(100.0), Duration::ZERO).await?;
	assert!(!incomplete.search_complete);
	assert_eq!(incomplete.searched_radius_ly, 0.0);
	assert_eq!(incomplete.rows, [] as [Value; 0]);
	let outside = Near::new([0.0; 3], -1.0, 20).unwrap_err();
	assert_eq!(
		outside,
		Refused("the radius must be 0 to 100000 light-years".into())
	);

	Ok(())
}

async fn changes_execution_failure(db: &mut PgConnection, search: &ChangeSearch) -> Result<()> {
	// An actual failed statement in this disposable fixture, not a refused
	// request or a budget-limited successful answer.
	sqlx::query("ALTER TABLE galaxy.population_history RENAME TO broken_history")
		.execute(&mut *db)
		.await?;
	let error = find_changes(db, search, &near(100.0), DEFAULT_TIME)
		.await
		.unwrap_err();
	let SearchError::Execution(cause) = error else {
		panic!("expected execution failure: {error:?}");
	};
	assert!(
		cause
			.chain()
			.any(|part| part.downcast_ref::<sqlx::Error>().is_some())
	);
	Ok(())
}

/// Numbers that look random and are the same each time.
fn scatter(seed: u32) -> f64 {
	let mixed = seed
		.wrapping_mul(2_654_435_761)
		.rotate_left(13)
		.wrapping_mul(2_246_822_519);
	f64::from(mixed ^ (mixed >> 15)) / f64::from(u32::MAX)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn the_walk_finds_the_same_as_a_full_scan() -> Result<()> {
	let places: Vec<[f64; 3]> = (0..900)
		.map(|at| [0, 1, 2].map(|axis| (scatter(at * 3 + axis) * 400.0 - 200.0).round()))
		.collect();
	let systems: Vec<_> = (100..)
		.zip(&places)
		.map(|(number, at)| {
			let name = format!("Star {number}");
			system(
				&name,
				number,
				*at,
				&json!({"bodies": [planet(&name, 1, &json!({"materials": {"Iron": number % 31}}))]}),
			)
		})
		.collect();
	let mut galaxy = Galaxy::new(&systems).await?;
	let db = &mut galaxy.db;
	for (turn, center) in [[0.0; 3], [-150.0, 60.0, 190.0], [33.0, -64.0, 31.9]]
		.into_iter()
		.enumerate()
	{
		let near = Near::new(center, 70.0 + 40.0 * f64::from(u8::try_from(turn)?), 40).unwrap();
		let distance = |at: &[f64; 3]| {
			(0..3)
				.map(|axis| (at[axis] - center[axis]).powi(2))
				.sum::<f64>()
				.sqrt()
		};
		let mut expected: Vec<_> = (100_u32..)
			.zip(&places)
			.map(|(number, at)| (distance(at), number))
			.filter(|(distance, _)| *distance <= near.radius_ly())
			.collect();
		expected.sort_by(|a, b| a.0.total_cmp(&b.0));
		let found = find_systems(db, &SystemSearch::default(), &near, DEFAULT_TIME).await?;
		assert!(found.search_complete);
		let distances: Vec<_> = found
			.rows
			.iter()
			.map(|row| row["distance_ly"].as_f64().unwrap_or_default())
			.collect();
		assert_eq!(distances.len(), expected.len().min(near.limit()));
		for (found, (expected, _)) in distances.iter().zip(&expected) {
			assert!((found - expected).abs() < 0.01, "{found} is not {expected}");
		}

		expected.sort_by(|a, b| (b.1 % 31).cmp(&(a.1 % 31)).then(a.0.total_cmp(&b.0)));
		let richest = BodySearch {
			materials: vec![MaterialFilter {
				name: "iron".into(),
				min_percent: 0.0,
			}],
			order: BodyOrder::Material,
			..BodySearch::default()
		};
		let found = find_bodies(
			db,
			&edd_galaxy_search::ResolvedBodySearch::include_all(&richest)?,
			&near,
			DEFAULT_TIME,
		)
		.await?;
		let expected: Vec<_> = expected
			.iter()
			.take(near.limit())
			.map(|(_, number)| f64::from(number % 31))
			.collect();
		let found: Vec<_> = found
			.rows
			.iter()
			.map(|row| {
				row["materials_percent"]["iron"]
					.as_f64()
					.unwrap_or_default()
			})
			.collect();
		assert_eq!(found, expected);
	}

	let nothing = find_systems(db, &SystemSearch::default(), &near(50.0), Duration::ZERO).await?;
	assert!(!nothing.search_complete, "there was no time");
	assert_eq!(nothing.rows, [] as [Value; 0]);
	let unknown = SystemSearch {
		governments: texts(&["tea party"]),
		..SystemSearch::default()
	};
	let refused = find_systems(db, &unknown, &near(50.0), DEFAULT_TIME)
		.await
		.unwrap_err();
	assert!(refused.to_string().contains("democracy"), "{refused}");
	let outside = Near::new([0.0; 3], f64::NAN, 10);
	outside.unwrap_err();
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn positions_need_the_exact_name_of_one_system() -> Result<()> {
	let cube = Cube::new(3, [4_998 / 8 + 1, 512, 301]).context("a cube")?;
	let address = |number| SystemAddress::from_parts(cube, number).context("an address");
	let generated = generated_name(address(4)?, None).context("a name")?;
	let mut systems = Vec::new();
	for (number, name) in (1..).zip(["Near", "Twin", "Twin", &*generated]) {
		let corner = cube.corner_ly();
		systems.push(json!({
			"id64": address(number)?.get(), "name": name, "date": AT,
			"coords": {"x": corner[0] + f64::from(u8::try_from(number)?), "y": corner[1], "z": corner[2]},
		}));
	}
	let mut galaxy = Galaxy::new(&systems).await?;
	let at = |number: usize| {
		let position = &systems[number - 1]["coords"];
		Some(["x", "y", "z"].map(|axis| position[axis].as_f64().unwrap()))
	};
	let asked = [
		("Near", None, at(1)),
		("near", None, None),
		("Near", Some(address(1)?), at(1)),
		("Near", Some(address(2)?), None),
		("Twin", None, None),
		("Twin", Some(address(3)?), at(3)),
		(&*generated, None, at(4)),
		(&*generated, Some(address(4)?), at(4)),
		("Nowhere", None, None),
	];
	let named: Vec<_> = asked
		.map(|(name, address, _)| (name.to_owned(), address))
		.to_vec();
	let found = positions(&mut galaxy.db, &named).await?;
	assert_eq!(found, asked.map(|(.., at)| at));
	assert_eq!(positions(&mut galaxy.db, &[]).await?, []);
	Ok(())
}

/// A barycenter with a pair of stars, a planet around both, and its moon, which
/// nobody scanned closely.
fn binary(at: [f64; 3]) -> Value {
	let orbit = |parents: Value, axis: f64, period: f64, periapsis: f64| {
		json!({"parents": parents, "semiMajorAxis": axis, "orbitalPeriod": period, "orbitalEccentricity": 0.25,
			"orbitalInclination": -5.0, "ascendingNode": 40.0, "argOfPeriapsis": periapsis, "meanAnomaly": 90.0,
			"axialTilt": 0.5, "updateTime": AT, "timestamps": {"meanAnomaly": "2026-01-01T00:00:00Z"}})
	};
	let star = |id: u8, letter: &str, periapsis: f64, main: bool| {
		with(
			json!({"bodyId": id, "name": format!("Pair {letter}"), "type": "Star", "spectralClass": "K5",
				"subType": "K (Yellow-Orange) Star", "luminosity": "V", "mainStar": main, "solarMasses": 0.7,
				"solarRadius": 0.7, "distanceToArrival": if main { 0.0 } else { 1000.0 }}),
			&orbit(json!([{"Null": 0}]), 1.0, 4.0, periapsis),
		)
	};
	let around = with(
		orbit(json!([{"Null": 0}]), 6.0, 100.0, 0.0),
		&json!({"radius": 6000.0, "rings": [{"name": "Pair 3 A Ring", "type": "Icy", "mass": 1.0,
			"innerRadius": 7.0e6, "outerRadius": 8.0e6}],
			"signals": {"signals": {"$SAA_SignalType_Geological;": 3}, "updateTime": AT}}),
	);
	let moon = json!({"parents": [{"Planet": 3}, {"Null": 0}], "semiMajorAxis": 0.01, "earthMasses": null,
		"meanAnomaly": 5.0, "updateTime": AT, "isLandable": null});
	system(
		"Pair",
		1,
		at,
		&json!({"bodies": [
			star(1, "A", 100.0, true),
			star(2, "B", 280.0, false),
			planet("Pair", 3, &around),
			planet("Pair", 4, &moon),
		]}),
	)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_system_has_the_orbits_of_its_bodies() -> Result<()> {
	let at = [10.0, 0.0, 0.0];
	let mut galaxy = Galaxy::new(&[binary(at)]).await?;
	let id = address(at, 1);
	let found = read_system(&mut galaxy.db, id).await?.context("a system")?;
	assert_eq!(found["address"], id.to_string());
	assert_eq!(found["known_bodies"], 5);
	let [center, first, second, around, moon] = &found["bodies"].as_array().unwrap()[..] else {
		panic!("five bodies");
	};
	assert_eq!(center, &json!({"body_id": 0, "kind": "barycenter"}));
	let fields = |body: &Value, names: &[&str]| -> Vec<Value> {
		names.iter().map(|name| body[name].clone()).collect()
	};
	let elements = [
		"parent_id",
		"semi_major_axis_au",
		"orbital_period_days",
		"eccentricity",
		"inclination_deg",
		"ascending_node_deg",
		"periapsis_deg",
		"mean_anomaly_deg",
	];
	// A quarter of an orbit after the time that Spansh gives for the place.
	for (star, periapsis) in [(first, 100), (second, 280)] {
		assert_eq!(
			json!(fields(star, &elements)),
			json!([0, 1, 4, 0.25, -5, 40, periapsis, 180])
		);
		assert_eq!(
			json!(fields(star, &["kind", "class", "subclass", "luminosity"])),
			json!(["star", "K", 5, "V"])
		);
		// The record does not promise that the place is from the same time.
		assert_eq!(star["mean_anomaly_by"], star["scanned_at"]);
		assert_eq!(star.get("mean_anomaly_at"), None);
	}
	assert_eq!(first["main_star"], true);
	assert_eq!(second["arrival_ls"], 1000);
	assert!((first["axial_tilt_deg"].as_f64().unwrap() - 28.647_89).abs() < 1e-4);
	assert_eq!(
		json!(fields(
			around,
			&["parent_id", "kind", "landable", "radius_km"]
		)),
		json!([0, "planet", true, 6000])
	);
	assert_eq!(around["rings"][0]["outer_radius_km"], 8000);
	assert_eq!(around["signals"][0]["count"], 3);
	// What nobody reported is not there, and neither is a time for the place.
	assert_eq!(
		json!(fields(
			moon,
			&["parent_id", "semi_major_axis_au", "mean_anomaly_deg"]
		)),
		json!([3, 0.01, 5])
	);
	for missing in [
		"scanned_at",
		"mean_anomaly_at",
		"mean_anomaly_by",
		"orbital_period_days",
		"eccentricity",
		"landable",
		"radius_km",
	] {
		assert_eq!(moon.get(missing), None, "{missing}");
	}

	// The time of a journal event is the time of the place.
	let scan = json!({
		"$schemaRef": "https://eddn.edcd.io/schemas/journal/1",
		"header": {"gameversion": "4.5.0.0", "uploaderID": "example"},
		"message": {"timestamp": "2026-01-03T00:00:00Z", "event": "Scan", "StarSystem": "Pair",
			"SystemAddress": id.get(), "StarPos": at, "BodyID": 4, "BodyName": "Pair 4",
			"Parents": [{"Planet": 3}, {"Null": 0}], "PlanetClass": "Icy body", "MassEM": 0.01,
			"SemiMajorAxis": 1.0e9, "OrbitalPeriod": -86_400.0, "MeanAnomaly": 45.0},
	});
	let message = eddn::read(scan.to_string().as_bytes())?;
	galaxy.writer.messages(vec![message]).await?;
	let found = read_system(&mut galaxy.db, id).await?.context("a system")?;
	let moon = &found["bodies"][4];
	assert_eq!(moon["mean_anomaly_at"], "2026-01-03T00:00:00+00:00");
	assert_eq!(moon.get("mean_anomaly_by"), None);
	assert_eq!(moon["mean_anomaly_deg"], 45);
	assert_eq!(moon["orbital_period_days"], -1);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_system_is_read_by_key_and_bounded() -> Result<()> {
	let at = [10.0, 0.0, 0.0];
	let mut galaxy = Galaxy::new(&[large_system(at)]).await?;
	let db = &mut galaxy.db;
	let id = address(at, 1).to_i64();
	// Enough others that reading a whole table would cost more.
	sqlx::raw_sql(
		"INSERT INTO galaxy.body (system_address, body_id, parent_id, semi_major_axis_au)
			SELECT s, b, 0, 1 FROM generate_series(1, 4000) AS s, generate_series(1, 10) AS b;
		INSERT INTO galaxy.ring (system_address, body_id, ordinal)
			SELECT s, b, 1 FROM generate_series(1, 4000) AS s, generate_series(1, 5) AS b;
		INSERT INTO galaxy.body_signal (system_address, body_id, ring, signal, count)
			SELECT s, b, 0, 1, 1 FROM generate_series(1, 4000) AS s, generate_series(1, 5) AS b;",
	)
	.execute(&mut *db)
	.await?;
	sqlx::query(
		"INSERT INTO galaxy.station (id, system_address, x, y, z, updated_at, source)
			SELECT 100000 + n, $1, 10, 0, 0, now(), 1 FROM generate_series(1, 1500) AS n",
	)
	.bind(id)
	.execute(&mut *db)
	.await?;
	sqlx::raw_sql("ANALYZE").execute(&mut *db).await?;
	let scans = "SELECT coalesce(sum(seq_scan), 0)::bigint FROM pg_stat_xact_user_tables
		WHERE schemaname = 'galaxy' AND relname IN ('body', 'ring', 'body_signal')";
	sqlx::raw_sql("BEGIN").execute(&mut *db).await?;
	let before: i64 = sqlx::query_scalar(scans).fetch_one(&mut *db).await?;
	let found = read_system(db, SystemAddress::from_i64(id).unwrap())
		.await?
		.context("a system")?;
	let after: i64 = sqlx::query_scalar(scans).fetch_one(&mut *db).await?;
	sqlx::raw_sql("ROLLBACK").execute(&mut *db).await?;
	assert_eq!(after, before);
	assert_eq!(found["bodies"].as_array().map(Vec::len), Some(131));
	assert_eq!(found["stations"].as_array().map(Vec::len), Some(1000));
	assert_eq!(found["known_stations"], 1590);
	Ok(())
}

/// A system with 130 planets and 90 stations, and what they usually have.
fn large_system(at: [f64; 3]) -> Value {
	let signals = json!({"updateTime": AT, "genuses": ["$Codex_Ent_Stratum_Genus_Name;"],
		"signals": {"$SAA_SignalType_Biological;": 5, "$SAA_SignalType_Geological;": 3}});
	let materials = json!({"Iron": 20.0, "Nickel": 15.0, "Sulphur": 14.0, "Carbon": 12.0, "Phosphorus": 8.0,
		"Germanium": 5.0, "Zinc": 4.0, "Selenium": 3.0, "Yttrium": 1.0, "Polonium": 0.5, "Tungsten": 0.4});
	let bodies: Vec<_> = (1..=130)
		.map(|id| {
			planet(
				"Large",
				id,
				&json!({"signals": signals, "materials": materials}),
			)
		})
		.collect();
	let services = [
		"Dock",
		"Market",
		"Shipyard",
		"Outfitting",
		"Refuel",
		"Repair",
		"Restock",
		"Contacts",
		"Crew Lounge",
		"Missions",
		"Black Market",
		"Universal Cartographics",
		"Material Trader",
		"Technology Broker",
	];
	let stations: Vec<_> = (0_u32..90)
		.map(|id| {
			station(
				&format!("Port {id}"),
				5000 + id,
				&json!({"services": services}),
			)
		})
		.collect();
	let fields = json!({"bodies": bodies, "stations": stations, "population": 7});
	system("Large", 1, at, &fields)
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_large_system_comes_in_pages() -> Result<()> {
	let at = [10.0, 0.0, 0.0];
	let mut galaxy = Galaxy::new(&[
		large_system(at),
		system("large", 2, at, &json!({"population": 5})),
	])
	.await?;
	let db = &mut galaxy.db;

	let whole = read_system(db, address(at, 1)).await?.context("a system")?;
	// Other bodies orbit the star, so it is known too.
	assert_eq!(whole["known_bodies"], 131);
	let (mut bodies, mut stations) = (Vec::new(), Vec::new());
	for offset in [0, 40, 80, 120, 160] {
		let request = SystemRead {
			systems: texts(&["Large"]),
			bodies: true,
			stations: true,
			offset,
			limit: None,
		};
		let mut page = read_systems(db, &request).await?.remove(0);
		assert!(
			page.to_string().len() < 200_000,
			"{}",
			page.to_string().len()
		);
		assert_eq!(page["known_bodies"], 131);
		assert_eq!(page["known_stations"], 90);
		// Two systems have the name, and the one with more inhabitants is meant.
		assert_eq!(page["same_name"][0]["address"], address(at, 2).to_string());
		for (name, list) in [("bodies", &mut bodies), ("stations", &mut stations)] {
			match page[name].take() {
				Value::Array(rows) => list.extend(rows),
				nothing => assert!(nothing.is_null() && offset > 80),
			}
		}
	}
	assert_eq!(Value::Array(bodies), whole["bodies"]);
	assert_eq!(Value::Array(stations), whole["stations"]);
	assert_eq!(
		read_system(db, SystemAddress::new(12_345).unwrap()).await?,
		None
	);
	let refused = SystemRead {
		systems: texts(&["Large"]),
		limit: Some(0),
		..SystemRead::default()
	};
	let refused = read_systems(db, &refused).await;
	assert!(matches!(refused, Err(SearchError::Refused(_))));

	// A batch gives nothing instead of too much.
	let batch = BatchRead {
		addresses: vec![address(at, 1).to_i64(), 12_345, address(at, 2).to_i64()],
		body_signals: true,
		high_value_bodies: true,
	};
	let found = read_batch(db, &batch, 1_000_000)
		.await?
		.context("a batch")?;
	assert_eq!(found.len(), 2);
	let large = &found[&address(at, 1).to_i64()];
	assert_eq!(large["stations"].as_array().map(Vec::len), Some(90));
	assert_eq!(large["body_signals"].as_array().map(Vec::len), Some(130));
	assert_eq!(large["body_signals"][0]["name"], "Large 1");
	assert_eq!(read_batch(db, &batch, 10_000).await?, None);
	Ok(())
}

/// Explicit coordinates, no alternative name or survey path and the only
/// eligible row beyond the first 16-light-year shell.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn observed_systems_walk_has_same_answer_and_coverage() -> Result<()> {
	let mut galaxy = Galaxy::new(&[
		system("Too Near", 1, [5.0, 0.0, 0.0], &json!({"population": 0})),
		system("Eligible", 2, [23.0, 0.0, 0.0], &json!({"population": 100})),
	])
	.await?;
	let db = &mut galaxy.db;
	let near = Near::new([0.0; 3], 50.0, 1)?;
	let filter = SystemSearch {
		min_population: Some(1),
		..SystemSearch::default()
	};
	let shadow = Shadow::new(Limits {
		account_capacity_ms: 1,
		global_capacity_ms: 2,
		account_refill_ms_per_second: 1,
		global_refill_ms_per_second: 2,
		cost_per_cell_ms: 100,
		account_concurrency: 1,
		global_concurrency: 2,
		accounts: 2,
		receipts: 16,
		pressure_after_pool_wait: Duration::from_millis(50),
	})?;
	let mut ordinary = Execution::fresh();
	let mut observed =
		Execution::fresh().with_systems_observer(shadow.systems(Account::verified([1; 16])));
	let before =
		find_systems_with_execution(db, &filter, &near, DEFAULT_TIME, &mut ordinary).await?;
	let after =
		find_systems_with_execution(db, &filter, &near, DEFAULT_TIME, &mut observed).await?;
	assert_eq!(
		serde_json::to_value(&before)?,
		serde_json::to_value(&after)?
	);
	assert!(after.search_complete);
	assert_eq!(after.rows.len(), 1);
	assert!(after.searched_radius_ly > 16.0);
	assert!(ordinary.take_checkpoint().is_none());
	assert!(observed.take_checkpoint().is_none());
	let report = shadow.report();
	assert!(report.operations >= 2);
	assert_eq!(report.statements, report.operations);
	assert_eq!(report.active, 0);
	assert!(
		report
			.recent
			.iter()
			.all(|receipt| receipt.outcome == Outcome::Complete)
	);
	assert!(
		report
			.recent
			.iter()
			.any(|receipt| receipt.decision != Decision::Eligible)
	);
	assert!(
		report
			.recent
			.iter()
			.all(|receipt| receipt.admission_wait.is_zero())
	);
	observed_systems_resume_and_refusal(db, &filter, &shadow).await?;
	Ok(())
}

/// Searches from 16 light-years on, first without and then with an observer, and
/// checks that nothing differs. Answers what the observer saw of the shells.
async fn resumed_alike(
	db: &mut PgConnection,
	near: &Near,
	filter: &SystemSearch,
	shadow: &Shadow,
	time: Duration,
) -> Result<(Result<Found, SearchError>, Option<Checkpoint>, Vec<Outcome>)> {
	let checkpoint = Checkpoint::new(*near, 16.0, vec![]);
	let mut ordinary = Execution::resume(checkpoint.clone());
	let mut observed = Execution::resume(checkpoint)
		.with_systems_observer(shadow.systems(Account::verified([1; 16])));
	let before = find_systems_with_execution(db, filter, near, time, &mut ordinary).await;
	let earlier = shadow.report().operations;
	let after = find_systems_with_execution(db, filter, near, time, &mut observed).await;
	match (&before, &after) {
		(Ok(before), Ok(after)) => {
			assert_eq!(serde_json::to_value(before)?, serde_json::to_value(after)?);
		}
		(Err(before), Err(after)) => {
			let whole = |error: &SearchError| match error {
				SearchError::Refused(refused) => refused.to_string(),
				SearchError::Execution(cause) => format!("{cause:#}"),
			};
			assert_eq!(whole(before), whole(after));
		}
		_ => panic!("{before:?} became {after:?}"),
	}
	let left = observed.take_checkpoint();
	assert_eq!(ordinary.take_checkpoint(), left);
	let report = shadow.report();
	assert_eq!(report.active, 0);
	let seen = usize::try_from(report.operations - earlier)?;
	let outcomes = report.recent.iter().rev().take(seen);
	Ok((
		after,
		left,
		outcomes.map(|receipt| receipt.outcome).collect(),
	))
}

async fn observed_systems_resume_and_refusal(
	db: &mut PgConnection,
	filter: &SystemSearch,
	shadow: &Shadow,
) -> Result<()> {
	// More rows than there are, so the walk goes on to the edge.
	let near = &Near::new([0.0; 3], 50.0, 5)?;
	let (found, left, outcomes) = resumed_alike(db, near, filter, shadow, DEFAULT_TIME).await?;
	let found = found?;
	assert!(found.search_complete);
	assert_eq!(found.rows.len(), 1);
	assert_eq!(left, None);
	assert!(outcomes.len() >= 2, "{outcomes:?}");
	assert!(outcomes.iter().all(|one| *one == Outcome::Complete));

	// Without time for a shell there is nothing to observe.
	let (found, left, outcomes) = resumed_alike(db, near, filter, shadow, Duration::ZERO).await?;
	assert!(!found?.search_complete);
	assert_eq!(left, Some(Checkpoint::new(*near, 16.0, vec![])));
	assert_eq!(outcomes, []);

	let invalid = SystemSearch {
		min_population: Some(2),
		max_population: Some(1),
		..filter.clone()
	};
	let (refused, _, outcomes) = resumed_alike(db, near, &invalid, shadow, DEFAULT_TIME).await?;
	assert!(matches!(refused, Err(SearchError::Refused(_))));
	assert_eq!(outcomes, []);

	// The name of the only match takes longer to read than the search may.
	sqlx::raw_sql(
		"CREATE OR REPLACE FUNCTION galaxy.system_name(address bigint, region smallint, name text)
		RETURNS text LANGUAGE plpgsql VOLATILE AS $$ BEGIN
			PERFORM pg_sleep(5);
			RETURN name;
		END $$",
	)
	.execute(&mut *db)
	.await?;
	let time = Duration::from_millis(500);
	let (found, left, outcomes) = resumed_alike(db, near, filter, shadow, time).await?;
	assert!(!found?.search_complete);
	assert_eq!(left, Some(Checkpoint::new(*near, 16.0, vec![])));
	assert_eq!(outcomes, [Outcome::Partial]);

	sqlx::raw_sql("ALTER TABLE galaxy.system RENAME COLUMN population TO other")
		.execute(&mut *db)
		.await?;
	let (failed, _, outcomes) = resumed_alike(db, near, filter, shadow, DEFAULT_TIME).await?;
	failed.unwrap_err();
	assert_eq!(outcomes, [Outcome::Error]);
	Ok(())
}
