#![cfg(unix)]
//! The examples of questions, asked of the real API and the real searches in a
//! made-up galaxy. Together with `question_examples` this shows that the documented
//! answers are what a client gets.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "support/galaxy_api.rs"]
mod galaxy_api;
#[path = "../../edd-private-journal/tests/support/mod.rs"]
mod private_fixture;
#[path = "support/questions.rs"]
mod questions;
mod support;
use anyhow::{Context, Result, ensure};
use edd_test_support::IsolatedPostgres;
use galaxy_api::{Api, by_value, catalog};
use private_fixture::{Archive, Temp, record};
use questions::{Outcome, examples};
use serde_json::{Value, json};
use support::{Client, TemporaryToken};

const READER: &str = "synthetic-question-reader-token";
const COLLECTOR: &str = "synthetic-question-collector-token";
const SOL: u64 = 10_477_373_803;
const EARLIER: &str = "2026-12-01T09:00:00Z";
const LATER: &str = "2026-12-20T18:00:00Z";

fn system(name: &str, number: u64, at: [f64; 3], fields: &Value) -> Value {
	galaxy_api::system(name, number, at, EARLIER, fields)
}

/// A station with its price to buy platinum, price to sell it, supply and demand.
fn station(id: u32, name: &str, at: &str, services: &[&str], platinum: [i32; 4]) -> Value {
	let (kind, large) = if name.ends_with("Outpost") {
		("Outpost", 0)
	} else {
		("Coriolis Starport", 4)
	};
	let [buy, sell, supply, demand] = platinum;
	json!({"id": id, "name": name, "type": kind, "updateTime": at, "distanceToArrival": 250.0,
		"primaryEconomy": "Refinery", "services": services,
		"landingPads": {"small": 2, "medium": 1, "large": large},
		"market": {"updateTime": at, "commodities": [{"symbol": "Platinum", "name": "Platinum",
			"buyPrice": buy, "sellPrice": sell, "supply": supply, "demand": demand}]}})
}

fn world(name: &str, class: &str, terraforming: &str) -> Value {
	json!({"bodyId": 3, "name": name, "type": "Planet", "subType": class, "terraformingState": terraforming,
		"earthMasses": 1.0, "isLandable": false, "distanceToArrival": 400.0, "updateTime": LATER})
}

/// Besides the answers there is something that each wrong call would find: a
/// station that only sells platinum, better prices without demand or too far away,
/// a nearer station without repair, and a more valuable body of another class.
fn galaxy() -> Vec<Value> {
	let repair = &["Dock", "Market", "Repair"][..];
	vec![
		system(
			"Sol",
			1,
			[0.0, 0.0, 0.0],
			&json!({"id64": SOL, "stations": [
				station(101, "Example Dock", LATER, &["Dock", "Market"], [30_000, 0, 500, 0]),
			]}),
		),
		system(
			"Example Alpha",
			2,
			[5.0, 12.0, 0.0],
			&json!({"stations": [station(102, "Example Port", LATER, repair, [0, 48_000, 0, 900])]}),
		),
		system(
			"Example Beta",
			3,
			[0.0, 7.0, 24.0],
			&json!({"stations": [station(103, "Example Outpost", EARLIER, repair, [0, 61_500, 0, 120])]}),
		),
		system(
			"Example Gamma",
			4,
			[0.0, 0.0, 40.0],
			&json!({"stations": [station(104, "Example Hub", LATER, repair, [0, 90_000, 0, 0])]}),
		),
		system(
			"Example Delta",
			5,
			[60.0, 0.0, 0.0],
			&json!({
				"stations": [station(105, "Example Ring", LATER, repair, [0, 95_000, 0, 5_000])],
				"bodies": [
					world("Example Delta 3", "Water world", "Not terraformable"),
				],
			}),
		),
		system(
			"Example Epsilon",
			6,
			[0.0, 0.0, 300.0],
			&json!({"bodies": [world("Example Epsilon 3", "Water world", "Terraformable")]}),
		),
		system(
			"Example Zeta",
			7,
			[0.0, 80.0, 0.0],
			&json!({"bodies": [world("Example Zeta 3", "Earth-like world", "Not terraformable")]}),
		),
		system(
			"Example Eta",
			8,
			[0.0, 0.0, 700.0],
			&json!({"bodies": [world("Example Eta 3", "Water world", "Terraformable")]}),
		),
	]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server and a real API"]
async fn the_searches_give_the_documented_answers() -> Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let database = catalog(&server, &galaxy()).await?;

	let temp = Temp::new("questions")?;
	let tokens = [
		TemporaryToken::new(READER)?,
		TemporaryToken::new(COLLECTOR)?,
	];
	let nowhere = Archive::new(&temp.0, "nowhere", "synthetic-collector", "nowhere")?;
	let at_sol = Archive::new(&temp.0, "at-sol", "synthetic-collector", "at-sol")?;
	at_sol.batch(&[record(
		1,
		json!({"event": "Location", "timestamp": LATER, "StarSystem": "Sol",
			"SystemAddress": SOL, "StarPos": [0, 0, 0]}),
	)])?;
	let without = Api::start(&nowhere, &database, tokens.each_ref()).await?;
	let with = Api::start(&at_sol, &database, tokens.each_ref()).await?;
	let mut lost = Client::start_at(&tokens[0].0, &without.base, None, &[]).await?;
	let mut client = Client::start_at(&tokens[0].0, &with.base, None, &[]).await?;

	for (vocabulary, value) in [
		("commodity", "Platinum"),
		("station_service", "repair"),
		("body_class", "water_world"),
	] {
		let known = client
			.call("galaxy_terms", json!({"vocabulary": vocabulary}))
			.await?;
		let known = known["terms"].as_array().context("no terms")?;
		ensure!(known.contains(&json!(value)), "{vocabulary}: {known:?}");
	}

	let mut differing = Vec::new();
	for example in examples()?.into_iter().filter(|one| one.reproducible) {
		let client = if example.outcome == Outcome::NeedsStart {
			&mut lost
		} else {
			&mut client
		};
		let call = json!({"name": example.tool, "arguments": example.arguments});
		let result = client.request("tools/call", call).await?;
		assert_eq!(Outcome::of(&result)?, example.outcome, "{}", example.name);
		if example.outcome == Outcome::NeedsStart {
			continue;
		}
		let mut answer: Value =
			serde_json::from_str(result["content"][0]["text"].as_str().unwrap())?;
		let fields = answer.as_object_mut().unwrap();
		assert_eq!(fields.remove("commander"), Some(json!("synthetic")));
		// The examples leave out what other searches are about, and the evidence of
		// a location that changes with the time of the test.
		fields.remove("technology_broker_reports");
		if let Some(Value::Object(location)) = answer.pointer_mut("/center_context/location") {
			location.remove("observation").context("no evidence")?;
			location.remove("received_at_unix").context("no receipt")?;
		}
		if by_value(&answer) != by_value(&example.response.body) {
			differing.push(json!({"name": example.name, "answer": answer}));
		}
	}
	assert!(
		differing.is_empty(),
		"other answers than documented: {}",
		json!(differing)
	);
	lost.close().await?;
	client.close().await?;
	drop((without, with));
	server.stop().await
}
