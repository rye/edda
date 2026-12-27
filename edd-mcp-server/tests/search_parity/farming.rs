//! Places to farm selenium: ranked by the estimated share of its drop pool, with
//! documented farms apart from what the catalog only suggests.
use super::{AT, Galaxy, each, galaxy_api::by_value, system, without_ages};
use anyhow::Result;
use serde_json::{Value, json};

const LATER: &str = "2026-12-20T18:00:00Z";
/// The dashboard's request and its answer. `apps/edd-ui/test/search.test.tsx`
/// builds the same request and shows the answer.
const FIXTURE: &str = include_str!("../fixtures/material-farming.json");

/// A landable body with this composition, and signals of these kinds if any scan
/// looked for them.
fn site(name: &str, number: u64, x: f64, materials: &Value, signals: Option<Value>) -> Value {
	let mut body = json!({"bodyId": 1, "name": format!("{name} 1"), "type": "Planet",
		"subType": "Rocky body", "updateTime": AT, "earthMasses": 0.5, "isLandable": true,
		"gravity": 0.2, "distanceToArrival": 100.0, "materials": materials});
	if let Some(signals) = signals {
		body["signals"] = json!({"signals": signals, "updateTime": LATER});
	}
	system(name, number, [x, 0.0, 0.0], &json!({"bodies": [body]}))
}

/// Every wrong order puts another body first: the most selenium (Example Bare), the
/// nearest (Example Orbit), the largest share without a scan for geology (Example
/// Unseen). HR 3230 has a documented farm. Its place here is made up.
fn galaxy() -> Vec<Value> {
	let geology = |count: u8| Some(json!({"$SAA_SignalType_Geological;": count}));
	let mut orbit = site(
		"Example Orbit",
		7,
		1.0,
		&json!({"Selenium": 9.0, "Zinc": 1.0}),
		geology(5),
	);
	orbit["bodies"][0]["isLandable"] = json!(false);
	vec![
		site(
			"Example Rich",
			1,
			5.0,
			&json!({"Selenium": 4.0, "Zinc": 6.0, "Chromium": 6.0, "Iron": 20.0}),
			geology(2),
		),
		site(
			"Example Lean",
			2,
			9.0,
			&json!({"Selenium": 1.5, "Zinc": 1.5, "Iron": 25.0}),
			geology(3),
		),
		site(
			"Example Sparse",
			3,
			4.0,
			&json!({"Selenium": 3.0}),
			geology(1),
		),
		site(
			"Example Unseen",
			4,
			3.0,
			&json!({"Selenium": 6.0, "Zinc": 1.0}),
			None,
		),
		site(
			"Example Bare",
			5,
			2.0,
			&json!({"Selenium": 8.0, "Zinc": 1.0}),
			Some(json!({"$SAA_SignalType_Biological;": 2})),
		),
		site(
			"Example Beyond",
			6,
			150.0,
			&json!({"Selenium": 9.0, "Zinc": 0.5}),
			geology(9),
		),
		orbit,
		system("HR 3230", 8, [12.0, 0.0, 0.0], &json!({})),
	]
}

