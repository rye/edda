//! What is in the ship's hold, and what the commander paid for it.
//!
//! No event states a cost of the cargo aboard. It is the sum of the purchases
//! since the hold was last empty, at the average price of what is left.
use super::cargo_events::{Added, Change, Listed, Statement, Taken};
use crate::{Evidence, Source};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Costs are kept in millionths of a credit, so that many partial sales don't
/// add up to a wrong credit.
const MICRO: u128 = 1_000_000;

/// The game writes the change and the new count of the hold together, in no
/// documented order.
const SAME_CHANGE: TimeDelta = TimeDelta::seconds(5);

/// Missions whose progress came through a depot, which tells what was handed in.
const DEPOT_MISSIONS: usize = 256;

/// Whether cargo is legal, stolen or for a mission. The game keeps these apart for one
/// commodity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stack {
	/// Neither stolen nor for a mission.
	Legal,
	/// The game marks it as stolen.
	Stolen,
	/// It belongs to a mission.
	Mission,
}

impl Stack {
	const ALL: [Self; 3] = [Self::Legal, Self::Stolen, Self::Mission];
}

/// How cargo without a purchase price came aboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
	/// Refined from mining.
	Mined,
	/// Scooped or picked up, also when the commander had jettisoned it.
	Collected,
	/// Given for a mission, as its cargo or its reward.
	Mission,
	/// Moved from a fleet carrier or an SRV.
	Transferred,
	/// Collected as goods of a Powerplay power.
	Powerplay,
	/// No event says more. For example, it was aboard before the first record, or a part
	/// of it left and which part is not known.
	Unknown,
}

/// Why the cargo or its cost can differ from what is listed.
///
/// A `Cargo` event that lists the whole hold or says that it is empty ends all of these.
/// So do the loss of the ship and a [commander
/// reset](crate#when-another-commander-begins). A full list does not bring back a cost
/// that a missed purchase made unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CargoDoubt {
	/// Cargo from before the first record is unknown.
	StartUnknown,
	/// A line could not be read. It may have been any event.
	UnreadableLine,
	/// A cargo event had a part that could not be used.
	MalformedEvent,
	/// A commodity did not fit the limit and is not listed.
	LimitReached,
	/// More left the hold than was known to be in it.
	MoreThanKnown,
	/// The game counted fewer units than are listed.
	FewerAboard,
	/// A sale stated another average price than the known purchases give.
	PriceDisagrees,
	/// A death may have cost the cargo, which is still listed.
	UncertainDeath,
}

impl CargoDoubt {
	/// Whether a full list of the hold leaves the costs unknown. It settles what
	/// is aboard, and not at which price a missed purchase was.
	fn is_about_cost(self) -> bool {
		!matches!(self, Self::UncertainDeath | Self::FewerAboard)
	}
}

/// The units of one commodity in one stack.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Lot {
	name: Option<String>,
	/// `None` when an event doesn't say how many came or went.
	units: Option<u64>,
	/// The part of the cost that is known, in millionths. `None` when nothing is.
	paid: Option<u128>,
	/// `paid` was divided and lost a part of a millionth.
	estimated: bool,
	/// Not empty when units without a known price are among them.
	unpriced: BTreeSet<Origin>,
	first_added: Evidence,
	latest_added: Evidence,
}

impl Lot {
	fn cost(&self) -> Option<u128> {
		self.paid
			.filter(|_| self.units.is_some() && self.unpriced.is_empty())
	}

	/// Whether the known cost is no whole number of credits.
	fn is_estimated(&self) -> bool {
		self.paid
			.is_some_and(|paid| self.estimated || !paid.is_multiple_of(MICRO))
	}

	/// Takes a part of the units out, at the average price. When some units have
	/// no price, which ones left is unknown.
	fn take(&mut self, taken: u64) {
		let left = self.units.and_then(|units| units.checked_sub(taken));
		let rest = self
			.cost()
			.zip(self.units)
			.zip(left)
			.and_then(|((paid, units), left)| {
				let share = paid.checked_mul(u128::from(left))?;
				Some((share / u128::from(units), share % u128::from(units) != 0))
			});
		if let Some((paid, uneven)) = rest {
			self.paid = Some(paid);
			self.estimated |= uneven;
		} else {
			self.forget_cost();
		}
		self.units = left;
	}

	/// An unknown part of the units may be gone.
	fn lose_track(&mut self) {
		self.units = None;
		self.forget_cost();
	}

	/// Whether an average price that the game stated can't be the one of these
	/// units. It is a whole number, so it can be off by one.
	fn disagrees_with(&self, price: u64) -> bool {
		let Some((paid, units)) = self.cost().zip(self.units) else {
			return false;
		};
		let units = u128::from(units);
		(u128::from(price) * units)
			.checked_mul(MICRO)
			.is_none_or(|stated| stated.abs_diff(paid) > units * MICRO)
	}

