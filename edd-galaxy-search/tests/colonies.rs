#![cfg(unix)]
//! The best systems to claim, among made-up ones with known scores.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	spansh,
};
use edd_galaxy_search::{
	ColonySearch, ColonyWeights, DEFAULT_TIME, Found, MustHave, Near, Refused, find_colonies,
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
}

impl Galaxy {
	async fn new() -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let reports = systems()
			.iter()
			.map(|system| spansh::read(system.to_string().as_bytes()))
			.collect::<Result<Vec<_>, _>>()?;
		Writer::new(database.connect().await?)
			.await?
			.reports(reports)
			.await?;
		Ok(Self {
			db,
			_database: database,
			_server: server,
		})
	}

	async fn find(&mut self, search: &ColonySearch) -> Result<Found> {
		find_colonies(&mut self.db, search, &near(), DEFAULT_TIME).await
	}

	async fn names(&mut self, search: &ColonySearch) -> Result<Vec<String>> {
		let found = self.find(search).await?;
		assert!(found.search_complete);
		Ok(names(&found))
	}
}

fn names(found: &Found) -> Vec<String> {
	let name = |row: &Value| row["name"].as_str().unwrap().to_owned();
	found.rows.iter().map(name).collect()
}

fn near() -> Near {
	Near {
		center: [0.0; 3],
		radius_ly: 100.0,
		limit: 10,
	}
}

fn with(mut value: Value, fields: &Value) -> Value {
	let more = fields.as_object().unwrap().clone();
	value.as_object_mut().unwrap().extend(more);
	value
}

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

/// A system with bodies of these types, each with its other fields.
fn system(name: &str, x: f64, fields: &Value, bodies: &[(&str, Value)]) -> Value {
	let number = name.bytes().fold(0, |sum, byte| sum * 7 + u64::from(byte)) % 50_000;
	let address = address([x, 0.0, 0.0], number);
	let bodies: Vec<_> = (1..)
		.zip(bodies)
		.map(|(id, (class, more))| {
			let kind = if class.contains("Star") || *class == "Black Hole" {
				"Star"
			} else {
				"Planet"
			};
			with(
				json!({"bodyId": id, "id64": address + (id << 55), "name": format!("{name} {id}"),
					"type": kind, "subType": class, "updateTime": AT, "distanceToArrival": 100 * id,
					// A scan without the mass is no complete one.
					"earthMasses": 1.0, "solarMasses": 1.0}),
				more,
			)
		})
		.collect();
	with(
		json!({"id64": address, "name": name, "date": AT, "population": 0, "bodies": bodies,
			"coords": {"x": x, "y": 0.0, "z": 0.0}}),
		fields,
	)
}

fn port(id: u32, faction: &str, allegiance: &str, services: &[&str]) -> Value {
	json!({"id": id, "name": format!("Port {id}"), "type": "Coriolis Starport", "updateTime": AT,
		"controllingFaction": faction, "allegiance": allegiance, "distanceToArrival": 50.0,
		"services": services, "landingPads": {"small": 1, "medium": 2, "large": 3}})
}

