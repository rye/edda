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
