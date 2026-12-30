//! Checks the calculated counts against what the game reports next. The result is a
//! diagnostic: it changes no state and no parser rule.
use super::{MaterialCategory, Materials};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Limits on the input and the report, whatever a checkpoint allows.
const MAX_ITEMS: usize = 1024;
const MAX_NAME_BYTES: usize = 256;

/// How the calculated counts of a category compare with a `Materials` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationStatus {
	/// Every count is the same.
	Match,
	/// At least one count differs, for example because an event was missed or
	/// misunderstood.
	Mismatch,
	/// The calculated counts were not [complete](Materials#completeness), or too large to
	/// compare. So they need not agree.
	Unverifiable,
	/// The event's list for this category can't be used: it is malformed, has a material
	/// twice or is too long.
	InvalidSnapshot,
}

/// One material whose calculated and reported counts differ.
#[derive(Debug, Serialize)]
pub struct MaterialDifference {
	/// The journal's name in lower case.
	pub name: String,
	/// The count from the events before. 0 if it did not have the material.
	pub calculated: u64,
	/// The count in the `Materials` event. 0 if the event does not list the material.
	pub reported: u64,
}

/// The comparison for one category. See [`Materials::reconcile`].
#[derive(Debug, Serialize)]
pub struct MaterialReconciliation {
	/// The category that was compared.
	pub category: MaterialCategory,
	/// The result.
	pub status: ReconciliationStatus,
	/// The materials that differ, by name. Empty unless `status` is
	/// [`Mismatch`](ReconciliationStatus::Mismatch).
	pub differences: Vec<MaterialDifference>,
}

impl Materials {
	/// Compares these counts with a `Materials` event, to find out whether the
	/// calculation went wrong. Empty for any other event.
	///
	/// Call it immediately before that event is applied, because the event replaces the
	/// counts.
	///
	/// The result has one entry for each category that the event has, in the order of
	/// [`MaterialCategory::ALL`]. A category that the event leaves out is not an empty
	/// one, but a material missing from a category that it does list counts as zero. Only
	/// a category that was complete can be verified.
	#[must_use]
	pub fn reconcile(&self, event: &Value) -> Vec<MaterialReconciliation> {
		if event.get("event").and_then(Value::as_str) != Some("Materials") {
			return Vec::new();
		}
		MaterialCategory::ALL
			.into_iter()
			.filter_map(|category| {
				let snapshot = event.get(category.as_str())?;
				let (status, differences) = self.compare(category, snapshot);
				Some(MaterialReconciliation {
					category,
					status,
					differences,
				})
			})
			.collect()
	}

	fn compare(
		&self,
		category: MaterialCategory,
		snapshot: &Value,
	) -> (ReconciliationStatus, Vec<MaterialDifference>) {
		let Some(reported) = parse_snapshot(snapshot) else {
			return (ReconciliationStatus::InvalidSnapshot, Vec::new());
		};
		let Some(calculated) = self
			.counts
			.get(&category)
			.filter(|counts| self.is_complete(category) == Some(true) && within_limits(counts))
		else {
			return (ReconciliationStatus::Unverifiable, Vec::new());
		};
		let names: BTreeSet<_> = calculated.keys().chain(reported.keys()).collect();
		let differences: Vec<_> = names
			.into_iter()
			.map(|name| MaterialDifference {
				name: name.clone(),
				calculated: calculated.get(name).copied().unwrap_or(0),
				reported: reported.get(name).copied().unwrap_or(0),
			})
			.filter(|difference| difference.calculated != difference.reported)
			.collect();
		let status = if differences.is_empty() {
			ReconciliationStatus::Match
		} else {
			ReconciliationStatus::Mismatch
		};
		(status, differences)
	}
}

fn within_limits(counts: &BTreeMap<String, u64>) -> bool {
	counts.len() <= MAX_ITEMS && counts.keys().all(|name| is_valid_name(name))
}

fn is_valid_name(name: &str) -> bool {
	!name.is_empty() && name.len() <= MAX_NAME_BYTES
}

fn parse_snapshot(value: &Value) -> Option<BTreeMap<String, u64>> {
	let items = value.as_array().filter(|items| items.len() <= MAX_ITEMS)?;
	let mut counts = BTreeMap::new();
	for item in items {
		let name = item
			.get("Name")?
			.as_str()
			.filter(|name| is_valid_name(name))?;
		if counts
			.insert(name.to_ascii_lowercase(), item.get("Count")?.as_u64()?)
			.is_some()
		{
			return None;
		}
	}
	Some(counts)
}
