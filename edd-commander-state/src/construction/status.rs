use super::{commodity_key, label};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_RESOURCES: usize = 128;
const MAX_NAME_BYTES: usize = 128;

/// What one depot report says.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
	/// From 0 to 1.
	pub construction_progress: Option<f64>,
	pub construction_complete: Option<bool>,
	pub construction_failed: Option<bool>,
	/// By name.
	pub resources: Vec<Resource>,
	/// `None` if the report lists no requirements, which does not mean that nothing is left.
	pub total_remaining: Option<u64>,
}

/// One commodity that a site requires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Resource {
	/// The name as [`commodity_key`] gives it.
	pub name: String,
	pub display_name: String,
	pub required: u64,
	pub provided: u64,
	pub remaining: u64,
	pub payment: Option<u64>,
}

impl Status {
	/// Returns `None` for a report with a malformed or repeated resource, or too
	/// many of them. Part of a report is never used.
	pub(super) fn reported_by(event: &Value) -> Option<Self> {
		let rows = event["ResourcesRequired"].as_array()?;
		if rows.len() > MAX_RESOURCES {
			return None;
		}
		let mut resources = BTreeMap::new();
		for row in rows {
			let resource = Resource::reported_by(row)?;
			if resources.insert(resource.name.clone(), resource).is_some() {
				return None;
			}
		}
		let resources: Vec<_> = resources.into_values().collect();
		Some(Self {
			construction_progress: event["ConstructionProgress"]
				.as_f64()
				.filter(|progress| (0.0..=1.0).contains(progress)),
			construction_complete: event["ConstructionComplete"].as_bool(),
			construction_failed: event["ConstructionFailed"].as_bool(),
			total_remaining: if resources.is_empty() {
				None
			} else {
				resources
					.iter()
					.try_fold(0_u64, |sum, row| sum.checked_add(row.remaining))
			},
			resources,
		})
	}
}

impl Resource {
	fn reported_by(row: &Value) -> Option<Self> {
		let name = row["Name"]
			.as_str()
			.filter(|name| name.len() <= MAX_NAME_BYTES)
			.map(commodity_key)
			.filter(|name| !name.is_empty())?;
		let required = row["RequiredAmount"].as_u64()?;
		let provided = row["ProvidedAmount"].as_u64()?;
		Some(Self {
			display_name: label(&row["Name_Localised"]).unwrap_or_else(|| name.clone()),
			name,
			required,
			provided,
			remaining: required.saturating_sub(provided),
			payment: row["Payment"].as_u64(),
		})
	}
}
