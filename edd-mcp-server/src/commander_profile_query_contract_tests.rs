//! The contract of `get_commander_profile`, checked on the registered tool only. Nothing
//! is called, served or connected.
use super::Bridge;
use serde_json::{Value, to_value};

fn tool() -> rmcp::model::Tool {
	Bridge::tool_router()
		.list_all()
		.into_iter()
		.find(|tool| tool.name == "get_commander_profile")
		.expect("get_commander_profile is registered")
}

#[test]
fn profile_tool_takes_no_arguments() {
	let schema = to_value(&*tool().input_schema).unwrap();
	assert_eq!(schema["type"], "object", "{schema}");
	assert!(
		schema.get("properties").is_none_or(|properties| properties
			.as_object()
			.is_some_and(serde_json::Map::is_empty)),
		"{schema}"
	);
	assert!(
		schema
			.get("required")
			.is_none_or(|required| required.as_array().is_some_and(Vec::is_empty)),
		"{schema}"
	);
}

#[test]
fn profile_tool_is_a_closed_read_only_query() {
	let annotations = to_value(tool().annotations.expect("annotations")).unwrap();
	for (hint, expected) in [
		("readOnlyHint", true),
		("destructiveHint", false),
		("idempotentHint", true),
		("openWorldHint", false),
	] {
		assert_eq!(annotations[hint], Value::Bool(expected), "{annotations}");
	}
}

#[test]
fn profile_tool_says_that_credits_are_as_old_as_the_game_start() {
	let tool = tool();
	let description = tool.description.as_deref().unwrap_or_default();
	for phrase in [
		"null means unknown, not zero",
		"not the current balance",
		"later income and spending are not added",
		"distances in light-years (_ly)",
		"these counts: insurance_claims",
		"combat_bonds",
		"combat leaves out what Statistics counts separately for on-foot combat",
		"name_may_be_outdated",
		"credits_may_be_outdated",
		"totals_may_be_outdated",
		"commander reset",
	] {
		assert!(description.contains(phrase), "{phrase}: {description}");
	}
}