fn request(filter: &Value, limit: u8) -> Value {
	let mut request =
		json!({"center": [0, 0, 0], "radius_ly": 100, "limit": limit, "filter": filter});
	request["filter"]["materials"] = json!([{"name": "selenium"}]);
	request["filter"]["farming"] = json!(true);
	request
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server, a real API and a real MCP server"]
async fn farming_sites_have_one_ranking_and_explanation() -> Result<()> {
	let galaxy = Galaxy::new(&galaxy()).await?;
	let here = json!({"event": "Location", "timestamp": LATER, "StarSystem": "Example Start",
		"SystemAddress": 10_477_373_803_u64, "StarPos": [0, 0, 0]});
	let mut access = galaxy.open("farming", &[here]).await?;

	let answer = access.ask("materials", &request(&json!({}), 20)).await?;
	assert_eq!(answer["search_complete"], true);
	let rows = &answer["rows"];
	assert_eq!(
		each(rows, "/name"),
		[
			"Example Lean 1",
			"Example Rich 1",
			"Example Sparse 1",
			"Example Unseen 1",
			"Example Bare 1",
		],
		"less selenium with fewer competitors is first, then what is less certain"
	);
	assert_eq!(each(rows, "/distance_ly"), [9.0, 5.0, 4.0, 3.0, 2.0]);
	let share = "/farming/pool_share_percent";
	assert_eq!(each(rows, share)[..2], [50.0, 25.0]);
	assert!(rows[2].pointer(share).unwrap().is_null(), "unknown");
	assert_eq!(
		each(rows, "/farming/geological_sites"),
		[
			"reported",
			"reported",
			"reported",
			"unknown",
			"none_reported"
		]
	);
	for row in rows.as_array().unwrap() {
		assert_eq!(row["farming"]["evidence"], "catalog_candidate");
		assert_eq!(row["arrival_ls"], 100.0);
		assert_eq!(row["scanned_at"], "2026-12-01T09:00:00+00:00");
		let reported = row["farming"]["geological_sites"] == "reported";
		assert_eq!(row["farming"]["method"].is_object(), reported);
		let reasons = row["farming"]["reasons"].to_string();
		assert!(
			reasons.contains("does not set the drop rate"),
			"no promise: {reasons}"
		);
	}
	assert_eq!(
		each(&rows[1]["farming"]["competing_materials"], "/name"),
		["chromium", "zinc"]
	);
	assert!(rows[3]["signals_at"].is_null());

	let farms = &answer["documented_farms"];
	assert_eq!(answer["farm_lookup_complete"], true);
	assert_eq!(farms.as_array().unwrap().len(), 3);
	assert_eq!(farms[0]["farm"]["body"], "HR 3230 3 a a");
	assert_eq!(farms[0]["farm"]["coordinates"], json!([17.89, 173.34]));
	assert_eq!(farms[0]["distance_ly"], 12.0);
	for farm in farms.as_array().unwrap() {
		assert_eq!(farm["evidence"], "documented_farm");
		assert_eq!(farm["verified_by_eddington"], false);
		assert!(farm["farm"]["source"]["url"].is_string());
		assert!(farm["farm"]["source"]["published"].is_string());
	}
	assert!(farms[1]["distance_ly"].is_null(), "not in this catalog");

	// The order is decided before the limit.
	let first = access.ask("materials", &request(&json!({}), 1)).await?;
	assert_eq!(each(&first["rows"], "/name"), ["Example Lean 1"]);
	let nearest = json!({"farming_order": "distance"});
	let first = access.ask("materials", &request(&nearest, 1)).await?;
	assert_eq!(each(&first["rows"], "/name"), ["Example Bare 1"]);

	// What the dashboard sends before anybody changes the form. It starts at the
	// last confirmed location and says so.
	let fixture: Value = serde_json::from_str(FIXTURE)?;
	assert_eq!(fixture["path"], "/v1/dashboard/search/galaxy/materials");
	let shown = access.ask("materials", &fixture["request"]).await?;
	assert_eq!(shown["center_context"]["kind"], "last_confirmed_commander");
	assert_eq!(shown["rows"], *rows, "the same place, the same answer");
	assert_eq!(shown["documented_farms"], *farms);
	let mut shown = without_ages(&shown);
	for place in [
		"/center_context/location",
		"/center_context/location/observation",
	] {
		// This is when the test ran.
		let known = shown.pointer_mut(place).and_then(Value::as_object_mut);
		known.unwrap().remove("received_at_unix");
	}
	assert_eq!(
		by_value(&shown),
		by_value(&fixture["answer"]),
		"update the fixture that the dashboard's test shows: {shown}"
	);

	galaxy.close([access]).await
}