	/// The price of what is left is not known any more.
	fn forget_cost(&mut self) {
		self.paid = None;
		self.estimated = false;
		if self.unpriced.is_empty() {
			self.unpriced.insert(Origin::Unknown);
		}
	}
}

/// How many units the last `Cargo` event counted in the ship's hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Counted {
	/// The units, limpets included. So this can be higher than what is listed.
	pub units: u64,
	/// The `Cargo` record. In JSON its fields stand beside `units`.
	#[serde(flatten)]
	pub evidence: Evidence,
	#[serde(skip)]
	time: Option<DateTime<Utc>>,
	/// The hold changed after it.
	#[serde(skip)]
	outdated: bool,
}

/// One commodity in the hold, of one [`Stack`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CargoRow<'a> {
	/// The game's symbol in lower case, without spaces and signs, such as `steel`.
	pub commodity: &'a str,
	/// The name for display, in the language of the game. `None` if no event had one.
	pub commodity_name: Option<&'a str>,
	/// Whether it is legal, stolen or for a mission.
	pub stack: Stack,
	/// How many units are aboard, as far as the events say. `None` when no event says how
	/// many are left.
	///
	/// It is stated even when [`CargoTotals::doubts`] are listed.
	pub units: Option<u64>,
	/// What was paid for these units, in credits. `None` when a part of it is unknown, or
	/// when there is any reason to doubt the cargo.
	pub cost: Option<u64>,
	/// The part of the cost that is known, in credits. `None` when nothing is.
	pub known_cost: Option<u64>,
	/// `cost` divided by `units`, to the nearest credit. `None` when `cost` is.
	pub average_price: Option<u64>,
	/// Whether the known cost was rounded, after a part of the units left.
	pub cost_is_estimated: bool,
	/// How units without a known price came aboard. Empty if every unit has one.
	pub unpriced: &'a BTreeSet<Origin>,
	/// The record that first had this commodity aboard, since it was last gone.
	pub first_added: &'a Evidence,
	/// The latest record that brought some of it aboard, or that first listed it.
	pub latest_added: &'a Evidence,
}

/// The cargo in the hold together. See
/// [`Trades::cargo_totals`](super::Trades::cargo_totals).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CargoTotals {
	/// Rows, so a commodity that is both legal and stolen counts twice.
	pub rows: usize,
	/// The units aboard without limpets. `None` when a part is unknown or in doubt.
	pub units: Option<u64>,
	/// What was paid for them, in credits. `None` when a part is unknown or in doubt.
	pub cost: Option<u64>,
	/// The part of the cost that is known, in credits. `None` when nothing is.
	pub known_cost: Option<u64>,
	/// Whether a row has [`CargoRow::cost_is_estimated`].
	pub cost_is_estimated: bool,
	/// Rows with units that have no known price. Doubts do not count here.
	pub rows_with_unknown_cost: usize,
	/// The last event after which everything in the hold was known: a full `Cargo` list or
	/// one that says that the hold is empty, the loss of the ship, or a commander reset.
	/// `None` if there was none.
	pub settled_by: Option<Source>,
	/// The last count of the hold. `None` if there was none since the ship was last lost
	/// or everything was last cleared.
	pub latest_count: Option<Counted>,
	/// Why the cargo or its cost can differ from this. Empty when there is no known
	/// reason.
	///
	/// Later records that wait to be read are not a reason here, because the caller knows
	/// of them. JSON leaves this field out.
	#[serde(skip)]
	pub doubts: Vec<CargoDoubt>,
}

type Key = (String, Stack);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hold {
	max_rows: usize,
	lots: BTreeMap<Key, Lot>,
	doubts: BTreeSet<CargoDoubt>,
	settled_by: Option<Source>,
	counted: Option<Counted>,
	depot_missions: BTreeSet<u64>,
}

impl Hold {
	/// Nothing is known of what is aboard.
	pub(super) fn unknown(max_rows: usize) -> Self {
		Self {
			max_rows,
			lots: BTreeMap::new(),
			doubts: BTreeSet::from([CargoDoubt::StartUnknown]),
			settled_by: None,
			counted: None,
			depot_missions: BTreeSet::new(),
		}
	}

	/// Nothing is aboard after this event.
	pub(super) fn empty(&mut self, by: Source) {
		self.lots.clear();
		self.doubts.clear();
		self.settled_by = Some(by);
		self.counted = None;
	}

	pub(super) fn doubt(&mut self, doubt: CargoDoubt) {
		self.doubts.insert(doubt);
	}

