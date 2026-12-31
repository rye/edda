//! What the tables and indexes are for, for storage reports.
use std::{collections::BTreeMap, sync::LazyLock};

static DESCRIPTIONS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
	serde_json::from_str(include_str!("descriptions.json")).expect("descriptions are valid")
});

/// Says what a table holds or an index is for, for tools that list them.
///
/// `relation` is the name without the schema. Most tables have a comment in the database
/// that says it. `None` for those, and for a name that is unknown.
#[must_use]
pub fn description(relation: &str) -> Option<&'static str> {
	DESCRIPTIONS.get(relation).map(String::as_str)
}
