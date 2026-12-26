//! The commander's reputation with minor factions, as the game last reported it.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! An arrival lists the factions of that system with the commander's reputation
//! (`MyReputation`). No event lists every faction, and none reports a change
//! while the commander is elsewhere, so each value is as old as the last arrival
//! in a system with that faction.
use crate::Source;
use crate::event::starts_over;
use crate::fields::label;
use crate::reputation::{reputation, standing};
use serde::Serialize;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;

/// Factions kept. The one reported longest ago is dropped.
pub const MAX_FACTIONS: usize = 20_000;

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Arrivals whose list of factions was malformed, in whole or in part.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// Factions dropped to stay within the bound.
	pub factions_dropped: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Faction {
	pub faction: String,
	/// On the game's scale of -100 to +100.
	pub reputation: f64,
	/// The game's word for that reputation.
	pub standing: &'static str,
	/// The system of the latest report.
	pub star_system: Option<String>,
	/// The first report with this value.
	pub changed: Source,
	/// The latest report.
	pub reported: Source,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FactionReputation {
	limit: usize,
	factions: BTreeMap<String, Faction>,
	missed: bool,
	omissions: Omissions,
}

impl Default for FactionReputation {
	fn default() -> Self {
		Self::with_limit(MAX_FACTIONS)
	}
}

impl FactionReputation {
	#[must_use]
	pub fn with_limit(limit: usize) -> Self {
		Self {
			limit,
			factions: BTreeMap::new(),
			missed: false,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line();
			return;
		};
		match kind {
			"Location" | "FSDJump" | "CarrierJump" => {
				let source = Source::new(kind, event, sequence);
				if self.report(event, &source).is_none() {
					self.omissions.invalid_events += 1;
					self.missed = true;
				}
			}
			// Another commander has another reputation.
			kind if starts_over(kind) => *self = Self::with_limit(self.limit),
			_ => {}
		}
	}

	/// Counts a journal line that holds no readable event. It may have been an
	/// arrival.
	pub fn unreadable_line(&mut self) {
		self.omissions.unreadable_lines += 1;
		self.missed = true;
	}

	/// `None` when a part of the list was unusable. The rest still counts.
	fn report(&mut self, event: &Value, source: &Source) -> Option<()> {
		// Systems without people have no factions.
		let factions = match &event["Factions"] {
			Value::Null => return Some(()),
			factions => factions.as_array()?,
		};
		let star_system = label(event, "StarSystem");
		let mut usable = Some(());
		for faction in factions {
			// Journals before version 3.3 don't state it.
			if faction["MyReputation"].is_null() {
				continue;
			}
			match label(faction, "Name").zip(reputation(&faction["MyReputation"])) {
				Some((name, value)) => self.set(name, value, star_system.clone(), source),
				None => usable = None,
			}
		}
		usable
	}

	#[expect(clippy::float_cmp, reason = "the same report has the same digits")]
	fn set(&mut self, name: String, value: f64, star_system: Option<String>, source: &Source) {
		let changed = match self.factions.get(&name) {
			Some(known) if known.reputation == value => known.changed.clone(),
			Some(_) => source.clone(),
			None => {
				self.make_room();
				source.clone()
			}
		};
		self.factions.insert(
			name.clone(),
			Faction {
				faction: name,
				reputation: value,
				standing: standing(value),
				star_system,
				changed,
				reported: source.clone(),
			},
		);
	}

	fn make_room(&mut self) {
		if self.factions.len() < self.limit {
			return;
		}
		let oldest = self
			.factions
			.values()
			.min_by_key(|faction| faction.reported.evidence.sequence)
			.map(|faction| faction.faction.clone());
		if let Some(oldest) = oldest {
			self.factions.remove(&oldest);
			self.omissions.factions_dropped += 1;
		}
	}

	/// Every faction reported, the latest change first.
	#[must_use]
	pub fn factions(&self) -> Vec<&Faction> {
		let mut factions: Vec<_> = self.factions.values().collect();
		factions.sort_by_key(|faction| Reverse(faction.changed.evidence.sequence));
		factions
	}

	/// Whether an arrival may have been lost since the last commander reset.
	#[must_use]
	pub fn may_miss_reports(&self) -> bool {
		self.missed
	}

	#[must_use]
	pub fn limit(&self) -> usize {
		self.limit
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn arrival(system: &str, factions: &Value) -> Value {
		json!({"event":"FSDJump","timestamp":"2026-01-01T00:00:00Z","StarSystem":system,"Factions":factions})
	}

	fn reduce(limit: usize, events: &[Value]) -> FactionReputation {
		let mut data = FactionReputation::with_limit(limit);
		for (event, sequence) in events.iter().zip(1..) {
			data.apply(event, sequence);
		}
		data
	}

	fn rows(data: &FactionReputation) -> Vec<(&str, f64, &str, u64, u64)> {
		data.factions()
			.iter()
			.map(|row| {
				let sequence = |source: &Source| source.evidence.sequence;
				let (changed, reported) = (sequence(&row.changed), sequence(&row.reported));
				(
					row.faction.as_str(),
					row.reputation,
					row.standing,
					changed,
					reported,
				)
			})
			.collect()
	}

	#[test]
	fn a_report_replaces_the_value_and_keeps_when_it_changed() {
		let data = reduce(
			9,
			&[
				arrival(
					"Alpha",
					&json!([{"Name":"One","MyReputation":10},{"Name":"Two","MyReputation":-62.5}]),
				),
				arrival("Beta", &json!([{"Name":"Two","MyReputation":-62.5}])),
				arrival(
					"Alpha",
					&json!([{"Name":"One","MyReputation":36.0},{"Name":"Old"}]),
				),
				json!({"event":"FSDJump","StarSystem":"Empty"}),
			],
		);
		assert_eq!(
			rows(&data),
			[
				("One", 36.0, "friendly", 3, 3),
				("Two", -62.5, "unfriendly", 1, 2)
			]
		);
		assert_eq!(data.factions()[1].star_system.as_deref(), Some("Beta"));
		assert!(!data.may_miss_reports());
	}

	#[test]
	fn an_unusable_row_is_counted_and_the_others_stay() {
		let list = json!([{"Name":"One","MyReputation":101},{"MyReputation":1},{"Name":"Two","MyReputation":0}]);
		let mut data = reduce(
			9,
			&[
				arrival("Alpha", &list),
				arrival("Alpha", &json!("none")),
				json!(7),
			],
		);
		assert_eq!(rows(&data), [("Two", 0.0, "neutral", 1, 1)]);
		assert_eq!(data.omissions().invalid_events, 2);
		assert_eq!(data.omissions().unreadable_lines, 1);
		assert!(data.may_miss_reports());
		data.apply(&json!({"event":"NewCommander"}), 4);
		assert_eq!(data, FactionReputation::with_limit(9));
	}

	#[test]
	fn the_bound_drops_the_faction_reported_longest_ago() {
		let data = reduce(
			2,
			&[
				arrival("A", &json!([{"Name":"One","MyReputation":1}])),
				arrival("A", &json!([{"Name":"Two","MyReputation":2}])),
				arrival("A", &json!([{"Name":"One","MyReputation":1}])),
				arrival("A", &json!([{"Name":"Three","MyReputation":3}])),
			],
		);
		assert_eq!(
			rows(&data),
			[
				("Three", 3.0, "neutral", 4, 4),
				("One", 1.0, "neutral", 1, 3)
			]
		);
		assert_eq!(data.omissions().factions_dropped, 1);
	}
}