	/// Applies one `Cargo`, and returns whether it could be used. The game writes
	/// the whole hold at a game start and only the count of units after that.
	pub(super) fn state(
		&mut self,
		statement: Option<Statement>,
		source: Source,
		time: Option<DateTime<Utc>>,
	) -> bool {
		let Some(statement) = statement else {
			self.doubt(CargoDoubt::MalformedEvent);
			return false;
		};
		let (units, listed) = match statement {
			Statement::Nothing => return true,
			Statement::Count(units) => (units, None),
			Statement::List { units, listed } => (units, Some(listed)),
		};
		let evidence = source.evidence.clone();
		if units == 0 {
			self.empty(source);
		} else if let Some(listed) = listed {
			self.list(listed, source);
		}
		self.counted = Some(Counted {
			units,
			evidence,
			time,
			outdated: false,
		});
		true
	}

	/// Replaces what is aboard. The cost of a commodity is kept only when nothing
	/// about it can have been missed.
	fn list(&mut self, listed: BTreeMap<Key, Listed>, source: Source) {
		let cost_in_doubt = self.doubts.iter().any(|doubt| doubt.is_about_cost());
		let mut before = std::mem::take(&mut self.lots);
		let evidence = source.evidence.clone();
		self.doubts.clear();
		self.settled_by = Some(source);
		for (key, Listed { name, units }) in listed {
			let mut lot = before.remove(&key).unwrap_or_else(|| Lot {
				name: None,
				units: None,
				paid: None,
				estimated: false,
				unpriced: BTreeSet::new(),
				first_added: evidence.clone(),
				latest_added: evidence.clone(),
			});
			if cost_in_doubt || lot.units != Some(units) {
				lot.forget_cost();
			}
			lot.units = Some(units);
			lot.name = name.or(lot.name);
			if self.lots.len() < self.max_rows {
				self.lots.insert(key, lot);
			} else {
				self.doubt(CargoDoubt::LimitReached);
			}
		}
	}

	/// Applies what one event brought aboard or took away.
	pub(super) fn change(
		&mut self,
		changes: Vec<Change>,
		evidence: &Evidence,
		time: Option<DateTime<Utc>>,
	) {
		if changes.is_empty() {
			return;
		}
		// The count can be written just before the change that explains it.
		let explains_count = self
			.counted
			.as_ref()
			.and_then(|counted| counted.time)
			.zip(time)
			.is_some_and(|(counted, time)| (time - counted).abs() <= SAME_CHANGE);
		if self.fewer_aboard() && !explains_count {
			self.doubt(CargoDoubt::FewerAboard);
		}
		for change in changes {
			match change {
				Change::Add(added) => self.add(added, evidence),
				Change::HandIn(mission, _) if self.depot_missions.remove(&mission) => {
					// The depot has taken its cargo already.
					continue;
				}
				Change::Take(taken) | Change::HandIn(_, taken) => {
					if self.is_counted_empty() && explains_count {
						continue;
					}
					self.take(&taken);
				}
				Change::MayAdd { commodity, name } => self.add(
					Added {
						commodity,
						name,
						stack: Stack::Mission,
						units: None,
						cost: Err(Origin::Mission),
					},
					evidence,
				),
				Change::MayTake(commodity) => {
					for stack in Stack::ALL {
						if let Some(lot) = self.lots.get_mut(&(commodity.clone(), stack)) {
							lot.lose_track();
						}
					}
				}
				Change::Depot(mission) => {
					self.depot_missions.insert(mission);
					if self.depot_missions.len() > DEPOT_MISSIONS {
						// IDs grow, so this is the oldest mission.
						self.depot_missions.pop_first();
					}
					continue;
				}
			}
			if let Some(counted) = &mut self.counted {
				counted.outdated = true;
			}
		}
	}

	fn add(&mut self, added: Added, evidence: &Evidence) {
		let key = (added.commodity, added.stack);
		if !self.lots.contains_key(&key) && self.lots.len() >= self.max_rows {
			self.doubt(CargoDoubt::LimitReached);
			return;
		}
		let lot = self.lots.entry(key).or_insert_with(|| Lot {
			name: None,
			units: Some(0),
			paid: None,
			estimated: false,
			unpriced: BTreeSet::new(),
			first_added: evidence.clone(),
			latest_added: evidence.clone(),
		});
		lot.name = added.name.or(lot.name.take());
		lot.units = lot
			.units
			.zip(added.units)
			.and_then(|(before, more)| before.checked_add(more));
		lot.latest_added = evidence.clone();
		match added.cost {
			Ok(credits) => {
				lot.paid = lot
					.paid
					.unwrap_or(0)
					.checked_add(u128::from(credits) * MICRO);
			}
			Err(origin) => {
				lot.unpriced.insert(origin);
			}
		}
	}

