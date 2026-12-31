use super::Bridge;
use serde_json::{Value, to_value};

/// The values that an enum accepts. Each has a description of its own.
fn choices(schema: &Value) -> Vec<&str> {
	let choices = schema["oneOf"].as_array().unwrap();
	assert!(choices.iter().all(|one| one["description"].is_string()));
	choices
		.iter()
		.map(|one| one["const"].as_str().unwrap())
		.collect()
}

#[test]
fn registered_query_tools_keep_input_schemas() {
	let router = Bridge::tool_router();
	let baseline: Value = serde_json::from_str(include_str!(
		"../tests/fixtures/query-tool-input-schemas.json"
	))
	.unwrap();
	for (name, expected) in baseline.as_object().unwrap() {
		let schema = &router.get(name).unwrap().input_schema;
		assert_eq!(&to_value(schema).unwrap(), expected, "{name}");
	}
}

#[test]
fn station_search_offers_a_strict_broker_kind() {
	let router = Bridge::galaxy_router();
	let tool = router.get("galaxy_stations").unwrap();
	let schema = to_value(&tool.input_schema).unwrap();
	assert_eq!(
		choices(&schema["$defs"]["BrokerType"]),
		["guardian", "human"],
		"{schema}"
	);
	assert!(
		schema["$defs"]["StationSearch"]["properties"]["technology_broker_type"].is_object(),
		"{schema}"
	);
	let properties = &schema["$defs"]["StationSearch"]["properties"];
	assert!(
		properties["max_broker_evidence_age_hours"].is_object(),
		"{schema}"
	);
	assert!(properties.get("broker_reports").is_none(), "{schema}");
	let description = tool.description.as_deref().unwrap_or_default();
	assert!(
		description.contains("technology_broker_type"),
		"{description}"
	);
}

#[test]
fn market_search_says_what_nested_brokers_carry() {
	let router = Bridge::galaxy_router();
	let tool = router.get("galaxy_markets").unwrap();
	let description = tool.description.as_deref().unwrap_or_default();
	assert!(
		description.contains("station.technology_broker_type"),
		"{description}"
	);
	let schema = to_value(&tool.input_schema).unwrap();
	let station = &schema["$defs"]["StationSearch"]["properties"];
	assert!(station["technology_broker_type"].is_object(), "{schema}");
	assert!(station.get("broker_reports").is_none(), "{schema}");
}

#[test]
fn body_search_offers_hiding_finished_bodies_but_takes_no_analyses() {
	let router = Bridge::galaxy_router();
	let tool = router.get("galaxy_bodies").unwrap();
	let schema = to_value(&tool.input_schema).unwrap();
	let properties = &schema["$defs"]["BodySearch"]["properties"];
	assert_eq!(properties["hide_completed"]["type"], "boolean", "{schema}");
	assert!(properties.get("analyzed_genera").is_none(), "{schema}");
	let description = tool.description.as_deref().unwrap_or_default();
	assert!(description.contains("hide_completed"), "{description}");
	assert!(
		description.contains("analyzed_genera_reports"),
		"{description}"
	);
}

#[test]
fn hotspot_search_offers_an_optional_sell_radius_and_explains_missing_results() {
	let router = Bridge::galaxy_router();
	let tool = router.get("galaxy_hotspots").unwrap();
	let schema = to_value(&tool.input_schema).unwrap();
	let search = &schema["$defs"]["HotspotSearch"];
	assert!(
		search["properties"]["sell_radius_ly"].is_object(),
		"{schema}"
	);
	assert!(
		!search["required"]
			.as_array()
			.is_some_and(|keys| keys.iter().any(|key| key == "sell_radius_ly"))
	);
	let description = tool.description.as_deref().unwrap_or_default();
	for term in ["sell_radius_ly", "no_sell_in_range", "partial", "timeout"] {
		assert!(description.contains(term), "{description}");
	}
}

#[test]
fn market_search_says_that_the_side_is_the_players() {
	let router = Bridge::galaxy_router();
	let tool = router.get("galaxy_markets").unwrap();
	let schema = to_value(&tool.input_schema).unwrap();
	assert_eq!(
		choices(&schema["$defs"]["Side"]),
		["buy", "sell"],
		"{schema}"
	);
	let side = &schema["$defs"]["MarketSearch"]["properties"]["side"];
	assert_eq!(side["default"], "buy", "{side}");
	let guidance = side["description"].as_str().unwrap();
	assert!(guidance.contains("`buy`, if left out"), "{guidance}");
	assert!(guidance.contains("`sell` finds stations that want it"));
	let description = tool.description.as_deref().unwrap();
	assert!(description.contains("set side to sell"), "{description}");
}

#[test]
fn every_search_near_a_point_explains_an_incomplete_answer() {
	let router = Bridge::galaxy_router();
	let mut searches = 0;
	for tool in router.list_all() {
		let schema = to_value(&tool.input_schema).unwrap();
		if !schema["properties"]["near_system"].is_object() {
			continue;
		}
		let description = tool.description.as_deref().unwrap();
		for term in [
			"search_complete false",
			"searched_radius_ly",
			"no rows then does not mean none",
			"last confirmed commander location",
		] {
			assert!(description.contains(term), "{}: {term}", tool.name);
		}
		searches += 1;
	}
	assert_eq!(searches, 11);
}

#[test]
fn the_server_explains_how_to_search_for_a_question() {
	for term in [
		"no tool takes a sentence",
		"galaxy_terms",
		"Say what you assumed",
		"never pick a start for the player",
		"no filter covers",
		"change only what the player changed",
		"search_complete",
		"galaxy_query_timeout",
		"time of the facts",
		"Ask before a search that costs more",
	] {
		assert!(super::SEARCHING.contains(term), "{term}");
	}
	// No tool takes a question, so that the assistant interprets it.
	for tool in Bridge::every_tool().list_all() {
		let schema = to_value(&tool.input_schema).unwrap();
		for name in ["question", "prompt", "text", "sql"] {
			assert!(
				schema["properties"].get(name).is_none(),
				"{}: {name}",
				tool.name
			);
		}
	}
}
