//! Rings with platinum hotspots, each with the best place nearby that buys it.
use super::{AT, Access, Galaxy, each, system};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

const LATER: &str = "2026-12-20T18:00:00Z";

/// A gas giant with rings: letter, class and hotspots.
fn giant(system: &str, reserve: Option<&str>, rings: &[(char, Option<&str>, Value)]) -> Value {
	let name = format!("{system} 2");
	let rings: Vec<_> = rings
		.iter()
		.map(|(letter, class, hotspots)| {
			json!({"name": format!("{name} {letter} Ring"), "type": class, "mass": 1.0,
				"innerRadius": 2000.0, "outerRadius": 3000.0,
				"signals": {"signals": hotspots, "updateTime": LATER}})
		})
		.collect();
	json!({"bodyId": 2, "name": name, "type": "Planet", "subType": "Class I gas giant",
		"updateTime": AT, "earthMasses": 90.0, "distanceToArrival": 700.0,
		"reserveLevel": reserve, "rings": rings})
}

/// A station with its price to buy platinum, price to sell it, supply and demand.
fn port(id: u32, name: &str, at: &str, [buy, sell, supply, demand]: [i32; 4]) -> Value {
	json!({"id": id, "name": name, "type": "Coriolis Starport", "updateTime": at,
		"distanceToArrival": 250.0, "services": ["Dock", "Market"],
		"landingPads": {"small": 2, "medium": 1, "large": 4},
		"market": {"updateTime": at, "commodities": [{"symbol": "Platinum", "name": "Platinum",
			"buyPrice": buy, "sellPrice": sell, "supply": supply, "demand": demand}]}})
}

/// The rings nearest first are the reverse of the right order. Around Example
/// Shared there is each buyer that a wrong search would prefer: one that only
/// sells, one that pays more without demand, and one that pays more too far away.
fn galaxy() -> Vec<Value> {
	let platinum = |count: u8| json!({"Platinum": count});
	vec![
		system(
			"Example Single",
			1,
			[10.0, 0.0, 0.0],
			&json!({"bodies": [giant("Example Single", Some("Common"),
				&[('A', Some("Metallic"), platinum(1))])]}),
		),
		system(
			"Example Pair",
			2,
			[0.0, 20.0, 0.0],
			&json!({"bodies": [giant("Example Pair", Some("Pristine"),
				&[('A', Some("Metal Rich"), platinum(2))])]}),
		),
		system(
			"Example Shared",
			3,
			[0.0, 30.0, 0.0],
			&json!({
				"bodies": [giant("Example Shared", Some("Pristine"), &[
					('A', Some("Icy"), json!({"Alexandrite": 9})),
					('B', Some("Metallic"), json!({"Platinum": 2, "Painite": 1})),
				])],
				"stations": [
					port(401, "Example Source", LATER, [30_000, 0, 500, 0]),
					port(402, "Example Full", LATER, [0, 90_000, 0, 0]),
				],
			}),
		),
		system(
			"Example Unknown",
			4,
			[0.0, 0.0, -80.0],
			&json!({"bodies": [giant("Example Unknown", None, &[('A', None, platinum(3))])]}),
		),
		system(
			"Example Beyond",
			5,
			[0.0, 0.0, 150.0],
			&json!({"bodies": [giant("Example Beyond", Some("Pristine"),
				&[('A', Some("Metallic"), platinum(9))])]}),
		),
		system(
			"Example Market",
			6,
			[0.0, 40.0, 0.0],
			&json!({"stations": [
				port(403, "Example Buyer", AT, [0, 61_500, 0, 120]),
				port(404, "Example Second", LATER, [0, 48_000, 0, 900]),
			]}),
		),
		system(
			"Example Distant",
			7,
			[0.0, 95.0, 0.0],
			&json!({"stations": [port(405, "Example Rich", LATER, [0, 95_000, 0, 5_000])]}),
		),
	]
}

fn request(filter: &Value, limit: u8) -> Value {
	let mut request =
		json!({"center": [0, 0, 0], "radius_ly": 100, "limit": limit, "filter": filter});
	request["filter"]["mineral"] = json!("platinum");
	request
}

