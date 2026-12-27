//! Stations with a Guardian or Human technology broker: only the commander's own
//! unlocks say which kind it is, and everything else leaves it unknown.
use super::{AT, Galaxy, each, system};
use anyhow::Result;
use serde_json::{Value, json};

const BOOSTER: &str = "Int_GuardianFSDBooster_Size1";
const LATER: &str = "2026-12-10T12:00:00Z";

fn port(id: u32, name: &str, services: &[&str], fields: &Value) -> Value {
	let mut port = json!({"id": id, "name": name, "type": "Coriolis Starport", "updateTime": AT,
		"distanceToArrival": 250.0, "services": services,
		"landingPads": {"small": 2, "medium": 1, "large": 4}});
	port.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	port
}

/// The two station and system names from #435 label the regression cases.
/// All locations, market IDs and unlocks here are synthetic.
fn galaxy() -> Vec<Value> {
	let broker = &["Dock", "Outfitting", "Technology Broker"][..];
	let booster = json!({"primaryEconomy": "High Tech", "allegiance": "Independent",
		"outfitting": {"updateTime": AT, "modules": [{"symbol": BOOSTER,
			"name": "Guardian FSD Booster", "class": 1, "rating": "H", "category": "internal"}]}});
	[
		(
			2.0,
			port(301, "Example Plain", &["Dock", "Outfitting"], &booster),
		),
		(5.0, port(302, "Example Guardian Rumor", broker, &booster)),
		(8.0, port(303, "Polygondwana Land", broker, &json!({}))),
		(12.0, port(304, "Example Human", broker, &json!({}))),
		(20.0, port(305, "Melvin Terminal", broker, &json!({}))),
	]
	.into_iter()
	.zip(1..)
	.map(|((x, port), number)| {
		let name = match number {
			3 => "HIP 76875".to_owned(),
			5 => "Asturindjin".to_owned(),
			_ => format!("Example System {number}"),
		};
		system(&name, number, [x, 0.0, 0.0], &json!({"stations": [port]}))
	})
	.collect()
}

fn unlock(kind: &str, market: u32, at: &str, item: &str) -> Value {
	json!({"timestamp": at, "event": "TechnologyBroker", "BrokerType": kind, "MarketID": market,
		"ItemsUnlocked": [{"Name": item, "Name_Localised": "Synthetic item"}],
		"Commodities": [], "Materials": []})
}

fn request(filter: &Value, limit: u8) -> Value {
	json!({"center": [0, 0, 0], "radius_ly": 50, "limit": limit, "filter": filter})
}

