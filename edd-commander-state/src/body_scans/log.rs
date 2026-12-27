//! The survey facts of the journal in their order. The index keeps only what a
//! system adds up to, so it can't say what one trip added.
use super::{Class, Revealed};
use chrono::DateTime;
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fact {
	/// `jump` is false for a `Location` or a `CarrierJump`.
	Arrived {
		jump: bool,
	},
	Scan {
		body: u64,
		revealed: Revealed,
		class: Option<Class>,
		was_discovered: Option<bool>,
		was_mapped: Option<bool>,
	},
	Mapped {
		body: u64,
		class: Option<Class>,
	},
	Discovery {
		bodies: u64,
		others: Option<u64>,
	},
	AllFound(u64),
	NavBeacon(u64),
	/// An event of the named system was too malformed to use.
	Lost,
	/// The same, and it named no system. It was probably of the current one.
	LostHere,
	/// The commander arrived somewhere, but the event doesn't say where.
	LostArrival,
	/// A line that could not be read. It may have been any of these.
	LostLine,
	/// `ClearSavedGame` or `NewCommander`.
	Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
	pub sequence: u64,
	/// The game's time in Unix seconds.
	pub at: Option<i64>,
	/// Zero if the fact names no system.
	pub system: u64,
	pub fact: Fact,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Log {
	most: usize,
	entries: VecDeque<Entry>,
	/// The latest entry that made room for others.
	forgotten_through: Option<u64>,
}

impl Log {
	pub(super) const fn new(most: usize) -> Self {
		Self {
			most,
			entries: VecDeque::new(),
			forgotten_through: None,
		}
	}

	pub(super) fn add(&mut self, event: &Value, sequence: u64, system: u64, fact: Fact) {
		while self.entries.len() >= self.most {
			let Some(oldest) = self.entries.pop_front() else {
				self.forgotten_through = Some(sequence);
				return;
			};
			self.forgotten_through = Some(oldest.sequence);
		}
		let at = event["timestamp"]
			.as_str()
			.and_then(|time| DateTime::parse_from_rfc3339(time).ok())
			.map(|time| time.timestamp());
		self.entries.push_back(Entry {
			sequence,
			at,
			system,
			fact,
		});
	}

	/// The entries up to this record, and the ones after it.
	pub(super) fn split(
		&self,
		sequence: u64,
	) -> (
		impl DoubleEndedIterator<Item = &Entry>,
		impl Iterator<Item = &Entry>,
	) {
		let split = self
			.entries
			.partition_point(|entry| entry.sequence <= sequence);
		(self.entries.range(..split), self.entries.range(split..))
	}

	/// Whether entries after this record were dropped.
	pub(super) fn forgot_after(&self, sequence: u64) -> bool {
		self.forgotten_through
			.is_some_and(|forgotten| forgotten > sequence)
	}
}
