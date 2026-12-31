//! How far the commander is with each engineer.
//!
//! [`Engineers`] reads this from `EngineerProgress` events. The game writes one with a
//! list at a game start, and one with a single engineer when something changes. If an
//! engineer is missing here, no event that could be used has named them. The commander may
//! know them anyway.
//!
//! What was given to an engineer to unlock them, what they offer and where they are is
//! not part of this.
//!
//! A [commander reset](crate#when-another-commander-begins) clears everything. A
//! `Commander` or `LoadGame` that names somebody else removes all engineers until the
//! game names them again.
use crate::Source;
use crate::event::{Owner, starts_over};
use crate::fields::label;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// The most engineers that are kept: 256. A list with more is refused as a whole, and so
/// is an update that would add one more.
pub const MAX_ENGINEERS: usize = 256;
const UNLOCKED: &str = "Unlocked";

/// What could not be used, since the last [commander
/// reset](crate#when-another-commander-begins).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// `EngineerProgress` events that were malformed or had too long a list. They changed
	/// no engineer.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// The commander's progress with one engineer. `None` is unknown or not stated, never
/// zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Engineer {
	/// The name, as the game writes it. It identifies the engineer here.
	pub name: String,
	/// The game's ID for the engineer.
	pub engineer_id: Option<u64>,
	/// The game's word, such as `Known`, `Invited`, `Acquainted`, `Unlocked` or `Barred`.
	///
	/// An event about a new grade can leave it out. Then an engineer who was `Unlocked`
	/// stays so, and for others it is `None` until the game states it again.
	pub progress: Option<String>,
	/// The grade that this engineer gives access to, once unlocked (`Rank`).
	pub grade: Option<u64>,
	/// The way to the next grade in percent, from 0 to 100 (`RankProgress`).
	pub next_grade_percent: Option<u64>,
	/// The event that this comes from: a list, or a later update.
	pub source: Source,
	/// Game field names whose value was there but unusable. They are `None`.
	pub unreadable_fields: Vec<&'static str>,
}

/// The engineers of one commander, as the events applied so far say.
///
/// [`Commander::engineers`](crate::Commander::engineers) gives the one that a
/// [`Journal`](crate::Journal) maintains.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Engineers {
	owner: Owner,
	rows: BTreeMap<String, Engineer>,
	listed: Option<Source>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Engineers {
	/// Applies one journal event. Other kinds change nothing.
	///
	/// `sequence` is the [number of its record](crate#records-and-their-order). Apply the
	/// events in that order, which is not checked. An `EngineerProgress` that can't be
	/// used is counted in [`Omissions::invalid_events`]. An event without an `event` name
	/// counts as an [unreadable line](Self::unreadable_line).
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		if self.owner.changes_with(kind, event) {
			self.rows.clear();
			self.listed = None;
		}
		match kind {
			"EngineerProgress" => {
				let source = Source::new(kind, event, sequence);
				let applied = if event["Engineers"].is_null() {
					self.update(event, source)
				} else {
					self.list(&event["Engineers"], source)
				};
				if applied.is_none() {
					self.omissions.invalid_events += 1;
					self.missed = Some(sequence);
				}
			}
			// Another commander has other engineers.
			kind if starts_over(kind) => *self = Self::default(),
			_ => {}
		}
	}

	/// Counts a journal line that holds no readable event. It may have been a change, so
	/// [`Engineers::may_be_outdated`] is true until the next full list.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	fn list(&mut self, rows: &Value, source: Source) -> Option<()> {
		let rows = rows.as_array().filter(|rows| rows.len() <= MAX_ENGINEERS)?;
		self.rows = rows
			.iter()
			.map(|row| {
				let engineer = Engineer::read(row, source.clone())?;
				Some((engineer.name.clone(), engineer))
			})
			.collect::<Option<_>>()?;
		self.listed = Some(source);
		Some(())
	}

	fn update(&mut self, event: &Value, source: Source) -> Option<()> {
		let mut engineer = Engineer::read(event, source)?;
		let known = self.rows.get(&engineer.name);
		if known.is_none() && self.rows.len() == MAX_ENGINEERS {
			return None;
		}
		// A new grade comes without the word. It says that nothing else changed
		// only for an engineer who was already unlocked.
		if engineer.progress.is_none() && engineer.unreadable_fields.is_empty() {
			engineer.progress = known
				.and_then(|known| known.progress.clone())
				.filter(|progress| progress == UNLOCKED);
		}
		self.rows.insert(engineer.name.clone(), engineer);
		Some(())
	}

	/// The engineers that the game named, by name: those of the latest full list and of
	/// later updates.
	pub fn engineers(&self) -> impl ExactSizeIterator<Item = &Engineer> {
		self.rows.values()
	}

	/// The latest event with a full list. `None` if there was none for this commander.
	#[must_use]
	pub fn listed(&self) -> Option<&Source> {
		self.listed.as_ref()
	}

	/// Whether an engineer may be missing or further than shown.
	///
	/// That is so if there is no full list, or if something was missed since the latest
	/// one. This is only about the records applied so far. The caller has to know whether
	/// there are later ones.
	#[must_use]
	pub fn may_be_outdated(&self) -> bool {
		self.listed
			.as_ref()
			.is_none_or(|listed| self.missed >= Some(listed.evidence.sequence))
	}

	/// What could not be read or used.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