/// The rings are ranked before the limit, and filters leave out the unknown.
async fn narrower(access: &mut Access) -> Result<()> {
	for (filter, limit, expected) in [
		(json!({}), 1, vec!["Example Unknown 2"]),
		(
			json!({"reserves": ["pristine"]}),
			20,
			vec!["Example Shared 2", "Example Pair 2"],
		),
		(
			json!({"ring_classes": ["metallic"]}),
			20,
			vec!["Example Shared 2", "Example Single 2"],
		),
		(json!({"min_count": 3}), 20, vec!["Example Unknown 2"]),
	] {
		let mut wanted = json!({"sell_radius_ly": 25});
		wanted
			.as_object_mut()
			.unwrap()
			.extend(filter.as_object().unwrap().clone());
		let answer = access.ask("hotspots", &request(&wanted, limit)).await?;
		assert_eq!(each(&answer["rings"], "/body_name"), expected, "{filter}");
	}

	// More demand than the best buyer has leads to the next one.
	let much = json!({"sell_radius_ly": 25, "min_demand": 500, "reserves": ["pristine"]});
	let answer = access.ask("hotspots", &request(&much, 1)).await?;
	let best = &answer["rings"][0]["sell"]["best"];
	assert_eq!(best["station"]["name"], "Example Second");
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server, a real API and a real MCP server"]
async fn hotspot_rings_come_with_the_best_sell_in_range() -> Result<()> {
	let galaxy = Galaxy::new(&galaxy()).await?;
	let mut access = galaxy.open("hotspots", &[]).await?;

	let nearby = json!({"sell_radius_ly": 25});
	let answer = access.ask("hotspots", &request(&nearby, 20)).await?;
	assert_eq!(answer["search_complete"], true);
	assert!(
		answer["ranking"]
			.as_str()
			.unwrap()
			.starts_with("most hotspots")
	);
	let rings = &answer["rings"];
	assert_eq!(
		each(rings, "/ring/name"),
		[
			"Example Unknown 2 A Ring",
			"Example Shared 2 B Ring",
			"Example Pair 2 A Ring",
			"Example Single 2 A Ring",
		],
		"by hotspots, then by others on the ring, not by distance"
	);
	assert_eq!(each(rings, "/hotspot_count"), [3, 2, 2, 1]);
	assert_eq!(each(rings, "/other_hotspot_count"), [0, 1, 0, 0]);
	assert_eq!(rings[1]["other_hotspots"][0]["name"], "painite");
	assert_eq!(each(rings, "/distance_ly"), [80.0, 30.0, 20.0, 10.0]);
	assert_eq!(
		each(rings, "/reserve"),
		[
			&Value::Null,
			&json!("pristine"),
			&json!("pristine"),
			&json!("common")
		]
	);
	assert_eq!(
		each(rings, "/ring/class"),
		[
			&Value::Null,
			&json!("metallic"),
			&json!("metal_rich"),
			&json!("metallic")
		]
	);
	for ring in rings.as_array().unwrap() {
		assert_eq!(ring["arrival_ls"], 700.0);
		assert_eq!(ring["ring"]["signals_at"], "2026-12-20T18:00:00+00:00");
		assert_eq!(ring["scanned_at"], "2026-12-01T09:00:00+00:00");
	}

	// Each ring has the best price within reach of it, not of the start.
	assert_eq!(
		each(rings, "/sell/status"),
		["no_sell_in_range", "found", "found", "no_sell_in_range"]
	);
	assert!(rings[0]["sell"]["best"].is_null());
	let best = &rings[1]["sell"]["best"];
	assert_eq!(best["station"]["name"], "Example Buyer");
	assert_eq!(best["sell_price"], 61_500);
	assert_eq!(best["demand"], 120);
	assert_eq!(best["distance_ly"], 10.0);
	assert_eq!(best["market_at"], "2026-12-01T09:00:00+00:00");
	let age = Utc::now() - AT.parse::<DateTime<Utc>>()?;
	let reported = best["age_hours"].as_f64().unwrap() * 60.0;
	let minutes = i32::try_from(age.num_minutes())?;
	assert!((reported - f64::from(minutes)).abs() < 10.0, "{best}");
	assert_eq!(rings[2]["sell"]["best"]["distance_ly"], 20.0);
	let mut coverage = answer["sell_coverage"].clone();
	assert_eq!(coverage["complete"].take(), true);
	assert_eq!(
		coverage,
		json!({"systems": 4, "found": 2, "no_sell_in_range": 2, "partial": 0, "timeout": 0,
			"complete": null})
	);

	narrower(&mut access).await?;

	// Without a sell radius there are two lists, as before.
	let answer = access.ask("hotspots", &request(&json!({}), 20)).await?;
	assert!(answer.get("rings").is_none());
	assert_eq!(
		each(&answer["hotspots"]["rows"], "/name")[0],
		"Example Single 2"
	);
	assert_eq!(answer["markets"]["rows"][0]["name"], "Example Rich");

	// A ring has a time of its own. The body's is about its surface, which nobody scanned here.
	let search = json!({"center": [0, 0, 0], "radius_ly": 100, "limit": 20,
		"filter": {"signals": [{"name": "platinum"}]}});
	let answer = access.ask("bodies", &search).await?;
	let body = &answer["rows"][0];
	assert_eq!(body["name"], "Example Single 2");
	assert_eq!(body["rings"][0]["signals_at"], "2026-12-20T18:00:00+00:00");
	assert!(body["signals_at"].is_null());

	let absurd = json!({"sell_radius_ly": 1001});
	access
		.refused("hotspots", &request(&absurd, 20), "sell_radius_ly")
		.await?;
	access
		.unauthorized("hotspots", &request(&nearby, 20))
		.await?;
	galaxy.close([access]).await
}
