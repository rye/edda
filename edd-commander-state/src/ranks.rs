//! The commander's ranks, the progress toward each next rank, and the reputation with
//! each superpower.
//!
//! The game states all three when it starts, with the events `Rank`, `Progress` and
//! `Reputation`. Each replaces what an earlier one of its kind said. In between, a
//! `Promotion` changes one rank. Its progress is unknown then until the next `Progress`.
//!
//! The numbers and the names of the ranks are the game's own. If an update of the game
//! adds a rank, it is here with its number, and without a [`name`](Rank::name).
mod names;
#[cfg(test)]
mod tests;

use crate::Source;
use crate::event::starts_over;
use crate::reputation::{reputation, standing};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// How large a statement of ranks can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// The most ranks, or superpowers, in one event, and the most ranks altogether. An
	/// event that goes beyond it is refused as a whole, and counted in
	/// [`Omissions::invalid_events`].
	pub fields: usize,
}

/// The limits of [`Ranks::default`]: 16 ranks. The game has about half as many.
pub const LIMITS: Limits = Limits { fields: 16 };

/// The longest field name that is read.
const MAX_FIELD_NAME: usize = 32;

/// How many records could not be used since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events of a kind read here that are malformed or too long. They changed nothing.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// One rank, such as the one for combat or in the Federal Navy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rank {
	/// Which rank it is: the name of the field in the event, such as `Combat`, `Explore`
	/// or `Federation`.
	pub kind: String,
	/// The game's number of the rank. The lowest is 0. `None` if only a `Progress` has
	/// named this rank since the latest `Rank`.
	pub rank: Option<u64>,
	/// The name of the rank in English, such as `Competent`. `None` if `rank` is `None`,
	/// or if the kind or the number is not in the documentation of the journal.
	pub name: Option<&'static str>,
	/// The `Rank` or `Promotion` that gave the number. `None` if `rank` is.
	pub rank_source: Option<Source>,
	/// How far the commander is on the way to the next rank: 0 to 100. `None` if it is
	/// not known, for example after a promotion and before the next `Progress`.
	pub progress_percent: Option<u64>,
	/// The `Progress` that gave the percentage. `None` if `progress_percent` is.
	pub progress_source: Option<Source>,
}

/// The reputation with one superpower.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reputation {
	/// The name of the field in the event, such as `Empire` or `Alliance`.
	pub superpower: String,
	/// From -100, the worst, to 100.
	pub reputation: f64,
	/// The game's word for that number: `hostile` below -90, `unfriendly` below -35,
	/// `neutral` below 4, `cordial` below 35, `friendly` below 90, and `allied` from 90
	/// on.
	pub standing: &'static str,
}

