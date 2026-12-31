//! The kind of technology broker at stations where the commander unlocked something.
//!
//! There are two [kinds](BrokerKind). The journal event `TechnologyBroker` names the kind
//! and the station, but the game writes it only when the commander unlocks something.
//! [`TechnologyBrokers`] collects these events.
//!
//! So a station that is missing here can have a broker too: the commander just did not
//! unlock anything there. And what was unlocked is no promise of what the broker offers
//! now.
//!
//! A station goes by its market ID, the game's ID for it. All times are the game's.
//!
//! A [commander reset](crate#when-another-commander-begins) clears everything. An event
//! that only names another commander, such as `LoadGame`, does not: this assumes one
//! commander per journal.
#[cfg(test)]
mod tests;

use crate::event::starts_over;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// How much [`TechnologyBrokers`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Stations kept. An unlock at a further one is left out.
	pub stations: usize,
	/// Reports of the kind kept for each station, the newest.
	pub reports: usize,
	/// Unlocked items kept for each station, the newest.
	pub unlocks: usize,
}

/// The limits of [`TechnologyBrokers::default`], which [`Commander`](crate::Commander)
/// uses: 1,000 stations, with 16 reports and 64 unlocked items for each.
pub const LIMITS: Limits = Limits {
	stations: 1_000,
	reports: 16,
	unlocks: 64,
};

/// Items read from one event.
const MAX_EVENT_ITEMS: usize = 32;
/// Longest symbol or name kept.
const MAX_TEXT: usize = 128;

/// What a limit or an unusable record kept out, since the last [commander
/// reset](crate#when-another-commander-begins).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events without a readable `MarketID` or `timestamp`. They changed nothing.
	pub invalid_events: u64,
	/// Events whose `BrokerType` is neither guardian nor human. They changed nothing, and
	/// [`TechnologyBrokers::reports_may_be_missing`] does not consider them.
	pub unrecognized_broker_types: u64,
	/// Events left out because their station did not fit. The same station can count
	/// several times.
	pub stations: u64,
	/// Reports that were dropped because their station had newer ones.
	pub older_reports: u64,
	/// Unlocked items that were dropped because their station had newer ones.
	pub older_unlocks: u64,
	/// Items without a usable name, and those beyond the first 32 in one event.
	pub items: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// The two kinds of technology broker. They offer different catalogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerKind {
	/// A broker for Guardian technology.
	Guardian,
	/// A broker for human technology.
	Human,
}

/// One statement of the journal about the kind of a broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
	/// The kind that the event names.
	pub kind: BrokerKind,
	/// The game's time.
	pub observed_at: DateTime<Utc>,
}

/// An item that the commander unlocked at a broker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unlock {
	/// The symbol, as the journal writes it.
	pub item: String,
	/// The name in the language of the game, if the journal has one.
	pub name: Option<String>,
	/// The game's time.
	pub observed_at: DateTime<Utc>,
}

/// What the journal says of the broker at one station.
///
/// Its reports can disagree about the kind. All of those kept are here, and the caller
/// decides which one to believe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Broker {
	/// The newest last.
	reports: VecDeque<Report>,
	/// The newest last.
	unlocks: VecDeque<Unlock>,
}

impl Broker {
	/// The reports kept, the last one in the journal first.
	pub fn reports(&self) -> impl Iterator<Item = &Report> {
		self.reports.iter().rev()
	}

	/// The unlocked items kept, the last one in the journal first.
	pub fn unlocks(&self) -> impl Iterator<Item = &Unlock> {
		self.unlocks.iter().rev()
	}
}

/// The technology brokers where one commander unlocked something, as the events applied
/// so far say.
///
/// [`Commander::technology_brokers`](crate::Commander::technology_brokers) gives the one
/// that a [`Journal`](crate::Journal) maintains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TechnologyBrokers {
	limits: Limits,
	/// By market ID.
	brokers: BTreeMap<u64, Broker>,
	/// The latest record that may have held a report which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Default for TechnologyBrokers {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl TechnologyBrokers {
	/// Knows nothing yet, and keeps no more than the limits.
	/// [`TechnologyBrokers::default`] uses [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			brokers: BTreeMap::new(),
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	///
	/// `sequence` is the [number of its record](crate#records-and-their-order). Apply the
	/// events in that order, which is not checked. An event that can't be used is counted
	/// in [`Omissions`]. One without an `event` name counts as an [unreadable
	/// line](Self::unreadable_line).
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		match event["event"].as_str() {
			Some("TechnologyBroker") => {
				if self.unlock(event).is_none() {
					self.omissions.invalid_events += 1;
					self.missed = Some(sequence);
				}
			}
			// Another commander, or the same one starting over, unlocked nothing yet.
			Some(kind) if starts_over(kind) => *self = Self::with_limits(self.limits),
			Some(_) => {}
			None => self.unreadable_line(sequence),
		}
	}

	/// Counts a journal line that holds no readable event. It may have been a
	/// report of a broker.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	fn unlock(&mut self, event: &Value) -> Option<()> {
		let market = event["MarketID"].as_u64()?;
		let observed_at: DateTime<Utc> = event["timestamp"].as_str()?.parse().ok()?;
		let kind = match event["BrokerType"].as_str().map(str::to_ascii_lowercase) {
			Some(kind) if kind == "guardian" => BrokerKind::Guardian,
			Some(kind) if kind == "human" => BrokerKind::Human,
			_ => {
				self.omissions.unrecognized_broker_types += 1;
				return Some(());
			}
		};
		if !self.brokers.contains_key(&market) && self.brokers.len() >= self.limits.stations {
			self.omissions.stations += 1;
			return Some(());
		}
		let items: &[Value] = event["ItemsUnlocked"].as_array().map_or(&[], Vec::as_slice);
		let mut unlocks = Vec::new();
		for item in items {
			match text(&item["Name"]) {
				Some(symbol) if unlocks.len() < MAX_EVENT_ITEMS => unlocks.push(Unlock {
					item: symbol,
					name: text(&item["Name_Localised"]),
					observed_at,
				}),
				_ => self.omissions.items += 1,
			}
		}
		let broker = self.brokers.entry(market).or_default();
		broker.reports.push_back(Report { kind, observed_at });
		if broker.reports.len() > self.limits.reports {
			broker.reports.pop_front();
			self.omissions.older_reports += 1;
		}
		for unlock in unlocks {
			broker.unlocks.push_back(unlock);
			if broker.unlocks.len() > self.limits.unlocks {
				broker.unlocks.pop_front();
				self.omissions.older_unlocks += 1;
			}
		}
		Some(())
	}

	/// The stations with a report, by market ID.
	pub fn brokers(&self) -> impl ExactSizeIterator<Item = (u64, &Broker)> {
		self.brokers
			.iter()
			.map(|(market, broker)| (*market, broker))
	}

	/// Whether a report of a kind may be missing from the records applied so far.
	///
	/// That is so after a line that could not be read, after an event without a usable
	/// station or time, and after a station or an older report was dropped. It stays true
	/// until everything is cleared, because nothing repeats a report.
	#[must_use]
	pub fn reports_may_be_missing(&self) -> bool {
		self.missed.is_some() || self.omissions.stations > 0 || self.omissions.older_reports > 0
	}

	/// What was left out or could not be read.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}

	/// The limits that it was made with.
	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}
}

fn text(value: &Value) -> Option<String> {
	value
		.as_str()
		.filter(|text| !text.is_empty() && text.len() <= MAX_TEXT)
		.map(str::to_owned)
}