fn journal() -> [Value; 4] {
	[
		unlock("guardian", 303, "2025-01-01T00:00:00Z", "Synthetic_Old"),
		unlock("human", 304, "2026-11-20T00:00:00Z", "Synthetic_Human"),
		unlock("guardian", 305, "2026-12-05T00:00:00Z", BOOSTER),
		unlock("human", 303, LATER, "Int_Engineered_FSD_V1"),
	]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server, real APIs and real MCP servers"]
async fn only_unlocks_say_what_kind_of_broker_a_station_has() -> Result<()> {
	let galaxy = Galaxy::new(&galaxy()).await?;
	let mut access = galaxy.open("unlocks", &journal()).await?;

	// The nearest Guardian broker is the farthest of all, and there is one.
	let guardian = json!({"technology_broker_type": "guardian"});
	for limit in [1, 20] {
		let answer = access.ask("stations", &request(&guardian, limit)).await?;
		assert_eq!(each(&answer["rows"], "/name"), ["Melvin Terminal"]);
		assert_eq!(answer["rows"][0]["system"]["name"], "Asturindjin");
		assert_eq!(answer["search_complete"], true);
		let row = &answer["rows"][0];
		assert_eq!(row["distance_ly"], 20.0);
		let time = "2026-12-05T00:00:00Z";
		assert!(row["technology_broker"]["age_hours"].is_number());
		assert_eq!(
			super::without_ages(&row["technology_broker"]),
			json!({"type": "guardian", "status": "verified", "observed_at": time,
				"contradicted": false,
				"evidence": [{"type": "guardian", "source": "journal_unlock", "observed_at": time}],
				"observed_unlocks": [{"item": BOOSTER, "name": "Synthetic item", "observed_at": time}]})
		);
		let coverage = &answer["technology_broker_reports"];
		assert_eq!(coverage["stations"], 3);
		assert_eq!(coverage["reports_may_be_missing"], false);
		assert_eq!(coverage["processed_through"], "4");
	}

	let human = json!({"technology_broker_type": "human"});
	let answer = access.ask("stations", &request(&human, 20)).await?;
	assert_eq!(
		each(&answer["rows"], "/name"),
		["Polygondwana Land", "Example Human"]
	);
	assert_eq!(answer["rows"][0]["system"]["name"], "HIP 76875");
	let changed = &answer["rows"][0]["technology_broker"];
	assert_eq!(changed["contradicted"], true);
	assert_eq!(changed["observed_at"], LATER);
	assert_eq!(each(&changed["evidence"], "/type"), ["human", "guardian"]);

	// A search for any broker still finds all of them, also the unknown one.
	let any = json!({"services": ["technology_broker"]});
	let answer = access.ask("stations", &request(&any, 20)).await?;
	let rows = &answer["rows"];
	assert_eq!(each(rows, "/id"), ["302", "303", "304", "305"]);
	assert_eq!(
		each(rows, "/technology_broker/type"),
		[
			&Value::Null,
			&json!("human"),
			&json!("human"),
			&json!("guardian")
		]
	);
	let unknown = json!({"type": null, "status": "unknown", "observed_at": null,
		"contradicted": false, "evidence": [], "observed_unlocks": []});
	assert_eq!(rows[0]["technology_broker"], unknown);

	// To sell the booster is not to unlock it.
	let stock = json!({"modules": [{"name": BOOSTER}]});
	let answer = access.ask("stations", &request(&stock, 20)).await?;
	assert_eq!(each(&answer["rows"], "/id"), ["301", "302"]);
	assert_eq!(
		each(&answer["rows"], "/technology_broker/status"),
		[&Value::Null, &json!("unknown")]
	);
	let both = json!({"modules": [{"name": BOOSTER}], "technology_broker_type": "guardian"});
	let answer = access.ask("stations", &request(&both, 20)).await?;
	assert_eq!(answer["rows"], json!([]));

	// Without a verified broker in reach there are no rows, and the answer says
	// that the others are unknown.
	let mut near = request(&guardian, 20);
	near["radius_ly"] = json!(15);
	let answer = access.ask("stations", &near).await?;
	assert_eq!(answer["rows"], json!([]));
	let caveat = answer["technology_broker_reports"]["caveat"].to_string();
	assert!(caveat.contains("unknown, not absent"), "{caveat}");

	// An unlock can be too old to rely on. It stays visible.
	let mut recent = any.clone();
	recent["max_broker_evidence_age_hours"] = json!(1);
	let answer = access.ask("stations", &request(&recent, 20)).await?;
	assert_eq!(
		each(&answer["rows"], "/technology_broker/status"),
		["unknown", "stale", "stale", "stale"]
	);
	let mut recent = guardian.clone();
	recent["max_broker_evidence_age_hours"] = json!(1);
	let answer = access.ask("stations", &request(&recent, 20)).await?;
	assert_eq!(answer["rows"], json!([]));

	let sessions = check_privacy(&galaxy, access, &guardian, &any, &unknown).await?;
	galaxy.close(sessions).await
}

async fn check_privacy(
	galaxy: &Galaxy,
	mut access: super::Access,
	guardian: &Value,
	any: &Value,
	unknown: &Value,
) -> Result<[super::Access; 2]> {
	let mut claimed = guardian.clone();
	claimed["broker_reports"] = json!({"302": {"evidence": [{"type": "guardian",
		"source": "journal_unlock", "observed_at": LATER}]}});
	access
		.refused("stations", &request(&claimed, 20), "unknown field")
		.await?;
	access
		.unauthorized("stations", &request(guardian, 20))
		.await?;
	let mut other = galaxy.open("no-unlocks", &[]).await?;
	let answer = other.ask("stations", &request(guardian, 20)).await?;
	assert_eq!(answer["rows"], json!([]));
	assert_eq!(answer["technology_broker_reports"]["stations"], 0);
	let answer = other.ask("stations", &request(any, 20)).await?;
	assert_eq!(each(&answer["rows"], "/id"), ["302", "303", "304", "305"]);
	for row in answer["rows"].as_array().unwrap() {
		assert_eq!(&row["technology_broker"], unknown);
	}

	Ok([access, other])
}
