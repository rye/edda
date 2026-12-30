//! Who the commander is, the credits and the game mode when the game last started, and
//! the lifetime totals that the game keeps.
//!
//! When a game starts, the game writes the events `Commander`, `LoadGame` and
//! `Statistics`. All facts here come from them, so each is as old as that start. What the
//! commander earned or spent after it is not added to the credits, because the journal
//! does not state every payment.
//!
//! The player ID that is in some of these events is left out on purpose. The archived
//! journal still has it.
#[cfg(test)]
mod tests;
mod totals;
pub use totals::{Statistics, Total, Totals};

use crate::Source;
use crate::event::starts_over;
use crate::fields::{credits, label};
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;

/// What could not be used or kept since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events of a kind read here that lack something needed. They changed nothing.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// Game starts dropped to stay within [`MAX_STARTS`].
	pub starts_dropped: u64,
}

/// The credits in one `LoadGame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Credits {
	/// How many credits the commander had.
	pub balance: u64,
	/// How many credits they owed the game. `None` if the event did not say, or its value
	/// was unusable.
	pub loan: Option<u64>,
}

/// The most game starts for [`Profile::starts`]. The oldest is dropped.
pub const MAX_STARTS: usize = 10_000;

/// What the game said about money at one start. `None` means that it is not known, not
/// zero.
///
/// A start begins with a `LoadGame`. The next `Statistics` belongs to it. If there was no
/// `LoadGame`, if the start has a `Statistics` already, or if a record that could not be
/// used came in between, the `Statistics` becomes a start of its own without credits. One
/// without a usable wealth adds nothing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GameStart {
	/// How many credits the commander had.
	pub credits: Option<u64>,
	/// How many credits they owed the game. Also `None` if the event did not say.
	pub loan: Option<u64>,
	/// The `LoadGame` that gave `credits` and `loan`.
	pub credits_source: Option<Source>,
	/// What the game counts as all that the commander owns, in credits: `Current_Wealth`.
	pub current_wealth: Option<Total>,
	/// The `Statistics` that gave `current_wealth`.
	pub wealth_source: Option<Source>,
}

/// The latest value of one fact, and the event that stated it.
type Stated<T> = Option<(T, Source)>;

