//! The contract of `get_community_goals`, checked on the registered tool only.
//! Nothing is called, served or connected.
use super::Bridge;
use serde_json::{Value, to_value};

fn tool() -> rmcp::model::Tool {
	Bridge::tool_router()
		.list_all()
		.into_iter()
		.find(|tool| tool.name == "get_community_goals")
		.expect("get_community_goals is registered")
}

#[test]
fn goals_tool_takes_no_arguments() {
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
fn goals_tool_is_a_closed_read_only_query() {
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
fn goals_tool_says_how_old_the_numbers_are_and_that_null_is_unknown() {
	let tool = tool();
	let description = tool.description.as_deref().unwrap_or_default();
	for phrase in [
		"ordered by deadline",
		"as old as listed.observed_at",
		"null means unknown, not zero",
		"not_listed",
		"end_may_be_missed",
		"reward is the credits paid",
		"past_deadline",
		"may_be_outdated",
		"commander reset",
	] {
		assert!(description.contains(phrase), "{phrase}: {description}");
	}
}
