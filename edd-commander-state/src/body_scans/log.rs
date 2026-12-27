//! The survey facts of the journal in their order. The index keeps only what a
//! system adds up to, so it can't say what one trip added.
use super::{Class, Revealed};
use crate::fields::label;
use crate::unsold_data::{BodyValueInput, Unvalued};
use chrono::DateTime;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// Species that the game can name. More than that is a mistake.
const MOST_SPECIES: usize = 4096;

/// `again` is true if the commander had done the same before, so that it is worth
/// nothing more.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fact {
	/// `jump` is false for a `Location` or a `CarrierJump`, and if somebody else flew.
	Arrived {
		jump: bool,
	},
	Scan {
		body: u64,
		revealed: Revealed,
		class: Option<Class>,
		was_discovered: Option<bool>,
		was_mapped: Option<bool>,
		was_footfalled: Option<bool>,
		value: Result<BodyValueInput, Unvalued>,
		/// From the arrival star, in light-seconds.
		arrival_ls: Option<f32>,
		arrival_star: bool,
		again: bool,
	},
	Mapped {
		body: u64,
		class: Option<Class>,
		efficient: bool,
		again: bool,
	},
	Discovery {
		bodies: u64,
		others: Option<u64>,
		again: bool,
	},
	/// The commander left the ship or a vehicle on a planet.
	Landed {
		body: u64,
	},
	/// The last of the samples that a species needs.
	Sampled {
		body: u64,
		/// Its place in [`Log::species`].
		species: usize,
		was_logged: Option<bool>,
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
	/// The time since the last fact was not spent in the game.
	GameStarted,
	GameEnded,
}

impl Fact {
	/// Whether it is only for the trail of a trip, and says nothing about a survey.
	pub(super) const fn is_aside(self) -> bool {
		matches!(
			self,
			Self::Landed { .. } | Self::Sampled { .. } | Self::GameStarted | Self::GameEnded
		)
	}
}

/// What the commander's own arrivals said about a system.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Known {
	pub name: Option<String>,
	pub position_ly: Option<[f64; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Species {
	pub symbol: String,
	/// In the game's language.
	pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Entry {
	pub sequence: u64,
	/// The game's time in Unix seconds.
	pub at: Option<i64>,
	/// Zero if the fact names no system.
	pub system: u64,
	pub fact: Fact,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Log {
	most: usize,
	/// By address, for every system of an arrival. At most as many as there are facts.
	places: HashMap<u64, Known>,
	species: Vec<Species>,
	entries: VecDeque<Entry>,
	/// The latest entry that made room for others.
	forgotten_through: Option<u64>,
}

impl Log {
	pub(super) fn new(most: usize) -> Self {
		Self {
			most,
			places: HashMap::new(),
			species: Vec::new(),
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

	/// Keeps the name and the position that an arrival gives.
	pub(super) fn learn(&mut self, event: &Value, system: u64) {
		let axis = |index: usize| event["StarPos"][index].as_f64().filter(|at| at.is_finite());
		let position_ly = match (axis(0), axis(1), axis(2)) {
			(Some(x), Some(y), Some(z)) => Some([x, y, z]),
			_ => None,
		};
		let name = label(event, "StarSystem");
		if self.places.len() < self.most || self.places.contains_key(&system) {
			let known = self.places.entry(system).or_insert(Known {
				name: None,
				position_ly: None,
			});
			known.name = name.or(known.name.take());
			known.position_ly = position_ly.or(known.position_ly);
		}
	}

	pub(super) fn place(&self, system: u64) -> Option<&Known> {
		self.places.get(&system)
	}

	/// The place of a species in the list, which it joins if it is new.
	pub(super) fn species_index(&mut self, event: &Value) -> Option<usize> {
		let symbol = label(event, "Species")?;
		let found = self.species.iter().position(|own| own.symbol == symbol);
		if found.is_some() || self.species.len() >= MOST_SPECIES {
			return found;
		}
		self.species.push(Species {
			symbol,
			name: label(event, "Species_Localised"),
		});
		Some(self.species.len() - 1)
	}

	pub(super) fn species(&self, index: usize) -> Option<&Species> {
		self.species.get(index)
	}

	pub(super) fn entries(&self) -> impl Iterator<Item = &Entry> {
		self.entries.iter()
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
