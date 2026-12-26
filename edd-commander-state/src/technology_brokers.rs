//! The kind of technology broker at stations where the commander unlocked
//! something, from `TechnologyBroker` journal events.
//!
//! The game writes the event, with `BrokerType`, `MarketID` and `ItemsUnlocked`,
//! only when the commander unlocks something. So it says nothing about brokers
//! where nobody unlocked anything, and an unlock is no promise of what the broker
//! offers now.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
#[cfg(test)]
mod tests;

use crate::event::starts_over;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Stations kept. Unlocks happen at few, so this is far more than a journal
	/// has.
	pub stations: usize,
	/// Reports of the kind kept for each station, the newest.
	pub reports: usize,
	/// Unlocked items kept for each station, the newest.
	pub unlocks: usize,
}

pub const LIMITS: Limits = Limits {
	stations: 1_000,
	reports: 16,
	unlocks: 64,
};

/// Items read from one event.
const MAX_EVENT_ITEMS: usize = 32;
/// Longest symbol or name kept.
const MAX_TEXT: usize = 128;

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events without a readable `MarketID` or `timestamp`. They changed nothing.
	pub invalid_events: u64,
	/// Events whose `BrokerType` is neither guardian nor human. Not evidence.
	pub unrecognized_broker_types: u64,
	/// Stations left out because the bound was full.
	pub stations: u64,
	/// Older reports and unlocks that the bounds for a station left out.
	pub older_reports: u64,
	pub older_unlocks: u64,
	/// Items too long or too many in one event.
	pub items: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// The two kinds of technology broker. They offer different catalogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerKind {
	Guardian,
	Human,
}

/// One report of the kind of a broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Broker {
	/// The newest last.
	reports: VecDeque<Report>,
	/// The newest last.
	unlocks: VecDeque<Unlock>,
}

impl Broker {
	/// The reports kept, the newest first.
	pub fn reports(&self) -> impl Iterator<Item = &Report> {
		self.reports.iter().rev()
	}

	/// The unlocks kept, the newest first.
	pub fn unlocks(&self) -> impl Iterator<Item = &Unlock> {
		self.unlocks.iter().rev()
	}
}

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

	/// The brokers with a report, by market ID.
	pub fn brokers(&self) -> impl ExactSizeIterator<Item = (u64, &Broker)> {
		self.brokers
			.iter()
			.map(|(market, broker)| (*market, broker))
	}

	/// Whether a report of a kind may be missing from the records applied so far.
	#[must_use]
	pub fn reports_may_be_missing(&self) -> bool {
		self.missed.is_some() || self.omissions.stations > 0 || self.omissions.older_reports > 0
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}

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