impl Engineer {
	/// `None` without a usable name.
	fn read(row: &Value, source: Source) -> Option<Self> {
		let mut unreadable_fields = Vec::new();
		let mut whole = |key: &'static str, most: u64| {
			let value = row[key].as_u64().filter(|value| *value <= most);
			if value.is_none() && !row[key].is_null() {
				unreadable_fields.push(key);
			}
			value
		};
		let engineer_id = whole("EngineerID", u64::MAX);
		let grade = whole("Rank", u64::MAX);
		let next_grade_percent = whole("RankProgress", 100);
		let progress = label(row, "Progress");
		if progress.is_none() && !row["Progress"].is_null() {
			unreadable_fields.push("Progress");
		}
		Some(Self {
			name: label(row, "Engineer")?,
			engineer_id,
			progress,
			grade,
			next_grade_percent,
			source,
			unreadable_fields,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn reduce(events: &[Value]) -> Engineers {
		let mut data = Engineers::default();
		for (event, sequence) in events.iter().zip(1..) {
			data.apply(event, sequence);
		}
		data
	}

	fn list(rows: &Value) -> Value {
		json!({"event":"EngineerProgress","timestamp":"2026-01-01T00:00:00Z","Engineers":rows})
	}

	fn row<'a>(data: &'a Engineers, name: &str) -> &'a Engineer {
		data.engineers().find(|row| row.name == name).unwrap()
	}

	#[test]
	fn a_list_replaces_every_engineer_and_an_update_changes_one() {
		let data = reduce(&[
			list(&json!([{"Engineer":"Gone","EngineerID":9,"Progress":"Known"}])),
			list(&json!([
				{"Engineer":"One","EngineerID":1,"Progress":"Unlocked","Rank":3,"RankProgress":97},
				{"Engineer":"Two","EngineerID":2,"Progress":"Invited"},
			])),
			json!({"event":"EngineerProgress","Engineer":"One","EngineerID":1,"Rank":4,"RankProgress":0}),
			json!({"event":"EngineerProgress","Engineer":"Two","EngineerID":2,"Rank":1}),
			json!({"event":"EngineerProgress","Engineer":"Three","EngineerID":3,"Progress":"Known"}),
		]);
		assert_eq!(data.engineers().len(), 3);
		let one = row(&data, "One");
		assert_eq!(one.progress.as_deref(), Some("Unlocked"));
		assert_eq!((one.grade, one.next_grade_percent), (Some(4), Some(0)));
		assert_eq!(one.source.evidence.sequence, 3);
		// The word of the invitation is no longer true, and no event gave a new one.
		let two = row(&data, "Two");
		assert_eq!((two.progress.as_deref(), two.grade), (None, Some(1)));
		let three = row(&data, "Three");
		assert_eq!((three.grade, three.next_grade_percent), (None, None));
		assert_eq!(data.listed().unwrap().evidence.sequence, 2);
		assert!(!data.may_be_outdated());
	}

	#[test]
	fn unusable_values_are_named_and_a_list_with_a_nameless_row_is_refused() {
		let good = list(
			&json!([{"Engineer":"One","Progress":"Unlocked","Rank":"five","RankProgress":101}]),
		);
		let mut data = reduce(&[
			good,
			list(&json!([{"Progress":"Known"}])),
			list(&json!("none")),
		]);
		let one = row(&data, "One");
		assert_eq!((one.grade, one.next_grade_percent), (None, None));
		assert_eq!(one.unreadable_fields, ["Rank", "RankProgress"]);
		assert_eq!(data.omissions().invalid_events, 2);
		assert!(data.may_be_outdated());
		data.apply(&list(&json!([])), 4);
		assert!(!data.may_be_outdated());
		assert_eq!(data.engineers().len(), 0);
		data.apply(&json!({"event":"ClearSavedGame"}), 5);
		assert_eq!(data, Engineers::default());
		assert!(data.may_be_outdated());
	}

	#[test]
	fn another_commander_has_other_engineers() {
		let known = list(&json!([{"Engineer":"One","Progress":"Unlocked"}]));
		for (named, kept) in [
			(json!({"event":"Commander","Name":"Other"}), 0),
			(json!({"event":"LoadGame","Commander":"Other"}), 0),
			(json!({"event":"LoadGame","Commander":"SYNTHETIC"}), 1),
		] {
			let first = json!({"event":"Commander","Name":"Synthetic"});
			let data = reduce(&[first, known.clone(), named.clone()]);
			assert_eq!(data.engineers().len(), kept, "{named}");
			assert_eq!(data.listed().is_some(), kept == 1, "{named}");
			assert_eq!(data.may_be_outdated(), kept == 0, "{named}");
		}
	}
}
