//! The contract of `get_ranks`, checked on the registered tool only. Nothing
//! is called, served or connected.
use super::Bridge;
use serde_json::{Value, to_value};

fn tool() -> rmcp::model::Tool {
	Bridge::tool_router()
		.list_all()
		.into_iter()
		.find(|tool| tool.name == "get_ranks")
		.expect("get_ranks is registered")
}

#[test]
fn ranks_tool_takes_no_arguments() {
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
fn ranks_tool_is_a_closed_read_only_query() {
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
fn ranks_tool_says_that_null_is_unknown_and_ranks_are_numbers() {
	let tool = tool();
	let description = tool.description.as_deref().unwrap_or_default();
	for phrase in [
		"null means unknown, not zero",
		"after a Promotion it stays null until the next Progress",
		"rank is the game's number",
		"name is the journal appendix label or null",
		"-100 to +100",
		"ranks_may_be_outdated",
		"progress_may_be_outdated",
		"reputation_may_be_outdated",
		"commander reset",
	] {
		assert!(description.contains(phrase), "{phrase}: {description}");
	}
}
