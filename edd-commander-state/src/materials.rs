//! Raw, manufactured and encoded materials, and how far the counts can be trusted.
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

/// The engineering materials that a commander holds, by category.
///
/// The game reports all of them at a game start, in the event `Materials`. Later events
/// add and take away: collecting, trading, engineering, synthesis, mission rewards and so
/// on. [`Situation::materials`](crate::Situation::materials) gives the counts that a
/// [`Journal`](crate::Journal) maintains. Which events it understands depends on the
/// [parser version](crate::Progress::parser_version).
///
/// # Completeness
///
/// A category is *complete* if its counts are all that the commander holds, as far as the
/// records read so far say. A `Materials` event with a usable list of a category makes it
/// complete. A category stops being complete if its counts can be wrong, for example:
///
/// - A record could not be read, had an unknown kind or stated a change that can't be
///   used. This applies to all three categories, and leaves a code in
///   [`Progress::warnings`](crate::Progress::warnings).
/// - The journal had a [commander reset](crate#when-another-commander-begins). This too
///   applies to all three categories. The counts are still those from before.
/// - More was spent than was counted. This applies to one category.
/// - The category was changed before any `Materials` event listed it.
///
/// The counts stay as they are then, and later events still change them. The next
/// `Materials` replaces the categories that it lists.
///
/// Microresources such as goods and data for suits are not materials, and neither is
/// cargo.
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
	/// Counts by category and material.
	///
	/// A material goes by the journal's name in lower case, such as `iron`. A category is
	/// missing until an event is about it. A count can be 0.
	#[must_use]
	pub fn counts(&self) -> &BTreeMap<MaterialCategory, BTreeMap<String, u64>> {
		&self.counts
	}

	/// How many of one material are held, by its journal name in lower case.
	///
	/// `None` if the counts do not have it. In a [complete](Self::is_complete) category
	/// that means that the commander holds none. Otherwise it is not known.
	#[must_use]
	pub fn count(&self, category: MaterialCategory, name: &str) -> Option<u64> {
		self.counts.get(&category)?.get(name).copied()
	}

	/// Whether the counts of each category are [complete](Self#completeness). A category
	/// is missing until an event is about it, or a record makes the counts of all three
	/// incomplete.
	#[must_use]
	pub fn completeness(&self) -> &BTreeMap<MaterialCategory, bool> {
		&self.complete
	}

	/// Whether the counts of one category are [complete](Self#completeness). `None` as long
	/// as [`completeness`](Self::completeness) does not have the category.
	#[must_use]
	pub fn is_complete(&self, category: MaterialCategory) -> Option<bool> {
		self.complete.get(&category).copied()
	}

	/// The latest event that was read for a category. `None` if there was none, or if it
	/// is not known because the counts come from an old checkpoint.
	///
	/// A record that could not be read or had an unknown kind does not show here,
	/// although it makes the category incomplete.
	#[must_use]
	pub fn evidence(&self, category: MaterialCategory) -> Option<&MaterialEvidence> {
		self.evidence.get(&category)
	}

	/// The time of the latest event that was read for any category, by the game's clock
	/// and as the journal wrote it.
	///
	/// `None` if there was no such event or it had no time. Use [`Materials::evidence`]
	/// for the age of one category.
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
