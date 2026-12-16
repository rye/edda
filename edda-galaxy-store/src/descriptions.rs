//! What the tables and indexes are for, for storage reports.
use std::{collections::BTreeMap, sync::LazyLock};

static DESCRIPTIONS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
	serde_json::from_str(include_str!("descriptions.json")).expect("descriptions are valid")
});

/// Says what a table without a comment in the database holds, or what an index
/// is for.
#[must_use]
pub fn description(relation: &str) -> Option<&'static str> {
	DESCRIPTIONS.get(relation).map(String::as_str)
}