/// Two inhabited systems at 0 and 40 light-years. Around the first are Rocky, Rings
/// and Bare, and around the second Eden and Taken, which has a port. Nobody lives
/// near Lonely.
fn systems() -> Vec<Value> {
	let landable = || json!({"isLandable": true});
	vec![
		system(
			"Home",
			0.0,
			&json!({"population": 5_000_000, "primaryEconomy": "Refinery", "allegiance": "Empire",
				"controllingFaction": {"name": "Red"}, "controllingPower": "Aisling Duval",
				"powers": ["Aisling Duval"], "powerState": "Fortified",
				"factions": [{"name": "Red", "influence": 0.6}, {"name": "Blue", "influence": 0.4}],
				"stations": [port(1, "Blue", "Empire", &["Dock", "System Colonisation"])]}),
			&[],
		),
		system(
			"Second",
			40.0,
			&json!({"population": 900, "primaryEconomy": "Agriculture",
				"controllingFaction": {"name": "Green"}, "factions": [{"name": "Green", "influence": 1.0}],
				"stations": [port(2, "Green", "Federation", &["Dock"])]}),
			&[],
		),
		system(
			"Rocky",
			10.0,
			&json!({"bodyCount": 4}),
			&[
				("K (Yellow-Orange) Star", json!({"mainStar": true})),
				(
					"Rocky body",
					with(landable(), &json!({"distanceToArrival": 3_000})),
				),
				("Rocky body", landable()),
				("High metal content world", landable()),
			],
		),
		system(
			"Rings",
			-12.0,
			&json!({"bodyCount": 5}),
			&[
				(
					"Class I gas giant",
					json!({"isLandable": false, "reserveLevel": "Pristine",
					"rings": [{"name": "Rings 1 A Ring", "type": "Metallic", "mass": 1.0,
						"innerRadius": 2_000.0, "outerRadius": 3_000.0,
						"signals": {"signals": {"Platinum": 2}, "updateTime": AT}}]}),
				),
				(
					"Icy body",
					with(
						landable(),
						&json!({"signals": {"updateTime": AT,
					"signals": {"$SAA_SignalType_Biological;": 4}}}),
					),
				),
			],
		),
		system("Bare", 5.0, &json!({}), &[]),
		system(
			"Eden",
			45.0,
			&json!({"bodyCount": 2}),
			&[
				("Earth-like world", json!({"isLandable": false})),
				("Neutron Star", json!({})),
			],
		),
		system(
			"Taken",
			42.0,
			&json!({"stations": [port(3, "Green", "Federation", &["Dock"])]}),
			&[("Earth-like world", json!({}))],
		),
		system(
			"Lonely",
			-60.0,
			&json!({}),
			&[("Earth-like world", json!({}))],
		),
	]
}

fn only(aspect: &str) -> ColonyWeights {
	let mut weights = json!({"supplies": 0, "room": 0, "special": 0, "location": 0});
	weights[aspect] = json!(10);
	serde_json::from_value(weights).unwrap()
}

