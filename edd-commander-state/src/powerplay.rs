//! The commander's Powerplay pledge: the power, the rank, the merits and the time
//! pledged, with the latest gains of merits.
//!
//! The game states the pledge when it starts, with the event `Powerplay`. After that,
//! `PowerplayMerits` and `PowerplayRank` change it. `PowerplayJoin` and `PowerplayDefect`
//! begin a new pledge, whose rank, merits and time are unknown until the game states
//! them. `PowerplayLeave` ends the pledge.
//!
//! # Checking the totals
//!
//! Each time the game states a total of merits, it is compared with the total before plus
//! the gains since. A [`Check`] holds the result. If the two differ, the journal lacks a
//! gain, or the game counted something that it did not write down.
//!
//! The count of the gains starts anew at each stated total. It also starts anew, but
//! without a total before it, when a pledge begins or is first seen, and at a `Powerplay`
//! without a usable total.
//!
//! # Where the merits came from
//!
//! A `PowerplayMerits` does not say what the merits are for, and this module does not
//! guess. A [`Gain`] has the system that the commander was in, which is known from the
//! last arrival.
#[cfg(test)]
mod tests;

use crate::Source;
use crate::event::starts_over;
use crate::fields::{credits, optional_decimal};
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;

/// How much a [`Powerplay`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// The most gains. The oldest is dropped.
	pub gains: usize,
	/// The most checks with a difference. The oldest is dropped.
	pub discrepancies: usize,
	/// The longest name of a power or a system, in bytes. A longer one is unusable.
	pub text: usize,
}

/// The limits of [`Powerplay::default`]: 64 gains, 16 checks with a difference, and 256
/// bytes for a name.
pub const LIMITS: Limits = Limits {
	gains: 64,
	discrepancies: 16,
	text: 256,
};

/// What could not be used or kept since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events of a kind read here that lack something needed, such as the power. They
	/// changed nothing.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// Gains dropped to stay within the limit. The checks have counted them.
	pub gains_dropped: u64,
	/// Checks with a difference that were dropped to stay within the limit.
	pub discrepancies_dropped: u64,
}

/// Whether the commander is pledged to a power, as far as the journal says.
///
/// JSON has it in snake case, such as `not_pledged`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
	/// No event has said it since the last commander reset. The commander may well be
	/// pledged. It also stays like this for one who never was, because no event says so.
	Unknown,
	/// The latest event about it names a power.
	Pledged,
	/// The commander left their power: `PowerplayLeave`. For one who never had a power it
	/// is [`Unknown`](Self::Unknown).
	NotPledged,
}

/// One value, with the event that stated it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Fact<T> {
	/// What was stated.
	pub value: T,
	/// The event that did.
	pub source: Source,
}

/// The current pledge. In its fields, `None` means that the value is not known, not that
/// it is zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pledge {
	/// The name of the power.
	pub power: String,
	/// The latest `Powerplay`, `PowerplayJoin` or `PowerplayDefect` that named the power.
	/// It is a `PowerplayMerits` or `PowerplayRank` if none of these did.
	pub power_source: Source,
	/// The `PowerplayJoin` or `PowerplayDefect` that began the pledge. `None` if the
	/// journal does not have it.
	pub began: Option<Source>,
	/// The rank with this power.
	pub rank: Option<Fact<u64>>,
	/// All merits with this power, as the game last stated them. Also `None` if the
	/// latest event that should state them had no usable total.
	pub merits: Option<Fact<u64>>,
	/// For how many seconds the commander had been pledged when the game wrote the
	/// source. Only a `Powerplay` states it.
	pub time_pledged_seconds: Option<Fact<u64>>,
	/// Fields of the latest `Powerplay` that had an unusable value: `Rank`, `Merits` or
	/// `TimePledged`. A later `PowerplayRank` or `PowerplayMerits` takes its field off
	/// the list.
	pub unreadable_fields: Vec<&'static str>,
}

/// That the commander left a power.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Departure {
	/// The power that they left.
	pub power: String,
	/// The `PowerplayLeave`.
	pub source: Source,
}

/// The system that the commander last arrived in. At least one of name and address is
/// known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
	/// The name of the system. `None` if the event had no usable one.
	pub name: Option<String>,
	/// The game's address of the system. `None` if the event had none. JSON has it as
	/// text.
	#[serde(serialize_with = "optional_decimal")]
	pub system_address: Option<u64>,
	/// The `Location`, `FSDJump` or `CarrierJump`.
	pub source: Source,
}

