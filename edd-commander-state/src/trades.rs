//! What the commander bought and sold at markets, and what the cargo aboard
//! cost them.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! `MarketSell` states what the units cost on average, so the profit of a sale
//! needs no purchase in the journal. The cost of the cargo aboard does.
mod cargo_events;
mod hold;
#[cfg(test)]
mod tests;

use crate::event::{Owner, starts_over};
use crate::fields::{credits, label, optional_decimal};
use crate::vehicle::ship_was_lost;
use crate::{Evidence, Source, Vehicle};
use chrono::{DateTime, Utc};
use hold::Hold;
pub use hold::{CargoDoubt, CargoRow, CargoTotals, Counted, Origin, Stack};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Only the latest trades are kept.
	pub trades: usize,
	/// Commodities aboard, counted once for each [`Stack`].
	pub cargo: usize,
}

pub const LIMITS: Limits = Limits {
	trades: 10_000,
	cargo: 1_024,
};

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Trades older than the ones kept.
	pub older_trades: u64,
	/// Events with a part too malformed to use.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// Why trades can be missing from a time range, or be incomplete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeDoubt {
	/// Trades from before the first record are unknown.
	StartUnknown,
	/// A line could not be read. It may have been any event.
	UnreadableLine,
	/// A trade had a part that could not be used.
	MalformedEvent,
	/// Older trades did not fit the bound.
	LimitReached,
}

/// When something was missed. A bound that is `None` is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
	from: Option<DateTime<Utc>>,
	to: Option<DateTime<Utc>>,
	/// It lasts until the next event with a time.
	open: bool,
}

impl Span {
	fn point(time: Option<DateTime<Utc>>) -> Self {
		Self {
			from: time,
			to: time,
			open: false,
		}
	}

	/// The shortest span that covers both.
	fn cover(self, other: Self) -> Self {
		Self {
			from: self.from.zip(other.from).map(|(a, b)| a.min(b)),
			to: self.to.zip(other.to).map(|(a, b)| a.max(b)),
			open: self.open || other.open,
		}
	}

	fn overlaps(self, range: Range) -> bool {
		self.from
			.zip(range.to)
			.is_none_or(|(missed, end)| missed < end)
			&& (self.open
				|| self
					.to
					.zip(range.from)
					.is_none_or(|(missed, start)| missed >= start))
	}
}

/// Trades from `from` until before `to`, in the game's time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
	pub from: Option<DateTime<Utc>>,
	pub to: Option<DateTime<Utc>>,
}

impl Range {
	/// A trade without a time belongs only to the range without bounds.
	fn contains(self, time: Option<DateTime<Utc>>) -> bool {
		time.map_or(self == Self::default(), |time| {
			self.from.is_none_or(|from| time >= from) && self.to.is_none_or(|to| time < to)
		})
	}
}

/// What only a sale states.
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is a separate statement of the game"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sale {
	/// `AvgPricePaid`: what one unit cost on average, by the game.
	pub average_price_paid: Option<u64>,
	/// `average_price_paid` for all units sold.
	pub cost: Option<u64>,
	/// The credits received minus `cost`.
	pub profit: Option<i64>,
	/// The game states a price of 0, so the whole sale counts as profit. It says
	/// nothing about why.
	pub without_price_paid: bool,
	pub stolen: bool,
	/// The goods are illegal at this market.
	pub illegal: bool,
	pub black_market: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TradeKind {
	Purchase,
	Sale(Sale),
}

/// One `MarketBuy` or `MarketSell`. `None` is a part that could not be used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Trade {
	#[serde(flatten)]
	pub kind: TradeKind,
	/// The game's symbol in lower case.
	pub commodity: Option<String>,
	/// For display only, in the game's language.
	pub commodity_name: Option<String>,
	pub units: Option<u64>,
	/// The price of one unit.
	pub price: Option<u64>,
	/// Everything paid or received.
	pub credits: Option<u64>,
	#[serde(serialize_with = "optional_decimal")]
	pub market_id: Option<u64>,
	/// Known when the arrival at this market was captured.
	pub station_name: Option<String>,
	pub star_system: Option<String>,
	#[serde(flatten)]
	pub evidence: Evidence,
}

