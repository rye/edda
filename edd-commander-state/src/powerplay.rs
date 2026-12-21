//! The commander's Powerplay pledge: the power, the rank, the merits and the
//! time pledged, with recent merit gains and how they agree with the totals.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! `Powerplay` at game start states the power, rank, merits and time pledged.
//! `PowerplayMerits` and `PowerplayRank` change them after it.
//! `PowerplayJoin`, `PowerplayDefect` and `PowerplayLeave` start a new pledge,
//! or end one, so the rank, merits and time pledged are unknown until stated.
//!
//! `PowerplayMerits` names no activity. Gains carry the system where the
//! commander was when the journal recorded them, never a guessed activity.
#[cfg(test)]
mod tests;

use crate::owned_ships::Source;
use crate::unsold_data::{credits, evidence, optional_decimal};
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Recent gains kept. The oldest is dropped.
	pub gains: usize,
	/// Disagreeing totals kept. The oldest is dropped.
	pub discrepancies: usize,
	/// Bytes in one text field. A longer text is unreadable.
	pub text: usize,
}

pub const LIMITS: Limits = Limits {
	gains: 64,
	discrepancies: 16,
	text: 256,
};

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events too malformed or too long to use. They changed nothing.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// Gains dropped to stay within the bound. Totals still count them.
	pub gains_dropped: u64,
	/// Discrepancies dropped to stay within the bound.
	pub discrepancies_dropped: u64,
}

/// Whether the commander is pledged, as far as the journal says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
	/// No statement, join, defection or departure since the last reset.
	Unknown,
	Pledged,
	/// `PowerplayLeave`.
	NotPledged,
}

/// One fact with the event that stated it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Fact<T> {
	pub value: T,
	pub source: Source,
}

/// The current pledge. `None` is unknown, never zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pledge {
	pub power: String,
	/// The statement, join or defection that named it, or the merit or rank
	/// event for a power that no captured event named.
	pub power_source: Source,
	/// The `PowerplayJoin` or `PowerplayDefect` that began it, when captured.
	pub began: Option<Source>,
	pub rank: Option<Fact<u64>>,
	/// The total merits with this power.
	pub merits: Option<Fact<u64>>,
	/// Seconds pledged when the `Powerplay` statement was written.
	pub time_pledged_seconds: Option<Fact<u64>>,
	/// Game field names whose value was there but unusable. They are `None`.
	pub unreadable_fields: Vec<&'static str>,
}

/// The power left, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Departure {
	pub power: String,
	pub source: Source,
}

/// A system the commander was in, from `Location`, `FSDJump` or `CarrierJump`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
	pub name: Option<String>,
	#[serde(serialize_with = "optional_decimal")]
	pub system_address: Option<u64>,
	pub source: Source,
}

/// How a stated total compares with the previous total and the gains since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
	/// Identifies historical comparisons even after a defection.
	pub power: String,
	/// The statement checked: `Powerplay` or `PowerplayMerits`.
	pub statement: Source,
	pub stated: u64,
	/// The previous total of the same pledge.
	pub previous: Option<Fact<u64>>,
	/// `PowerplayMerits` events since `previous`, this one included.
	pub gains: u64,
	/// Their sum. `None` when one amount is unknown.
	pub merits_gained: Option<u64>,
	/// `previous` plus `merits_gained`. `None` when it can't be known: no
	/// previous total, an unknown amount, or a record missed since `previous`.
	pub expected: Option<u64>,
	/// `stated` minus `expected`.
	pub difference: Option<i64>,
}

/// One `PowerplayMerits`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Gain {
	pub power: String,
	pub merits_gained: Option<u64>,
	pub total_merits: Option<u64>,
	/// `total_merits` against the previous total. `None` when not checkable.
	pub difference: Option<i64>,
	/// Where the commander was when it was recorded. `None` when unknown, or
	/// when a record was missed since the commander arrived there.
	pub system: Option<Place>,
	pub source: Source,
	pub unreadable_fields: Vec<&'static str>,
}