#[track_caller]
fn close(value: &Value, expected: f64) {
	let value = value.as_f64().unwrap();
	assert!(
		(value - expected).abs() < 0.051,
		"{value} is not {expected}"
	);
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn the_weights_choose_the_best_system() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	for (aspect, expected) in [
		// Those that are equal come nearest first.
		("supplies", ["Rocky", "Rings", "Bare", "Eden"]),
		("room", ["Rocky", "Rings", "Eden", "Bare"]),
		("special", ["Eden", "Rings", "Bare", "Rocky"]),
		("location", ["Bare", "Rocky", "Rings", "Eden"]),
	] {
		let weights = only(aspect);
		let search = ColonySearch {
			weights,
			..ColonySearch::default()
		};
		let found = galaxy.find(&search).await?;
		assert!(found.search_complete);
		assert_eq!(names(&found), expected, "{aspect}");
		for row in &found.rows {
			assert_eq!(row["total"], row["scores"][aspect]["score"]);
		}
	}
	let found = galaxy.find(&ColonySearch::default()).await?;
	for row in &found.rows {
		let scores = ["supplies", "room", "special", "location"];
		let sum: f64 = scores
			.iter()
			.map(|aspect| row["scores"][aspect]["score"].as_f64().unwrap())
			.sum();
		close(&row["total"], sum / 4.0);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_row_says_what_is_behind_its_scores() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let found = galaxy.find(&ColonySearch::default()).await?;
	let row = |name: &str| found.rows.iter().find(|row| row["name"] == name).unwrap();
	let rocky = row("Rocky");
	assert_eq!(
		rocky["scores"]["supplies"]["reasons"],
		json!([
			{"fact": "landable_rocky", "count": 2.0, "points": 50.0},
			{"fact": "near_landable_rocky", "count": 1.0, "points": 10.0},
			{"fact": "landable_metal", "count": 1.0, "points": 14.0},
		])
	);
	close(&rocky["scores"]["supplies"]["score"], 74.0);
	// 40 * 0.9 for the center, 30 * 2/3 for the hub, 2 for one neighbor, 20 for a power.
	close(&rocky["scores"]["location"]["score"], 78.0);
	assert_eq!(rocky["scan"]["state"], "complete");
	assert_eq!(rocky["position_ly"], json!([10, 0, 0]));
	assert_eq!(rocky["star_class"], "K");
	assert_eq!(rocky["scan"]["reported_total"], 4);
	assert_eq!(rocky["scan"]["known"], 4);
	assert_eq!(
		(
			&rocky["bodies"]["stars"],
			&rocky["bodies"]["planets"],
			&rocky["bodies"]["landable"]
		),
		(&json!(1), &json!(3), &json!(3))
	);
	// The nearer one, although its number is higher.
	assert_eq!(
		rocky["refinery_world"],
		json!({"body_id": 3, "name": "Rocky 3", "arrival_ls": 300})
	);
	assert_eq!(
		rocky["port_economies"],
		json!([{"economy": "refinery", "bodies": 2}, {"economy": "extraction", "bodies": 1},
			{"economy": "military", "bodies": 1}])
	);
	assert_eq!(rocky["inhabited_within_15_ly"], 1);
	for place in ["nearest_inhabited", "supply_hub", "power_support"] {
		assert_eq!(rocky[place]["name"], "Home");
		assert_eq!(rocky[place]["economy"], "refinery");
		assert_eq!(rocky[place]["controlling_faction"], "Red");
		assert_eq!(rocky[place]["power_state"], "fortified");
		close(&rocky[place]["distance_ly"], 10.0);
	}
	let claim = &rocky["claim_station"];
	assert_eq!(
		(&claim["id"], &claim["faction"]),
		(&json!("1"), &json!("Blue"))
	);
	assert_eq!(claim["system"]["name"], "Home");

	let rings = row("Rings");
	assert_eq!(rings["scan"]["state"], "partial");
	assert_eq!(
		rings["rings"],
		json!([{"body_id": 1, "ordinal": 1, "name": "Rings 1 A Ring", "class": "metallic",
			"reserve": "pristine", "hotspots": [{"name": "platinum", "count": 2}]}])
	);
	// 5 for the reserves, 4 for two hotspots, 4 for life.
	close(&rings["scores"]["special"]["score"], 13.0);

	// Nothing is known about it, and it says so.
	let bare = row("Bare");
	assert_eq!(
		bare["scan"],
		json!({"state": "none", "reported_total": null, "known": 0, "scanned": 0})
	);
	assert_eq!(
		bare["scores"]["supplies"],
		json!({"score": 0.0, "reasons": []})
	);
	assert_eq!(bare["refinery_world"], Value::Null);
	// Its neighbor has a station, and nobody reported the contact there.
	let eden = row("Eden");
	assert_eq!(eden["claim_station"], Value::Null);
	assert_eq!(eden["nearest_inhabited"]["name"], "Second");
	assert_eq!(eden["supply_hub"], Value::Null, "too few people");
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn filters_leave_out_what_lacks_them() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let any = ColonySearch::default;
	let must = |must_have: &[MustHave]| ColonySearch {
		must_have: must_have.to_vec(),
		..any()
	};
	for (search, mut expected) in [
		(must(&[MustHave::LandableRocky]), vec!["Rocky"]),
		(must(&[MustHave::LandableMetal]), vec!["Rocky"]),
		(must(&[MustHave::EarthLike]), vec!["Eden"]),
		(must(&[MustHave::WaterWorld]), vec![]),
		(must(&[MustHave::Terraformable]), vec![]),
		(must(&[MustHave::Life]), vec!["Rings"]),
		(must(&[MustHave::PristineRings]), vec!["Rings"]),
		(must(&[MustHave::BlackHoleOrNeutronStar]), vec!["Eden"]),
		(must(&[MustHave::FullScan]), vec!["Eden", "Rocky"]),
		(must(&[MustHave::Life, MustHave::LandableRocky]), vec![]),
		(
			ColonySearch {
				min_landable: Some(1),
				..any()
			},
			vec!["Rings", "Rocky"],
		),
		(
			ColonySearch {
				min_landable: Some(3),
				..any()
			},
			vec!["Rocky"],
		),
		(
			ColonySearch {
				min_landable: Some(4),
				..any()
			},
			vec![],
		),
	] {
		let mut found = galaxy.names(&search).await?;
		found.sort_unstable();
		expected.sort_unstable();
		assert_eq!(found, expected, "{search:?}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn claims_start_where_the_search_asks() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let any = ColonySearch::default;
	let text = |text: &str| Some(text.to_owned());
	for (search, mut expected) in [
		(
			ColonySearch {
				claim_faction: text("blue"),
				..any()
			},
			vec!["Bare", "Rings", "Rocky"],
		),
		// It controls the system, and another one owns the station.
		(
			ColonySearch {
				claim_faction: text("Red"),
				..any()
			},
			vec![],
		),
		(
			ColonySearch {
				claim_allegiance: text("Empire"),
				..any()
			},
			vec!["Bare", "Rings", "Rocky"],
		),
		(
			ColonySearch {
				claim_allegiance: text("Federation"),
				..any()
			},
			vec![],
		),
		(
			ColonySearch {
				departure_faction: text("Green"),
				..any()
			},
			vec!["Eden"],
		),
		(
			ColonySearch {
				departure_power: text("aisling_duval"),
				..any()
			},
			vec!["Bare", "Rings", "Rocky"],
		),
		(
			ColonySearch {
				departure_faction: text("Green"),
				departure_power: text("aisling_duval"),
				..any()
			},
			vec![],
		),
		// Fortified, so within 20 light-years.
		(
			ColonySearch {
				acquisition_power: text("Aisling Duval"),
				..any()
			},
			vec!["Bare", "Rings", "Rocky"],
		),
	] {
		let mut found = galaxy.names(&search).await?;
		found.sort_unstable();
		expected.sort_unstable();
		assert_eq!(found, expected, "{search:?}");
	}
	let found = galaxy
		.find(&ColonySearch {
			acquisition_power: text("aisling_duval"),
			..any()
		})
		.await?;
	for row in &found.rows {
		assert_eq!(row["power_support"]["name"], "Home");
		assert_eq!(row["power_support"]["power"], "aisling_duval");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_home_system_replaces_the_center_in_the_location() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = ColonySearch {
		weights: only("location"),
		home_system: Some("Eden".into()),
		..ColonySearch::default()
	};
	let found = galaxy.find(&search).await?;
	let eden = found.rows.iter().find(|row| row["name"] == "Eden").unwrap();
	close(&eden["home_distance_ly"], 0.0);
	close(&eden["distance_ly"], 45.0);
	// All of the home, and 2 for the neighbor.
	close(&eden["scores"]["location"]["score"], 42.0);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_search_that_cannot_be_answered_says_so() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let text = |text: &str| Some(text.to_owned());
	let any = ColonySearch::default;
	let weights = |value| ColonyWeights {
		supplies: value,
		room: value,
		special: value,
		location: value,
	};
	for search in [
		ColonySearch {
			weights: weights(0),
			..any()
		},
		ColonySearch {
			weights: weights(11),
			..any()
		},
		ColonySearch {
			home_system: text("Nowhere"),
			..any()
		},
		ColonySearch {
			claim_faction: text("Nobody"),
			..any()
		},
		ColonySearch {
			departure_power: text("nobody"),
			..any()
		},
		ColonySearch {
			claim_allegiance: text("nobody"),
			..any()
		},
	] {
		let error = galaxy.find(&search).await.unwrap_err();
		assert!(error.is::<Refused>(), "{search:?}: {error:#}");
	}
	// Without time nothing is known at any distance.
	let found = find_colonies(&mut galaxy.db, &any(), &near(), Duration::ZERO).await?;
	assert!(!found.search_complete);
	assert_eq!(found.rows, [] as [Value; 0]);
	assert!(found.searched_radius_ly < near().radius_ly);
	Ok(())
}
