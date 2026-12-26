//! Raw, manufactured and encoded materials, and how far the counts can be
//! trusted.
use crate::event::{Event, is_rfc3339};
use crate::{CheckpointBounds, Progress};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

mod category;
mod events;
mod evidence;
mod neutral;
mod reconciliation;

pub use category::MaterialCategory;
pub use evidence::{MaterialEventKind, MaterialEvidence};
pub use reconciliation::{MaterialDifference, MaterialReconciliation, ReconciliationStatus};

/// The materials a commander holds, by category.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Materials {
	pub(crate) counts: BTreeMap<MaterialCategory, BTreeMap<String, u64>>,
	pub(crate) complete: BTreeMap<MaterialCategory, bool>,
	pub(crate) observed_at: Option<String>,
	/// No entry where the counts came from an old checkpoint: the origin stays
	/// unknown, and is not taken from the latest event of another category.
	pub(crate) evidence: BTreeMap<MaterialCategory, MaterialEvidence>,
}

impl Materials {
	/// Count by lowercase journal name, for each category reported so far.
	#[must_use]
	pub fn counts(&self) -> &BTreeMap<MaterialCategory, BTreeMap<String, u64>> {
		&self.counts
	}

	/// How many of one material were counted; `None` if it never came up.
	#[must_use]
	pub fn count(&self, category: MaterialCategory, name: &str) -> Option<u64> {
		self.counts.get(&category)?.get(name).copied()
	}

	/// Whether each category's counts cover everything the commander holds.
	#[must_use]
	pub fn completeness(&self) -> &BTreeMap<MaterialCategory, bool> {
		&self.complete
	}

	/// `None` until something says which.
	#[must_use]
	pub fn is_complete(&self, category: MaterialCategory) -> Option<bool> {
		self.complete.get(&category).copied()
	}

	/// The latest event that changed or confirmed a category.
	#[must_use]
	pub fn evidence(&self, category: MaterialCategory) -> Option<&MaterialEvidence> {
		self.evidence.get(&category)
	}

	/// Reported time of the latest event in any category.
	#[must_use]
	pub fn observed_at(&self) -> Option<&str> {
		self.observed_at.as_deref()
	}

	/// The counts may be wrong from here on.
	pub(crate) fn invalidate(&mut self, code: &str, progress: &mut Progress) {
		for category in MaterialCategory::ALL {
			self.complete.insert(category, false);
		}
		progress.warn(code);
	}

	fn change(
		&mut self,
		change: &Change,
		direction: Direction,
		event: &Event<'_>,
		kind: MaterialEventKind,
		progress: &mut Progress,
	) {
		self.complete.entry(change.category).or_insert(false);
		let count = self
			.counts
			.entry(change.category)
			.or_default()
			.entry(change.name.clone());
		let current = match &count {
			std::collections::btree_map::Entry::Occupied(count) => *count.get(),
			std::collections::btree_map::Entry::Vacant(_) => 0,
		};
		let next = match direction {
			Direction::Gained => current.checked_add(change.count),
			Direction::Spent => current.checked_sub(change.count),
		};
		if let Some(next) = next {
			count.insert_entry(next);
		} else {
			self.complete.insert(change.category, false);
			progress.warn("INVENTORY_DELTA_OUT_OF_RANGE");
		}
		self.observe(change.category, event, kind);
	}

	fn observe(&mut self, category: MaterialCategory, event: &Event<'_>, kind: MaterialEventKind) {
		self.evidence.insert(
			category,
			MaterialEvidence {
				observed_at: event
					.timestamp()
					.filter(|time| is_rfc3339(time))
					.map(str::to_owned),
				received_at_unix: event.received_at_unix,
				sequence: event.sequence,
				event_kind: kind,
			},
		);
	}

	pub(crate) fn ensure_within(
		&self,
		bounds: &CheckpointBounds,
		processed_through: u64,
	) -> Result<()> {
		ensure!(
			self.evidence.iter().all(|(category, evidence)| {
				(1..=processed_through).contains(&evidence.sequence)
					&& evidence.observed_at.as_deref().is_none_or(is_rfc3339)
					&& self.counts.contains_key(category)
					&& self.complete.contains_key(category)
			}),
			"checkpoint inventory evidence category/sequence/time is invalid"
		);
		ensure!(
			self.counts.values().all(|counts| {
				counts.len() <= bounds.max_material_items_per_category as usize
					&& counts.keys().all(|name| {
						!name.is_empty() && name.len() <= bounds.max_material_name_bytes as usize
					})
			}),
			"normalized material checkpoint cardinality/name capacity reached; raw replay input retained"
		);
		Ok(())
	}
}

#[derive(Clone, Copy)]
enum Direction {
	Gained,
	Spent,
}

struct Change {
	category: MaterialCategory,
	/// Lowercase.
	name: String,
	count: u64,
}