/// The latest total and the gains since, for the next check.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Tally {
	base: Option<Fact<u64>>,
	gains: u64,
	merits_gained: Option<u64>,
}

impl Tally {
	fn empty() -> Self {
		Self {
			base: None,
			gains: 0,
			merits_gained: Some(0),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Powerplay {
	limits: Limits,
	status: Status,
	pledge: Option<Pledge>,
	departure: Option<Departure>,
	/// The latest event that named the pledge or its end.
	settled: Option<Source>,
	tally: Tally,
	gains: VecDeque<Gain>,
	last_check: Option<Check>,
	discrepancies: VecDeque<Check>,
	place: Option<Place>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Default for Powerplay {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

/// Reads optional fields. An unusable value is `None` and named.
struct Fields<'a> {
	event: &'a Value,
	text: usize,
	unreadable: Vec<&'static str>,
}

impl<'a> Fields<'a> {
	fn new(event: &'a Value, text: usize) -> Self {
		Self {
			event,
			text,
			unreadable: Vec::new(),
		}
	}

	fn read<T>(&mut self, key: &'static str, read: impl Fn(&Value) -> Option<T>) -> Option<T> {
		let value = self.event.get(key).filter(|value| !value.is_null())?;
		let read = read(value);
		if read.is_none() {
			self.unreadable.push(key);
		}
		read
	}

	fn text(&mut self, key: &'static str) -> Option<String> {
		let limit = self.text;
		self.read(key, |value| text(value, limit))
	}

	fn whole(&mut self, key: &'static str) -> Option<u64> {
		self.read(key, credits)
	}
}

/// A non-empty text within the limit.
fn text(value: &Value, limit: usize) -> Option<String> {
	value
		.as_str()
		.filter(|text| text.len() <= limit && !text.trim().is_empty())
		.map(str::to_owned)
}

impl Powerplay {
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			status: Status::Unknown,
			pledge: None,
			departure: None,
			settled: None,
			tally: Tally::empty(),
			gains: VecDeque::new(),
			last_check: None,
			discrepancies: VecDeque::new(),
			place: None,
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source {
			event: kind.to_owned(),
			evidence: evidence(event, sequence),
		};
		let applied = match kind {
			"Powerplay" => self.statement(event, source()),
			"PowerplayJoin" => self.join(event, source()),
			"PowerplayDefect" => self.defect(event, source()),
			"PowerplayLeave" => self.leave(event, source()),
			"PowerplayMerits" => self.merits(event, source()),
			"PowerplayRank" => self.rank(event, source()),
			"Location" | "FSDJump" | "CarrierJump" => {
				self.arrive(event, source());
				Some(())
			}
			// Another commander has another pledge.
			"ClearSavedGame" | "NewCommander" => {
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

	/// Counts a journal line that holds no readable event. It may have been any
	/// of the events read here.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	fn power(&self, event: &Value, key: &str) -> Option<String> {
		text(event.get(key)?, self.limits.text)
	}

	/// A new pledge whose rank, merits and time are unknown.
	fn begin(&mut self, power: String, source: &Source, began: Option<Source>) {
		self.status = Status::Pledged;
		self.departure = None;
		self.tally = Tally::empty();
		self.pledge = Some(Pledge {
			power,
			power_source: source.clone(),
			began,
			rank: None,
			merits: None,
			time_pledged_seconds: None,
			unreadable_fields: Vec::new(),
		});
	}

	/// The pledge to `power`. A merit or rank event that names another power
	/// shows that the pledge changed without a captured join or defection.
	fn pledged_to(&mut self, power: String, source: &Source) -> &mut Pledge {
		if self
			.pledge
			.as_ref()
			.is_none_or(|pledge| pledge.power != power)
		{
			self.begin(power, source, None);
		}
		self.settled = Some(source.clone());
		self.pledge.as_mut().expect("begun above")
	}

	fn statement(&mut self, event: &Value, source: Source) -> Option<()> {
		let power = self.power(event, "Power")?;
		let mut fields = Fields::new(event, self.limits.text);
		let rank = fields.whole("Rank");
		let merits = fields.whole("Merits");
		let time = fields.whole("TimePledged");
		let unreadable = fields.unreadable;
		self.pledged_to(power, &source);
		if let Some(merits) = merits {
			self.check(merits, &source);
		} else {
			self.tally = Tally::empty();
		}
		let fact = |value: Option<u64>| {
			value.map(|value| Fact {
				value,
				source: source.clone(),
			})
		};
		let pledge = self.pledge.as_mut().expect("pledged above");
		pledge.power_source = source.clone();
		pledge.rank = fact(rank);
		pledge.merits = fact(merits);
		pledge.time_pledged_seconds = fact(time);
		pledge.unreadable_fields = unreadable;
		self.settled = Some(source);
		Some(())
	}

	fn join(&mut self, event: &Value, source: Source) -> Option<()> {
		let power = self.power(event, "Power")?;
		self.begin(power, &source, Some(source.clone()));
		self.settled = Some(source);
		Some(())
	}

	fn defect(&mut self, event: &Value, source: Source) -> Option<()> {
		let power = self.power(event, "ToPower")?;
		self.begin(power, &source, Some(source.clone()));
		self.settled = Some(source);
		Some(())
	}

	fn leave(&mut self, event: &Value, source: Source) -> Option<()> {
		let power = self.power(event, "Power")?;
		self.status = Status::NotPledged;
		self.pledge = None;
		self.tally = Tally::empty();
		self.departure = Some(Departure {
			power,
			source: source.clone(),
		});
		self.settled = Some(source);
		Some(())
	}

	fn rank(&mut self, event: &Value, source: Source) -> Option<()> {
		let power = self.power(event, "Power")?;
		let rank = credits(event.get("Rank")?)?;
		let pledge = self.pledged_to(power, &source);
		pledge.unreadable_fields.retain(|field| *field != "Rank");
		pledge.rank = Some(Fact {
			value: rank,
			source,
		});
		Some(())
	}

	fn merits(&mut self, event: &Value, source: Source) -> Option<()> {
		let power = self.power(event, "Power")?;
		let mut fields = Fields::new(event, self.limits.text);
		let gained = fields.whole("MeritsGained");
		let total = fields.whole("TotalMerits");
		if gained.is_none() && total.is_none() {
			return None;
		}
		let unreadable = fields.unreadable;
		self.pledged_to(power.clone(), &source);
		self.tally.gains += 1;
		self.tally.merits_gained = self
			.tally
			.merits_gained
			.zip(gained)
			.and_then(|(sum, gained)| sum.checked_add(gained));
		let difference = match total {
			Some(total) => self.check(total, &source).difference,
			None => None,
		};
		let pledge = self.pledge.as_mut().expect("pledged above");
		pledge.unreadable_fields.retain(|field| *field != "Merits");
		pledge.merits = total.map(|value| Fact {
			value,
			source: source.clone(),
		});
		let system = self
			.place
			.clone()
			.filter(|place| self.missed < Some(place.source.evidence.sequence));
		self.gains.push_front(Gain {
			power,
			merits_gained: gained,
			total_merits: total,
			difference,
			system,
			source,
			unreadable_fields: unreadable,
		});
		if self.gains.len() > self.limits.gains {
			self.gains.pop_back();
			self.omissions.gains_dropped += 1;
		}
		Some(())
	}

	/// Compares a stated total with the previous one and the gains since, then
	/// starts the next tally from it.
	fn check(&mut self, stated: u64, source: &Source) -> Check {
		let tally = std::mem::replace(&mut self.tally, Tally::empty());
		let missed = tally
			.base
			.as_ref()
			.is_some_and(|base| self.missed >= Some(base.source.evidence.sequence));
		let expected = tally
			.base
			.as_ref()
			.zip(tally.merits_gained)
			.filter(|_| !missed)
			.and_then(|(base, gained)| base.value.checked_add(gained));
		let difference = expected.and_then(|expected| {
			let stated = i128::from(stated) - i128::from(expected);
			i64::try_from(stated).ok()
		});
		let check = Check {
			power: self
				.pledge
				.as_ref()
				.expect("a total names a power")
				.power
				.clone(),
			statement: source.clone(),
			stated,
			previous: tally.base,
			gains: tally.gains,
			merits_gained: tally.merits_gained,
			expected,
			difference,
		};
		self.tally.base = Some(Fact {
			value: stated,
			source: source.clone(),
		});
		if difference.is_some_and(|difference| difference != 0) {
			self.discrepancies.push_front(check.clone());
			if self.discrepancies.len() > self.limits.discrepancies {
				self.discrepancies.pop_back();
				self.omissions.discrepancies_dropped += 1;
			}
		}
		self.last_check = Some(check.clone());
		check
	}

	fn arrive(&mut self, event: &Value, source: Source) {
		let mut fields = Fields::new(event, self.limits.text);
		let name = fields.text("StarSystem");
		let system_address = fields.read("SystemAddress", Value::as_u64);
		self.place = (name.is_some() || system_address.is_some()).then_some(Place {
			name,
			system_address,
			source,
		});
	}

	#[must_use]
	pub fn status(&self) -> Status {
		self.status
	}

	#[must_use]
	pub fn pledge(&self) -> Option<&Pledge> {
		self.pledge.as_ref()
	}

	#[must_use]
	pub fn departure(&self) -> Option<&Departure> {
		self.departure.as_ref()
	}

	/// Recent gains, the latest first.
	pub fn gains(&self) -> impl ExactSizeIterator<Item = &Gain> {
		self.gains.iter()
	}

	/// The check of the latest stated total.
	#[must_use]
	pub fn last_check(&self) -> Option<&Check> {
		self.last_check.as_ref()
	}

	/// Stated totals that disagreed with the gains before them, the latest
	/// first.
	pub fn discrepancies(&self) -> impl ExactSizeIterator<Item = &Check> {
		self.discrepancies.iter()
	}

	/// The latest event that named the pledge or its end.
	#[must_use]
	pub fn settled_by(&self) -> Option<&Source> {
		self.settled.as_ref()
	}

	/// Whether the pledge may be missing or wrong: nothing stated it, or a
	/// record was missed since.
	#[must_use]
	pub fn pledge_may_be_outdated(&self) -> bool {
		self.outdated(self.settled.as_ref())
	}

	/// The same for the rank, settled by `Powerplay` or `PowerplayRank`.
	#[must_use]
	pub fn rank_may_be_outdated(&self) -> bool {
		self.fact_outdated(|pledge| pledge.rank.as_ref())
	}

	/// The same for the merits, settled by `Powerplay` or `PowerplayMerits`.
	#[must_use]
	pub fn merits_may_be_outdated(&self) -> bool {
		self.fact_outdated(|pledge| pledge.merits.as_ref())
	}

	/// A rank or merit update does not restate how long the pledge has lasted.
	#[must_use]
	pub fn time_pledged_may_be_outdated(&self) -> bool {
		self.fact_outdated(|pledge| pledge.time_pledged_seconds.as_ref())
	}

	fn fact_outdated(&self, fact: impl Fn(&Pledge) -> Option<&Fact<u64>>) -> bool {
		match (&self.pledge, self.status) {
			(Some(pledge), Status::Pledged) => {
				self.outdated(fact(pledge).map(|fact| &fact.source))
					|| self.pledge_may_be_outdated()
			}
			_ => self.pledge_may_be_outdated(),
		}
	}

	fn outdated(&self, statement: Option<&Source>) -> bool {
		statement.is_none_or(|statement| self.missed >= Some(statement.evidence.sequence))
	}

	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}