	/// Takes units away. When they can have come from several stacks, what is
	/// left of each is unknown.
	fn take(&mut self, taken: &Taken) {
		let held: Vec<Key> = taken
			.stacks
			.iter()
			.map(|stack| (taken.commodity.clone(), *stack))
			.filter(|key| self.lots.contains_key(key))
			.collect();
		let [key] = held.as_slice() else {
			for key in &held {
				if let Some(lot) = self.lots.get_mut(key) {
					lot.lose_track();
				}
			}
			if held.is_empty() {
				self.doubt(CargoDoubt::MoreThanKnown);
			}
			return;
		};
		let Some(lot) = self.lots.get_mut(key) else {
			return;
		};
		let disagrees = taken
			.average_price
			.is_some_and(|price| lot.disagrees_with(price));
		if lot.units.is_some_and(|units| units <= taken.units) {
			let short = lot.units != Some(taken.units);
			self.lots.remove(key);
			if short {
				self.doubt(CargoDoubt::MoreThanKnown);
			}
		} else {
			lot.take(taken.units);
		}
		if disagrees {
			self.doubt(CargoDoubt::PriceDisagrees);
		}
	}

	/// Whether the last count is lower than what is listed. Limpets count there
	/// and are not listed, so a higher one means nothing.
	fn fewer_aboard(&self) -> bool {
		let listed = self
			.lots
			.values()
			.filter_map(|lot| lot.units)
			.fold(0, u64::saturating_add);
		self.counted
			.as_ref()
			.is_some_and(|counted| !counted.outdated && counted.units < listed)
	}

	/// Whether the last count was zero and nothing changed since.
	fn is_counted_empty(&self) -> bool {
		self.lots.is_empty()
			&& self
				.counted
				.as_ref()
				.is_some_and(|counted| counted.units == 0 && !counted.outdated)
	}

	fn doubts(&self) -> BTreeSet<CargoDoubt> {
		let mut doubts = self.doubts.clone();
		if self.fewer_aboard() {
			doubts.insert(CargoDoubt::FewerAboard);
		}
		doubts
	}

	/// The largest known cost first. `pending` means that later records were not
	/// read, so nothing about the hold is certain.
	pub(super) fn rows(&self, pending: bool) -> Vec<CargoRow<'_>> {
		let certain = !pending && self.doubts().is_empty();
		let mut rows: Vec<_> = self
			.lots
			.iter()
			.map(|((commodity, stack), lot)| {
				let cost = lot.cost().filter(|_| certain);
				CargoRow {
					commodity,
					commodity_name: lot.name.as_deref(),
					stack: *stack,
					units: lot.units,
					cost: cost.and_then(whole),
					known_cost: lot.paid.and_then(whole),
					average_price: cost
						.zip(lot.units)
						.and_then(|(cost, units)| whole(cost.checked_div(u128::from(units))?)),
					cost_is_estimated: lot.is_estimated(),
					unpriced: &lot.unpriced,
					first_added: &lot.first_added,
					latest_added: &lot.latest_added,
				}
			})
			.collect();
		rows.sort_by_key(|row| Reverse(row.known_cost));
		rows
	}

	pub(super) fn totals(&self, pending: bool) -> CargoTotals {
		let doubts = self.doubts();
		let certain = !pending && doubts.is_empty();
		let lots = || self.lots.values();
		let all = |mut parts: Box<dyn Iterator<Item = Option<u128>> + '_>| {
			parts.try_fold(0_u128, |sum, part| sum.checked_add(part?))
		};
		let cost = all(Box::new(lots().map(Lot::cost))).filter(|_| certain);
		let known = lots()
			.filter_map(|lot| lot.paid)
			.try_fold(0, u128::checked_add);
		CargoTotals {
			rows: self.lots.len(),
			units: all(Box::new(lots().map(|lot| lot.units.map(u128::from))))
				.filter(|_| certain)
				.and_then(|units| u64::try_from(units).ok()),
			cost: cost.and_then(whole),
			known_cost: known
				.filter(|_| cost.is_some() || lots().any(|lot| lot.paid.is_some()))
				.and_then(whole),
			cost_is_estimated: lots().any(Lot::is_estimated),
			rows_with_unknown_cost: lots().filter(|lot| lot.cost().is_none()).count(),
			settled_by: self.settled_by.clone(),
			latest_count: self.counted.clone(),
			doubts: doubts.into_iter().collect(),
		}
	}
}

/// Millionths as whole credits, to the nearest one.
fn whole(micro: u128) -> Option<u64> {
	u64::try_from(micro.checked_add(MICRO / 2)? / MICRO).ok()
}
