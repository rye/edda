use super::Bridge;
use serde_json::{Value, to_value};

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
	let kinds = &schema["$defs"]["BrokerType"]["enum"];
	assert_eq!(kinds, &serde_json::json!(["guardian", "human"]), "{schema}");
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
