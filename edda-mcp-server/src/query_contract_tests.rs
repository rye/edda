use super::Bridge;
use edda_domain::query::{CommodityQuery, ConstructionQuery};
use serde_json::{Value, from_value, json, to_value};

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
fn construction_wire_defaults_explicit_fields_and_decimal_ids() {
	let defaults = json!({
		"market_id": null, "station_name": null, "view": null, "commodity": null,
		"remaining_only": false, "changes_only": false, "before_sequence": null,
		"at_sequence": null, "at_time": null, "limit": null
	});
	for input in [
		json!({}),
		json!({
			"market_id": "18446744073709551615", "view": "history",
			"changes_only": true, "before_sequence": "42", "limit": 100
		}),
		json!({
			"station_name": "Synthetic Depot", "view": "latest", "commodity": "steel",
			"remaining_only": true, "at_sequence": "41"
		}),
		json!({"at_time": "2026-01-01T00:00:00Z"}),
	] {
		let mut expected = defaults.as_object().unwrap().clone();
		expected.extend(input.as_object().unwrap().clone());
		let query: ConstructionQuery = from_value(input).unwrap();
		assert_eq!(to_value(query).unwrap(), Value::Object(expected));
	}
	for invalid in [json!({"market_id": u64::MAX}), json!({"unexpected": true})] {
		assert!(from_value::<ConstructionQuery>(invalid).is_err());
	}
}

#[test]
fn commodity_wire_defaults_explicit_fields_and_center_alias() {
	let query: CommodityQuery = from_value(json!({"commodity": "gold"})).unwrap();
	assert_eq!(
		to_value(query).unwrap(),
		json!({
			"commodity": "gold", "radius_ly": 100.0, "limit": 20, "min_stock": 1,
			"max_age_seconds": null, "include_carriers": true
		})
	);
	let expected = json!({
		"commodity": "gold", "center": [1.0, -2.0, 3.0], "radius_ly": 50.0,
		"limit": 100, "min_stock": 5, "max_age_seconds": 3600, "include_carriers": false
	});
	let mut alias = expected.as_object().unwrap().clone();
	let center = alias.remove("center").unwrap();
	alias.insert("center_ly".into(), center);
	for input in [expected.clone(), Value::Object(alias)] {
		let query: CommodityQuery = from_value(input).unwrap();
		assert_eq!(to_value(query).unwrap(), expected);
	}
	for invalid in [
		json!({}),
		json!({"commodity": "gold", "unexpected": true}),
		json!({"commodity": "gold", "center": [0, 0, 0], "center_ly": [1, 1, 1]}),
	] {
		assert!(from_value::<CommodityQuery>(invalid).is_err());
	}
}

#[test]
fn mcp_commodity_validation_retains_query_limits() {
	let limits = [
		(json!({"radius_ly": 0, "limit": 1, "min_stock": 0}), true),
		(
			json!({
				"radius_ly": 100_000, "limit": 100, "min_stock": i64::MAX,
				"max_age_seconds": i64::MAX, "center": [1e7, -1e7, 0]
			}),
			true,
		),
		(json!({"radius_ly": -1}), false),
		(json!({"radius_ly": 100_001}), false),
		(json!({"limit": 0}), false),
		(json!({"limit": 101}), false),
		(json!({"min_stock": u64::MAX}), false),
		(json!({"max_age_seconds": u64::MAX}), false),
		(json!({"center": [1e7 + 1.0, 0, 0]}), false),
	];
	for (input, valid) in limits {
		let mut input = input;
		input["commodity"] = json!("gold");
		let args: CommodityQuery = from_value(input.clone()).unwrap();
		assert_eq!(crate::galaxy::validate(&args).is_ok(), valid, "{input}");
	}
}
