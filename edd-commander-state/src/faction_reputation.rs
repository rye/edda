//! The commander's reputation with minor factions, as the game last reported it.
//!
//! When the commander arrives in a system, the event lists the factions there, if any,
//! with the commander's reputation (`MyReputation`). No event lists all factions, and
//! none tells of a change while the commander is elsewhere. So each value is as old as
//! the last arrival in a system with that faction, and a faction that is not here has an
//! unknown reputation, not a neutral one.
use crate::Source;
use crate::event::{Owner, starts_over};
use crate::fields::label;
use crate::reputation::{reputation, standing};
use serde::Serialize;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;

/// The factions that [`FactionReputation::default`] keeps.
///
/// When a further one comes, about a twentieth of them is dropped at once: those that
/// were reported longest ago.
pub const MAX_FACTIONS: usize = 20_000;

/// What could not be used or kept since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Arrivals whose list of factions was malformed, in whole or in part. The usable
	/// rows of it still count.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// Factions dropped to stay within the limit.
	pub factions_dropped: u64,
}

/// The reputation with one minor faction.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Faction {
	/// The name of the faction, which identifies it.
	pub faction: String,
	/// From -100, the worst, to 100.
	pub reputation: f64,
	/// The game's word for that number, the same words as in
	/// [`ranks::Reputation::standing`](crate::ranks::Reputation::standing).
	pub standing: &'static str,
	/// The system of the latest report, which need not be the home of the faction. `None`
	/// if the event did not name it.
	pub star_system: Option<String>,
	/// The first report with this value, since when it has been the same in each report.
	pub changed: Source,
	/// The latest report.
	pub reported: Source,
}

/// The reputation with each minor faction that an arrival has reported.
#[derive(Clone, Debug, PartialEq)]
pub struct FactionReputation {
	limit: usize,
	owner: Owner,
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
	/// An empty state that keeps at most this many factions, instead of [`MAX_FACTIONS`].
	#[must_use]
	pub fn with_limit(limit: usize) -> Self {
		Self {
			limit,
			owner: Owner::default(),
			factions: BTreeMap::new(),
			missed: false,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event.
	///
	/// It reads arrivals: `Location`, `FSDJump` and `CarrierJump`. A commander reset
	/// clears everything. A `Commander` or `LoadGame` with [another
	/// name](crate#when-another-commander-begins) clears the factions.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line();
			return;
		};
		if self.owner.changes_with(kind, event) {
			self.factions.clear();
			// This commander may have been here before the last one.
			self.missed = true;
		}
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

	/// Counts a journal line that holds no readable event. It may have been an arrival.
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
		if self.factions.len() < self.limit || self.factions.is_empty() {
			return;
		}
		let mut reports: Vec<_> = self
			.factions
			.values()
			.map(|faction| faction.reported.evidence.sequence)
			.collect();
		let last = (self.limit / 20).min(reports.len().saturating_sub(1));
		let (older, &mut newest, _) = reports.select_nth_unstable(last);
		// One arrival reports many factions, so some with this sequence can stay.
		let mut ties = last + 1 - older.iter().filter(|report| **report < newest).count();
		self.factions.retain(|_, faction| {
			let report = faction.reported.evidence.sequence;
			let tie = report == newest && ties > 0;
			ties -= usize::from(tie);
			report > newest || (report == newest && !tie)
		});
		self.omissions.factions_dropped += last as u64 + 1;
	}

	/// The factions kept, the one whose reputation changed last first.
	#[must_use]
	pub fn factions(&self) -> Vec<&Faction> {
		let mut factions: Vec<_> = self.factions.values().collect();
		factions.sort_by_key(|faction| Reverse(faction.changed.evidence.sequence));
		factions
	}

	/// Whether a report may be missing, so that a value can be older than it seems.
	///
	/// True since a line could not be read, an arrival was malformed, or another
	/// commander was named. Only a commander reset ends it. Factions that were dropped
	/// for the limit do not count.
	#[must_use]
	pub fn may_miss_reports(&self) -> bool {
		self.missed
	}

	/// The most factions that it keeps.
	#[must_use]
	pub fn limit(&self) -> usize {
		self.limit
	}

	/// What could not be used or kept.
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

	#[test]
	fn a_full_index_drops_a_twentieth_at_once() {
		let mut data = FactionReputation::with_limit(40);
		for sequence in 1..=41 {
			let faction = json!([{"Name":format!("Faction {sequence}"),"MyReputation":1}]);
			data.apply(&arrival("A", &faction), sequence);
		}
		let reported: Vec<_> = rows(&data).iter().map(|row| row.4).collect();
		assert_eq!(reported, (4..=41).rev().collect::<Vec<_>>());
		assert_eq!(data.omissions().factions_dropped, 3);
	}

	#[test]
	fn a_full_index_drops_the_oldest_report_before_those_of_one_arrival() {
		let mut data = FactionReputation::with_limit(40);
		data.apply(&arrival("A", &json!([{"Name":"Z","MyReputation":1}])), 1);
		let names = |from: usize, to: usize| -> Value {
			(from..to)
				.map(|n| json!({"Name":format!("F{n}"),"MyReputation":1}))
				.collect()
		};
		data.apply(&arrival("A", &names(0, 39)), 2);
		data.apply(&arrival("A", &names(39, 40)), 3);
		assert_eq!(data.factions().len(), 38);
		assert!(data.factions().iter().all(|row| row.faction != "Z"));
		assert_eq!(data.omissions().factions_dropped, 3);
	}

	#[test]
	fn another_commander_has_other_reputations() {
		let known = arrival("A", &json!([{"Name":"One","MyReputation":1}]));
		for (named, kept) in [
			(json!({"event":"Commander","Name":"Other"}), 0),
			(json!({"event":"LoadGame","Commander":"Other"}), 0),
			(json!({"event":"Commander","Name":"SYNTHETIC"}), 1),
			(json!({"event":"LoadGame"}), 1),
		] {
			let first = json!({"event":"Commander","Name":"Synthetic"});
			let data = reduce(9, &[first, known.clone(), named.clone()]);
			assert_eq!(data.factions().len(), kept, "{named}");
			assert_eq!(data.may_miss_reports(), kept == 0, "{named}");
		}
	}
}
