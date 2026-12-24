//! The contract of `get_powerplay`, checked on the registered tool only.
//! Nothing is called, served or connected.
use super::Bridge;
use serde_json::{Value, to_value};

fn tool() -> rmcp::model::Tool {
	Bridge::tool_router()
		.list_all()
		.into_iter()
		.find(|tool| tool.name == "get_powerplay")
		.expect("get_powerplay is registered")
}

#[test]
fn powerplay_tool_takes_no_arguments() {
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
fn powerplay_tool_is_a_closed_read_only_query() {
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
fn powerplay_tool_says_that_activity_is_unknown_and_null_is_unknown() {
	let tool = tool();
	let description = tool.description.as_deref().unwrap_or_default();
	for phrase in [
		"null means unknown, not zero",
		"the activity that earned merits is unknown and is never guessed",
		"never infers a pledge from a missing statement",
		"PowerplayJoin or PowerplayDefect starts anew",
		"including gains no longer listed",
		"difference is stated minus expected",
		"pledge_may_be_outdated",
		"rank_may_be_outdated",
		"merits_may_be_outdated",
		"time_pledged_may_be_outdated",
		"commander reset",
	] {
		assert!(description.contains(phrase), "{phrase}: {description}");
	}
}
