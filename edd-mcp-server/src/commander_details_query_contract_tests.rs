//! The contracts of the wealth, faction, engineer, voucher, crime debt and trade tools,
//! checked on the registered tools only.
use super::Bridge;
use serde_json::{Value, to_value};

fn tool(name: &str) -> rmcp::model::Tool {
	Bridge::tool_router()
		.list_all()
		.into_iter()
		.find(|tool| tool.name == name)
		.unwrap_or_else(|| panic!("{name} is registered"))
}

#[test]
fn the_tools_are_closed_read_only_queries_with_their_own_arguments() {
	for (name, arguments) in [
		("get_wealth_history", &["limit", "offset"][..]),
		("get_faction_reputation", &["limit", "offset"]),
		("get_engineers", &[]),
		("get_vouchers", &["limit", "offset", "view"]),
		("get_crime_debts", &["limit", "offset", "view"]),
		("get_trades", &["from", "limit", "offset", "to", "view"]),
	] {
		let tool = tool(name);
		let schema = to_value(&*tool.input_schema).unwrap();
		let mut properties: Vec<_> = schema["properties"]
			.as_object()
			.into_iter()
			.flat_map(serde_json::Map::keys)
			.map(String::as_str)
			.collect();
		properties.sort_unstable();
		assert_eq!(properties, arguments, "{name}");
		let annotations = to_value(tool.annotations.expect("annotations")).unwrap();
		for (hint, expected) in [
			("readOnlyHint", true),
			("destructiveHint", false),
			("idempotentHint", true),
			("openWorldHint", false),
		] {
			assert_eq!(annotations[hint], Value::Bool(expected), "{name}");
		}
	}
}

#[test]
fn the_tools_say_what_is_unknown() {
	for (name, phrases) in [
		(
			"get_wealth_history",
			[
				"null means unknown, not zero",
				"No event states either between game starts",
				"starts_may_be_missing",
			],
		),
		(
			"get_faction_reputation",
			[
				"unknown reputation, not a neutral one",
				"only when the commander arrives in a system",
				"reports_may_be_missing",
			],
		),
		(
			"get_engineers",
			[
				"null means unknown or not stated, not zero",
				"not a statement that the engineer is undiscovered",
				"may_be_outdated",
			],
		),
		(
			"get_vouchers",
			[
				"credits null means unknown, not zero",
				"combat bonds are never certain",
				"vouchers from before the captured journal are missing",
			],
		),
		(
			"get_crime_debts",
			[
				"credits null means unknown, not zero",
				"no_known_debt is not a clean record",
				"debts from before the captured journal are missing",
			],
		),
		(
			"get_trades",
			[
				"null means unknown, not zero",
				"all of the sale counts as profit",
				"what was before the captured journal is missing",
			],
		),
	] {
		let tool = tool(name);
		let description = tool.description.as_deref().unwrap_or_default();
		for phrase in phrases {
			assert!(description.contains(phrase), "{phrase}: {description}");
		}
	}
}