impl Trade {
	fn sale(&self) -> Option<&Sale> {
		match &self.kind {
			TradeKind::Purchase => None,
			TradeKind::Sale(sale) => Some(sale),
		}
	}
}

/// Totals are `None` when a part is unknown, also when no trade is listed and
/// one can be missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SaleTotals {
	pub sales: usize,
	pub units: Option<u64>,
	pub credits: Option<u64>,
	pub cost: Option<u64>,
	pub profit: Option<i64>,
	/// The part of the profit that is known, and `None` when nothing is.
	pub known_profit: Option<i64>,
	pub sales_with_unknown_profit: usize,
	/// Sales whose whole credits count as profit.
	pub sales_without_price_paid: usize,
	pub credits_without_price_paid: Option<u64>,
	pub stolen_sales: usize,
	pub black_market_sales: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PurchaseTotals {
	pub purchases: usize,
	pub units: Option<u64>,
	pub credits: Option<u64>,
}

/// The trades in one time range.
#[derive(Clone, Debug)]
pub struct Ledger<'a> {
	/// The latest first.
	pub trades: Vec<&'a Trade>,
	pub sales: SaleTotals,
	pub purchases: PurchaseTotals,
	/// Empty when no trade in the range is known to be missing or incomplete.
	pub doubts: Vec<TradeDoubt>,
}

/// What a death was taken to cost. Player reports, not an official rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathRule {
	/// The ship was lost with its cargo.
	CargoLost,
	/// On foot, in an SRV or unclear. The cargo stays listed.
	PossiblyLost,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Death {
	/// The `Died` record.
	pub evidence: Evidence,
	pub vehicle: Vehicle,
	pub rule: DeathRule,
	/// What was aboard just before, as far as it was known.
	pub units: Option<u64>,
	pub cost: Option<u64>,
	pub known_cost: Option<u64>,
}

/// Kept between `Died` and `Resurrect`, which can correct the rule.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Awaiting {
	vehicle: Vehicle,
	/// The hold if the death may not have cost it. `None` when a later event
	/// says more.
	hold: Option<Hold>,
}

/// Where the commander last arrived at a market.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
	market_id: u64,
	station_name: Option<String>,
	star_system: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trades {
	limits: Limits,
	owner: Owner,
	/// The latest one last.
	listed: VecDeque<Trade>,
	missed: BTreeMap<TradeDoubt, Span>,
	/// The time of the last event read here.
	latest: Option<DateTime<Utc>>,
	place: Option<Place>,
	hold: Hold,
	vehicle: Vehicle,
	last_death: Option<Death>,
	awaiting_resurrect: Option<Awaiting>,
	omissions: Omissions,
}