/// The latest facts about the commander, and the game starts before.
///
/// `None` from its methods means that the journal has not said it since the last
/// commander reset or change of name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
	name: Stated<String>,
	credits: Stated<Credits>,
	/// The value is `None` when the last `LoadGame` left it out.
	mode: Stated<Option<String>>,
	/// The optional fields of the last `LoadGame` whose value was unusable.
	unreadable_fields: Vec<&'static str>,
	statistics: Stated<Statistics>,
	/// Oldest first.
	starts: VecDeque<GameStart>,
	/// Those of another name were dropped. This commander may have had some before.
	starts_cleared: bool,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Profile {
	/// Applies one journal event.
	///
	/// It reads `Commander`, `LoadGame`, `Statistics` and a commander reset. Other kinds
	/// change nothing. A `Commander` or `LoadGame` with [another
	/// name](crate#when-another-commander-begins) drops all other facts.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source::new(kind, event, sequence);
		let applied = match kind {
			"Commander" => self.identify(event, source()),
			"LoadGame" => self.load(event, &source()),
			"Statistics" => Statistics::read(event).map(|statistics| {
				self.count_wealth(statistics.current_wealth(), source());
				self.statistics = Some((statistics, source()));
			}),
			kind if starts_over(kind) => {
				*self = Self::default();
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

	fn identify(&mut self, event: &Value, source: Source) -> Option<()> {
		self.set_name(label(event, "Name")?, source);
		Some(())
	}

	fn load(&mut self, event: &Value, source: &Source) -> Option<()> {
		let name = label(event, "Commander")?;
		let balance = credits(&event["Credits"])?;
		let loan = credits(&event["Loan"]);
		let mode = label(event, "GameMode");
		let unusable = |key: &str, known: bool| !known && !event[key].is_null();
		self.set_name(name, source.clone());
		self.credits = Some((Credits { balance, loan }, source.clone()));
		// One unusable optional field leaves the others good.
		self.unreadable_fields = [("Loan", loan.is_some()), ("GameMode", mode.is_some())]
			.into_iter()
			.filter(|&(key, known)| unusable(key, known))
			.map(|(key, _)| key)
			.collect();
		self.mode = Some((mode, source.clone()));
		self.start(GameStart {
			credits: Some(balance),
			loan,
			credits_source: Some(source.clone()),
			current_wealth: None,
			wealth_source: None,
		});
		Some(())
	}

	fn start(&mut self, start: GameStart) {
		if self.starts.len() == MAX_STARTS {
			self.starts.pop_front();
			self.omissions.starts_dropped += 1;
		}
		self.starts.push_back(start);
	}

	/// The wealth belongs to the last `LoadGame`, unless that has one already or
	/// a later `LoadGame` may have been missed.
	fn count_wealth(&mut self, wealth: Option<Total>, source: Source) {
		if wealth.is_none() {
			return;
		}
		let missed = self.missed;
		let open = self.starts.back_mut().filter(|start| {
			let loaded = start.credits_source.as_ref();
			start.wealth_source.is_none()
				&& loaded.is_some_and(|loaded| missed < Some(loaded.evidence.sequence))
		});
		if let Some(start) = open {
			start.current_wealth = wealth;
			start.wealth_source = Some(source);
		} else {
			self.start(GameStart {
				credits: None,
				loan: None,
				credits_source: None,
				current_wealth: wealth,
				wealth_source: Some(source),
			});
		}
	}

	/// Another name can be another commander, so what was known of the last one
	/// is dropped. The same game start states it again.
	fn set_name(&mut self, name: String, source: Source) {
		if self
			.name()
			.is_some_and(|known| !known.eq_ignore_ascii_case(&name))
		{
			self.credits = None;
			self.mode = None;
			self.unreadable_fields.clear();
			self.statistics = None;
			self.starts.clear();
			self.starts_cleared = true;
		}
		self.name = Some((name, source));
	}

	/// What the game calls the commander.
	#[must_use]
	pub fn name(&self) -> Option<&str> {
		self.name.as_ref().map(|(name, _)| name.as_str())
	}

	/// The `Commander` or `LoadGame` that last gave the name.
	#[must_use]
	pub fn name_source(&self) -> Option<&Source> {
		source(&self.name)
	}

	/// The credits when the game last started, and not what the commander has now.
	#[must_use]
	pub fn credits(&self) -> Option<Credits> {
		self.credits.as_ref().map(|(credits, _)| *credits)
	}

	/// The `LoadGame` that gave the credits.
	#[must_use]
	pub fn credits_source(&self) -> Option<&Source> {
		source(&self.credits)
	}

	/// The game's word for the mode of the last start, such as `Open`, `Solo` or `Group`.
	/// Also `None` if the last `LoadGame` had none that is usable.
	#[must_use]
	pub fn game_mode(&self) -> Option<&str> {
		self.mode.as_ref()?.0.as_deref()
	}

	/// The latest `LoadGame`, even if it had no usable mode.
	#[must_use]
	pub fn game_mode_source(&self) -> Option<&Source> {
		source(&self.mode)
	}

	/// Which of `Loan` and `GameMode` had an unusable value in the latest `LoadGame`. The
	/// methods give `None` for them.
	#[must_use]
	pub fn unreadable_fields(&self) -> &[&'static str] {
		&self.unreadable_fields
	}

	/// The lifetime totals of the latest `Statistics`.
	#[must_use]
	pub fn statistics(&self) -> Option<&Statistics> {
		self.statistics.as_ref().map(|(statistics, _)| statistics)
	}

	/// The `Statistics` that gave the lifetime totals.
	#[must_use]
	pub fn statistics_source(&self) -> Option<&Source> {
		source(&self.statistics)
	}

	/// The credits and the wealth at each game start, the latest first. At most
	/// [`MAX_STARTS`].
	pub fn starts(&self) -> impl ExactSizeIterator<Item = &GameStart> {
		self.starts.iter().rev()
	}

	/// Whether a game start of this commander may be missing.
	///
	/// True if a record could not be used since the last commander reset, or if starts
	/// were dropped because of another name. Those dropped for [`MAX_STARTS`] are only in
	/// [`Omissions`].
	#[must_use]
	pub fn may_miss_starts(&self) -> bool {
		self.starts_cleared || self.missed.is_some()
	}

	/// Whether the name may be missing or wrong. True if no event gave it, or a record
	/// could not be used since the latest that did.
	#[must_use]
	pub fn name_may_be_outdated(&self) -> bool {
		self.outdated(self.name_source())
	}

	/// Whether the credits may be missing or not those of the last start. True if there
	/// was no `LoadGame` yet, or if a record could not be used since the latest.
	///
	/// It says nothing about credits earned or spent since.
	#[must_use]
	pub fn credits_may_be_outdated(&self) -> bool {
		self.outdated(self.credits_source())
	}

	/// The same for the lifetime totals: true if there was no `Statistics` yet, or if a
	/// record could not be used since the latest.
	#[must_use]
	pub fn statistics_may_be_outdated(&self) -> bool {
		self.outdated(self.statistics_source())
	}

	fn outdated(&self, statement: Option<&Source>) -> bool {
		statement.is_none_or(|statement| self.missed >= Some(statement.evidence.sequence))
	}

	/// What could not be used or kept.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

#[expect(clippy::ref_option, reason = "it reads a field in place")]
fn source<T>(stated: &Stated<T>) -> Option<&Source> {
	stated.as_ref().map(|(_, source)| source)
}