/// A total of merits that the game stated, compared with the one before and the gains
/// since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
	/// The power that the merits are for. An old check can be of an earlier pledge.
	pub power: String,
	/// The `Powerplay` or `PowerplayMerits` that stated the total.
	pub statement: Source,
	/// The total.
	pub stated: u64,
	/// The total before it, from which the gains are counted. `None` if the count began
	/// without one: see [Checking the totals](self#checking-the-totals).
	pub previous: Option<Fact<u64>>,
	/// How many `PowerplayMerits` there were since the count began, with this one if it is
	/// a gain.
	pub gains: u64,
	/// The sum of those gains. `None` if one of them had no usable amount.
	pub merits_gained: Option<u64>,
	/// `previous` plus `merits_gained`. `None` if one of the two is, or if a record that
	/// could not be used came after `previous`.
	pub expected: Option<u64>,
	/// `stated` minus `expected`. Not 0 means that the two do not agree. `None` if there
	/// is no `expected`.
	pub difference: Option<i64>,
}

/// Merits that the commander got: one `PowerplayMerits`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Gain {
	/// The power that the merits are for.
	pub power: String,
	/// How many merits. `None` if the event had no usable number.
	pub merits_gained: Option<u64>,
	/// All merits with this power after the gain. `None` if the event had no usable
	/// number.
	pub total_merits: Option<u64>,
	/// How far the total is from what was expected: see [`Check::difference`].
	pub difference: Option<i64>,
	/// Where the commander was. `None` if no arrival said it, or if a record that could
	/// not be used came after the last arrival.
	pub system: Option<Place>,
	/// The `PowerplayMerits`.
	pub source: Source,
	/// Which of `MeritsGained` and `TotalMerits` had an unusable value.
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

/// The pledge and the latest gains since the last commander reset.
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
	/// An empty state with other limits than [`LIMITS`].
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

	/// Applies one journal event.
	///
	/// It reads `Powerplay`, `PowerplayJoin`, `PowerplayDefect`, `PowerplayLeave`,
	/// `PowerplayMerits` and `PowerplayRank`, the arrivals `Location`, `FSDJump` and
	/// `CarrierJump`, and a commander reset. Other kinds change nothing, for example
	/// `PowerplayDeliver`.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source::new(kind, event, sequence);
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

	/// Whether the commander is pledged.
	#[must_use]
	pub fn status(&self) -> Status {
		self.status
	}

	/// The current pledge. `None` unless the [`status`](Self::status) is
	/// [`Status::Pledged`].
	#[must_use]
	pub fn pledge(&self) -> Option<&Pledge> {
		self.pledge.as_ref()
	}

	/// How the last pledge ended. `None` unless the [`status`](Self::status) is
	/// [`Status::NotPledged`].
	#[must_use]
	pub fn departure(&self) -> Option<&Departure> {
		self.departure.as_ref()
	}

	/// The latest gains, the newest first. They can be of an earlier pledge.
	pub fn gains(&self) -> impl ExactSizeIterator<Item = &Gain> {
		self.gains.iter()
	}

	/// The check of the latest total, whether it agreed or not.
	#[must_use]
	pub fn last_check(&self) -> Option<&Check> {
		self.last_check.as_ref()
	}

	/// The checks with a [`difference`](Check::difference) that is not 0, the newest
	/// first.
	pub fn discrepancies(&self) -> impl ExactSizeIterator<Item = &Check> {
		self.discrepancies.iter()
	}

	/// The latest event that named the power, or its end.
	#[must_use]
	pub fn settled_by(&self) -> Option<&Source> {
		self.settled.as_ref()
	}

	/// Whether the [`status`](Self::status) or the power may be wrong.
	///
	/// True if no event has said it yet, or a record could not be used since the latest
	/// that did. The next event that names the power settles it.
	#[must_use]
	pub fn pledge_may_be_outdated(&self) -> bool {
		self.outdated(self.settled.as_ref())
	}

	/// Whether the rank may have changed since the event that named it.
	///
	/// A `Powerplay` or `PowerplayRank` event settles it. Also true if the rank of the
	/// current pledge is not known, and as long as
	/// [`pledge_may_be_outdated`](Self::pledge_may_be_outdated) is.
	#[must_use]
	pub fn rank_may_be_outdated(&self) -> bool {
		self.fact_outdated(|pledge| pledge.rank.as_ref())
	}

	/// The same as for the rank, but for the merits. A `Powerplay` or `PowerplayMerits`
	/// with a usable total settles it.
	#[must_use]
	pub fn merits_may_be_outdated(&self) -> bool {
		self.fact_outdated(|pledge| pledge.merits.as_ref())
	}

	/// The same as for the rank, but for the time pledged. Only a `Powerplay` settles it.
	///
	/// It says nothing about the time since then, which [`Pledge::time_pledged_seconds`]
	/// never includes.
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

	/// The limits it was created with.
	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}

	/// What could not be used or kept.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}