/// The ranks and reputations since the last commander reset.
#[derive(Clone, Debug, PartialEq)]
pub struct Ranks {
	limits: Limits,
	rows: BTreeMap<String, Rank>,
	reputation: Vec<Reputation>,
	/// The latest complete statement of each kind.
	ranked: Option<Source>,
	progressed: Option<Source>,
	reputed: Option<Source>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Default for Ranks {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl Ranks {
	/// An empty state with other limits than [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			rows: BTreeMap::new(),
			reputation: Vec::new(),
			ranked: None,
			progressed: None,
			reputed: None,
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Kinds other than `Rank`, `Progress`, `Promotion`,
	/// `Reputation` and the two of a commander reset change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source::new(kind, event, sequence);
		let applied = match kind {
			"Rank" => self.state_ranks(event, source()),
			"Progress" => self.state_progress(event, source()),
			"Promotion" => self.promote(event, &source()),
			"Reputation" => self.state_reputation(event, source()),
			// Another commander has other ranks.
			kind if starts_over(kind) => {
				*self = Self::with_limits(self.limits);
				Some(())
			}
			_ => return,
		};
		if applied.is_none() {
			self.omissions.invalid_events += 1;
			self.missed = Some(sequence);
		}
	}

	/// Counts a journal line that holds no readable event. It may have been any of the
	/// events read here.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	/// The fields of a statement: every one but `event` and `timestamp`, each
	/// read by `read`. `None` when one of them is unusable or there are none.
	fn fields<T>(
		&self,
		event: &Value,
		read: impl Fn(&Value) -> Option<T>,
	) -> Option<Vec<(String, T)>> {
		let object: &Map<String, Value> = event.as_object()?;
		let mut fields = Vec::new();
		for (name, value) in object {
			if matches!(name.as_str(), "event" | "timestamp") {
				continue;
			}
			if name.is_empty()
				|| name.len() > MAX_FIELD_NAME
				|| !name.bytes().all(|b| b.is_ascii_alphanumeric())
				|| fields.len() == self.limits.fields
			{
				return None;
			}
			fields.push((name.clone(), read(value)?));
		}
		(!fields.is_empty()).then_some(fields)
	}

	/// Replaces every rank. A progress stays only where the rank is unchanged,
	/// because it is the progress from that rank.
	fn state_ranks(&mut self, event: &Value, source: Source) -> Option<()> {
		let fields = self.fields(event, Value::as_u64)?;
		let mut before = std::mem::take(&mut self.rows);
		for (kind, rank) in fields {
			let mut row = Rank::unknown(&kind);
			if let Some(old) = before.remove(&kind)
				&& old.rank == Some(rank)
			{
				row.progress_percent = old.progress_percent;
				row.progress_source = old.progress_source;
			}
			row.set_rank(rank, &source);
			self.rows.insert(kind, row);
		}
		self.ranked = Some(source);
		Some(())
	}

	/// Replaces every progress and keeps the ranks.
	fn state_progress(&mut self, event: &Value, source: Source) -> Option<()> {
		let fields = self.fields(event, |value| {
			value.as_u64().filter(|percent| *percent <= 100)
		})?;
		let mut progress: BTreeMap<String, u64> = fields.into_iter().collect();
		// Ranks that a statement gave keep a row without progress.
		let ranked = |row: &Rank| row.rank.is_some();
		let kept = self.rows.values().filter(|row| ranked(row)).count();
		let new = progress
			.keys()
			.filter(|kind| !self.rows.get(*kind).is_some_and(ranked))
			.count();
		if kept + new > self.limits.fields {
			return None;
		}
		self.rows.retain(|_, row| ranked(row));
		for row in self.rows.values_mut() {
			row.progress_percent = progress.remove(&row.kind);
			row.progress_source = row.progress_percent.map(|_| source.clone());
		}
		for (kind, percent) in progress {
			let mut row = Rank::unknown(&kind);
			row.progress_percent = Some(percent);
			row.progress_source = Some(source.clone());
			self.rows.insert(kind, row);
		}
		self.progressed = Some(source);
		Some(())
	}

	/// Changes the ranks it names. Their progress is unknown until the next
	/// `Progress`.
	fn promote(&mut self, event: &Value, source: &Source) -> Option<()> {
		let fields = self.fields(event, Value::as_u64)?;
		let new = fields
			.iter()
			.filter(|(kind, _)| !self.rows.contains_key(kind))
			.count();
		if self.rows.len() + new > self.limits.fields {
			return None;
		}
		for (kind, rank) in fields {
			let row = self
				.rows
				.entry(kind.clone())
				.or_insert_with(|| Rank::unknown(&kind));
			row.set_rank(rank, source);
			row.progress_percent = None;
			row.progress_source = None;
		}
		Some(())
	}

	fn state_reputation(&mut self, event: &Value, source: Source) -> Option<()> {
		let fields = self.fields(event, reputation)?;
		self.reputation = fields
			.into_iter()
			.map(|(superpower, reputation)| Reputation {
				superpower,
				reputation,
				standing: standing(reputation),
			})
			.collect();
		self.reputed = Some(source);
		Some(())
	}

	/// The ranks that an event has named, sorted by [`Rank::kind`].
	pub fn ranks(&self) -> impl ExactSizeIterator<Item = &Rank> {
		self.rows.values()
	}

	/// The reputation with each superpower in the latest `Reputation`. Empty before the
	/// first.
	#[must_use]
	pub fn reputation(&self) -> &[Reputation] {
		&self.reputation
	}

	/// The latest usable `Rank`. A [`Rank::rank_source`] can be a later `Promotion`.
	#[must_use]
	pub fn rank_statement(&self) -> Option<&Source> {
		self.ranked.as_ref()
	}

	/// The latest usable `Progress`.
	#[must_use]
	pub fn progress_statement(&self) -> Option<&Source> {
		self.progressed.as_ref()
	}

	/// The latest usable `Reputation`.
	#[must_use]
	pub fn reputation_statement(&self) -> Option<&Source> {
		self.reputed.as_ref()
	}

	/// Whether a rank may be missing or wrong.
	///
	/// True if there was no `Rank` yet, or a record could not be used since the latest
	/// one. A `Promotion` does not settle it, because it says nothing about the other
	/// ranks.
	#[must_use]
	pub fn ranks_may_be_outdated(&self) -> bool {
		self.outdated(self.ranked.as_ref())
	}

	/// The same for the progress, which a `Progress` settles.
	#[must_use]
	pub fn progress_may_be_outdated(&self) -> bool {
		self.outdated(self.progressed.as_ref())
	}

	/// The same for the reputation with superpowers, which a `Reputation` settles.
	///
	/// It says nothing about what the commander did since. No event read here tells of a
	/// change.
	#[must_use]
	pub fn reputation_may_be_outdated(&self) -> bool {
		self.outdated(self.reputed.as_ref())
	}

	fn outdated(&self, statement: Option<&Source>) -> bool {
		statement.is_none_or(|statement| self.missed >= Some(statement.evidence.sequence))
	}

	/// The limits it was created with.
	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}

	/// How many records could not be used.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

impl Rank {
	fn set_rank(&mut self, rank: u64, source: &Source) {
		self.rank = Some(rank);
		self.name = names::name(&self.kind, rank);
		self.rank_source = Some(source.clone());
	}

	fn unknown(kind: &str) -> Self {
		Self {
			kind: kind.to_owned(),
			rank: None,
			name: None,
			rank_source: None,
			progress_percent: None,
			progress_source: None,
		}
	}
}