impl Default for Trades {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl Trades {
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			owner: Owner::default(),
			listed: VecDeque::new(),
			missed: BTreeMap::from([(
				TradeDoubt::StartUnknown,
				Span {
					from: None,
					to: None,
					open: true,
				},
			)]),
			latest: None,
			place: None,
			hold: Hold::unknown(limits.cargo),
			vehicle: Vehicle::default(),
			last_death: None,
			awaiting_resurrect: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line();
			return;
		};
		if self.owner.changes_with(kind, event) {
			// This commander may have cargo and trades from before the last one.
			let owner = std::mem::take(&mut self.owner);
			*self = Self {
				owner,
				..Self::with_limits(self.limits)
			};
		}
		let evidence = Evidence::new(event, sequence);
		let time = time(&evidence);
		let source = || Source {
			event: kind.to_owned(),
			evidence: evidence.clone(),
		};
		let arrives = matches!(kind, "Docked" | "Location" | "CarrierJump");
		if arrives {
			self.arrive(kind, event);
		}
		let moves = Vehicle::is_reported_by(kind);
		if moves {
			self.vehicle = self.vehicle.after(kind, event);
			// They are back already, so a later `Resurrect` is for another death.
			self.awaiting_resurrect = None;
		}
		match kind {
			"Commander" | "LoadGame" => {}
			"Cargo" => {
				if !self
					.hold
					.state(cargo_events::statement(event), source(), time)
				{
					self.omissions.invalid_events += 1;
				}
				self.hold_is_stated();
			}
			"Died" => self.die(evidence),
			"Resurrect" => self.resurrect(event["Option"].as_str(), source()),
			// Another commander starts with nothing. This is no loss.
			kind if starts_over(kind) => {
				*self = Self {
					missed: BTreeMap::new(),
					..Self::with_limits(self.limits)
				};
				self.hold.empty(source());
			}
			_ => {
				if let Some(changes) = cargo_events::changes(kind, event) {
					self.change(kind, event, changes, evidence, time);
				} else if !arrives && !moves {
					return;
				}
			}
		}
		self.reach(time);
	}

	/// Counts a journal line that holds no readable event. It may have been any
	/// of the events read here.
	pub fn unreadable_line(&mut self) {
		self.omissions.unreadable_lines += 1;
		self.miss(
			TradeDoubt::UnreadableLine,
			Span {
				from: self.latest,
				to: self.latest,
				open: true,
			},
		);
		self.hold.doubt(CargoDoubt::UnreadableLine);
		if let Some(hold) = self
			.awaiting_resurrect
			.as_mut()
			.and_then(|awaiting| awaiting.hold.as_mut())
		{
			hold.doubt(CargoDoubt::UnreadableLine);
		}
	}

	fn miss(&mut self, doubt: TradeDoubt, span: Span) {
		self.missed
			.entry(doubt)
			.and_modify(|before| *before = before.cover(span))
			.or_insert(span);
	}

	/// Whatever was missed before this event happened before it.
	fn reach(&mut self, time: Option<DateTime<Utc>>) {
		let Some(time) = time else {
			return;
		};
		for span in self.missed.values_mut().filter(|span| span.open) {
			span.from = span.from.map(|from| from.min(time));
			span.to = Some(span.to.map_or(time, |to| to.max(time)));
			span.open = false;
		}
		self.latest = Some(time);
	}

	fn arrive(&mut self, kind: &str, event: &Value) {
		if kind != "Docked" && event["Docked"].as_bool() != Some(true) {
			return;
		}
		self.place = event["MarketID"].as_u64().map(|market_id| Place {
			market_id,
			station_name: label(event, "StationName"),
			star_system: label(event, "StarSystem"),
		});
	}

	fn change(
		&mut self,
		kind: &str,
		event: &Value,
		changes: cargo_events::Changes,
		evidence: Evidence,
		time: Option<DateTime<Utc>>,
	) {
		self.hold.change(changes.made, &evidence, time);
		if !changes.whole {
			self.hold.doubt(CargoDoubt::MalformedEvent);
		}
		let mut whole = changes.whole;
		if matches!(kind, "MarketBuy" | "MarketSell") {
			whole &= self.trade(kind, event, evidence, time);
		}
		if !whole {
			self.omissions.invalid_events += 1;
		}
		self.hold_is_stated();
	}

	/// Lists one trade, and returns whether all of it could be used.
	fn trade(
		&mut self,
		kind: &str,
		event: &Value,
		evidence: Evidence,
		time: Option<DateTime<Utc>>,
	) -> bool {
		let units = cargo_events::count(&event["Count"]);
		let (kind, price, credits, paid) = if kind == "MarketBuy" {
			let credits = credits(&event["TotalCost"]);
			(TradeKind::Purchase, "BuyPrice", credits, credits)
		} else {
			let received = credits(&event["TotalSale"]);
			let sale = sale(event, units, received);
			let profit = sale.profit.and(received);
			(TradeKind::Sale(sale), "SellPrice", received, profit)
		};
		let market_id = event["MarketID"].as_u64();
		let place = self
			.place
			.as_ref()
			.filter(|place| Some(place.market_id) == market_id);
		let trade = Trade {
			kind,
			commodity: cargo_events::commodity(event, "Type"),
			commodity_name: label(event, "Type_Localised"),
			units,
			price: self::credits(&event[price]),
			credits,
			market_id,
			station_name: place.and_then(|place| place.station_name.clone()),
			star_system: place.and_then(|place| place.star_system.clone()),
			evidence,
		};
		let whole = trade.commodity.is_some()
			&& units.is_some()
			&& paid.is_some()
			&& trade.price.is_some()
			&& time.is_some();
		if !whole {
			self.miss(TradeDoubt::MalformedEvent, Span::point(time));
		}
		self.listed.push_back(trade);
		if self.listed.len() > self.limits.trades
			&& let Some(oldest) = self.listed.pop_front()
		{
			self.omissions.older_trades += 1;
			self.miss(
				TradeDoubt::LimitReached,
				Span {
					from: None,
					..Span::point(self::time(&oldest.evidence))
				},
			);
		}
		whole
	}

	/// An event after the death already says what is aboard.
	fn hold_is_stated(&mut self) {
		if let Some(awaiting) = &mut self.awaiting_resurrect {
			awaiting.hold = None;
		}
	}

	fn die(&mut self, evidence: Evidence) {
		let aboard = self.hold.totals(false);
		let vehicle = std::mem::take(&mut self.vehicle);
		let nothing_aboard = aboard.units == Some(0);
		let mut death = Death {
			evidence,
			vehicle,
			rule: DeathRule::PossiblyLost,
			units: aboard.units,
			cost: aboard.cost,
			known_cost: aboard.known_cost,
		};
		// Without cargo, this death leaves nothing unclear.
		if !nothing_aboard {
			self.hold.doubt(CargoDoubt::UncertainDeath);
		}
		let hold = (vehicle == Vehicle::Ship).then(|| {
			death.rule = DeathRule::CargoLost;
			let before = self.hold.clone();
			self.hold.empty(Source {
				event: "Died".to_owned(),
				evidence: death.evidence.clone(),
			});
			before
		});
		self.last_death = Some(death);
		// The commander wakes up at another place.
		self.place = None;
		self.awaiting_resurrect = Some(Awaiting { vehicle, hold });
	}

	/// The way back into the game can confirm or contradict a lost ship.
	fn resurrect(&mut self, option: Option<&str>, source: Source) {
		let awaiting = self.awaiting_resurrect.take();
		let Some(option) = option else {
			return;
		};
		let vehicle = awaiting
			.as_ref()
			.map_or(Vehicle::Unknown, |awaiting| awaiting.vehicle);
		let death = awaiting.is_some().then_some(self.last_death.as_mut());
		if ship_was_lost(option) {
			if matches!(vehicle, Vehicle::Ship | Vehicle::Unknown) {
				if let Some(death) = death.flatten() {
					death.rule = DeathRule::CargoLost;
				}
				// The new ship is empty, whatever was missed before.
				self.hold.empty(source);
			}
		} else if vehicle == Vehicle::Ship {
			if let Some(death) = death.flatten() {
				death.rule = DeathRule::PossiblyLost;
			}
			if let Some(hold) = awaiting.and_then(|awaiting| awaiting.hold) {
				self.hold = hold;
			}
		}
	}

	/// The trades of one time range. `pending` means that later records were not
	/// read, so that no trade doesn't mean that there was none.
	#[must_use]
	pub fn ledger(&self, range: Range, pending: bool) -> Ledger<'_> {
		let doubts: Vec<_> = self
			.missed
			.iter()
			.filter(|(_, span)| span.overlaps(range))
			.map(|(doubt, _)| *doubt)
			.collect();
		let trades: Vec<_> = self
			.listed
			.iter()
			.rev()
			.filter(|trade| range.contains(time(&trade.evidence)))
			.collect();
		let certain = !pending && doubts.is_empty();
		Ledger {
			sales: sale_totals(&trades, certain),
			purchases: purchase_totals(&trades, certain),
			trades,
			doubts,
		}
	}

	/// The cargo aboard, the largest known cost first. `pending` as for
	/// [`Trades::ledger`].
	#[must_use]
	pub fn cargo(&self, pending: bool) -> Vec<CargoRow<'_>> {
		self.hold.rows(pending)
	}

	#[must_use]
	pub fn cargo_totals(&self, pending: bool) -> CargoTotals {
		self.hold.totals(pending)
	}

	/// The latest death and the rule applied to it.
	#[must_use]
	pub fn last_death(&self) -> Option<&Death> {
		self.last_death.as_ref()
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

fn time(evidence: &Evidence) -> Option<DateTime<Utc>> {
	DateTime::parse_from_rfc3339(evidence.observed_at.as_deref()?)
		.ok()
		.map(|time| time.to_utc())
}

fn sale(event: &Value, units: Option<u64>, received: Option<u64>) -> Sale {
	let flag = |key: &str| event[key].as_bool() == Some(true);
	let average_price_paid = credits(&event["AvgPricePaid"]);
	let cost = units
		.zip(average_price_paid)
		.and_then(|(units, price)| units.checked_mul(price));
	Sale {
		average_price_paid,
		cost,
		profit: received
			.zip(cost)
			.and_then(|(received, cost)| received.checked_signed_diff(cost)),
		without_price_paid: average_price_paid == Some(0),
		stolen: flag("StolenGoods"),
		illegal: flag("IllegalGoods"),
		black_market: flag("BlackMarket"),
	}
}

/// The sum, or `None` when a part is unknown or doesn't fit. A sum of nothing
/// is only known when nothing can be missing.
fn sum<T: Default>(
	parts: impl IntoIterator<Item = Option<T>>,
	add: fn(T, T) -> Option<T>,
	certain: bool,
) -> Option<T> {
	let mut parts = parts.into_iter().peekable();
	if parts.peek().is_none() && !certain {
		return None;
	}
	parts.try_fold(T::default(), |sum, part| add(sum, part?))
}

fn sale_totals(trades: &[&Trade], certain: bool) -> SaleTotals {
	let sales: Vec<_> = trades
		.iter()
		.filter_map(|trade| Some((*trade, trade.sale()?)))
		.collect();
	let count = |matches: fn(&Sale) -> bool| sales.iter().filter(|(_, sale)| matches(sale)).count();
	let unknown = count(|sale| sale.profit.is_none());
	let any_known = unknown < sales.len();
	SaleTotals {
		sales: sales.len(),
		units: sum(
			sales.iter().map(|(trade, _)| trade.units),
			u64::checked_add,
			certain,
		),
		credits: sum(
			sales.iter().map(|(trade, _)| trade.credits),
			u64::checked_add,
			certain,
		),
		cost: sum(
			sales.iter().map(|(_, sale)| sale.cost),
			u64::checked_add,
			certain,
		),
		profit: sum(
			sales.iter().map(|(_, sale)| sale.profit),
			i64::checked_add,
			certain,
		),
		known_profit: sum(
			sales
				.iter()
				.filter(|(_, sale)| sale.profit.is_some())
				.map(|(_, sale)| sale.profit),
			i64::checked_add,
			certain && (any_known || sales.is_empty()),
		),
		sales_with_unknown_profit: unknown,
		sales_without_price_paid: count(|sale| sale.without_price_paid),
		credits_without_price_paid: sum(
			sales
				.iter()
				.filter(|(_, sale)| sale.without_price_paid)
				.map(|(trade, _)| trade.credits),
			u64::checked_add,
			certain || !sales.is_empty(),
		),
		stolen_sales: count(|sale| sale.stolen),
		black_market_sales: count(|sale| sale.black_market),
	}
}

fn purchase_totals(trades: &[&Trade], certain: bool) -> PurchaseTotals {
	let purchases: Vec<_> = trades
		.iter()
		.filter(|trade| trade.kind == TradeKind::Purchase)
		.collect();
	PurchaseTotals {
		purchases: purchases.len(),
		units: sum(
			purchases.iter().map(|trade| trade.units),
			u64::checked_add,
			certain,
		),
		credits: sum(
			purchases.iter().map(|trade| trade.credits),
			u64::checked_add,
			certain,
		),
	}
}
