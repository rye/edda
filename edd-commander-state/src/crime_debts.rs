//! Fines and bounties that the commander owes, by faction or power.
//!
//! This is debt, never the vouchers that the commander earned. Those are in
//! [`crate::vouchers`]. Built from the processed journal prefix, independent of
//! parser checkpoints. No event lists what is owed, so the amounts are crimes
//! minus payments. Only a new commander is known to owe nothing. Until then a
//! missed record stays a [`Doubt`].
mod debt;
#[cfg(test)]
mod tests;

use crate::event::{Owner, starts_over};
use crate::fields::{label, optional_decimal};
use crate::{Evidence, Source};
use debt::{Crime, Debt, Entries, Entry, Jurisdiction, Outcome, Paid};
pub use debt::{DebtKind, JurisdictionKind};
use serde::Serialize;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Rows by kind, jurisdiction and whether the crimes are confirmed.
	pub debts: usize,
	/// Crimes listed for each row. Older ones still count in its amount.
	pub crimes: usize,
}

pub const LIMITS: Limits = Limits {
	debts: 1_024,
	crimes: 50,
};

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Fines and bounties of a jurisdiction that did not fit the bound.
	pub debts: u64,
	/// Events with a part too malformed to use. The rest of them counts.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// Why the debts can differ from what is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Doubt {
	/// Debts from before the first record are unknown.
	StartUnknown,
	/// A line could not be read. It may have been any event.
	UnreadableLine,
	/// A crime or payment had a part that could not be used.
	MalformedEvent,
	/// A debt did not fit the bound.
	LimitReached,
	/// A payment can't be matched with the rows, so they still include it.
	UnmatchedPayment,
	/// A payment or confirmation was for more than was listed, so the journal
	/// lacks a crime.
	MoreThanKnown,
	/// A payment was for less than was listed. The rest may not be owed.
	LessThanKnown,
	/// After a death the game can demand payment, and no event says what was paid.
	UncertainDeath,
	/// No event says when an unconfirmed crime is dropped.
	UnconfirmedCrime,
}

/// What the journal supports saying. The most certain debt last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
	/// Everything since a known clean start is accounted for.
	Clean,
	/// Nothing is listed, and something can be missing.
	NoKnownDebt,
	/// Everything listed is unconfirmed or may have been paid.
	MayOwe,
	Owes,
}

/// Payments that can't be matched with the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Unmatched {
	pub payments: u64,
	/// The debt they were for, without a broker's fee. `None` when one amount is
	/// unknown.
	pub credits: Option<u64>,
}

/// What is known of all debts of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Book {
	/// Only the ones that no payment to one jurisdiction can settle.
	doubts: BTreeSet<Doubt>,
	settled_by: Option<Source>,
	unmatched: Option<Unmatched>,
}

impl Default for Book {
	fn default() -> Self {
		Self {
			doubts: BTreeSet::from([Doubt::StartUnknown]),
			settled_by: None,
			unmatched: None,
		}
	}
}

impl Book {
	/// Nothing is owed after this event.
	fn settled(by: Source) -> Self {
		Self {
			doubts: BTreeSet::new(),
			settled_by: Some(by),
			unmatched: None,
		}
	}

	fn pay_unmatched(&mut self, paid: Option<Paid>) {
		self.doubts.insert(Doubt::UnmatchedPayment);
		let before = self.unmatched.unwrap_or(Unmatched {
			payments: 0,
			credits: Some(0),
		});
		self.unmatched = Some(Unmatched {
			payments: before.payments + 1,
			credits: before
				.credits
				.zip(paid)
				.and_then(|(before, paid)| before.checked_add(paid.credits)),
		});
	}
}

/// The latest death or respawn. It pays nothing here, because no event says
/// what it paid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Death {
	/// `Died`, or the `Resurrect` after it.
	#[serde(flatten)]
	pub source: Source,
	/// `Option` of the `Resurrect`, such as `rebuy` or `handin`.
	pub respawn_option: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
	/// Unconfirmed crimes are kept apart. The authorities don't know them yet.
	unconfirmed: bool,
	kind: DebtKind,
	jurisdiction: Jurisdiction,
}

/// What is owed of one kind to one jurisdiction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DebtRow<'a> {
	#[serde(rename = "type")]
	pub kind: DebtKind,
	pub jurisdiction: JurisdictionKind,
	/// The game's own name or symbol.
	pub name: &'a str,
	/// For display only, in the game's language.
	pub display_name: Option<&'a str>,
	/// The game's ID of the faction or power. Crimes from before update 4.5 have
	/// none.
	#[serde(serialize_with = "optional_decimal")]
	pub id: Option<u64>,
	/// False while the authorities have not recorded the crimes.
	pub confirmed: bool,
	/// `None` when a part of it is unknown.
	pub credits: Option<u64>,
	/// The part that is known, and `None` when nothing is.
	pub known_credits: Option<u64>,
	/// A broker's rounding can put the amount off by a few credits.
	pub credits_are_estimated: bool,
	/// Including the ones too old to be listed.
	pub crimes: u64,
	pub latest_crime: Option<&'a Evidence>,
	/// The latest payment that left something. The game pays all debts of a kind
	/// at once, so the rest may not be owed.
	pub latest_payment: Option<&'a Evidence>,
	/// The latest death or respawn after a crime in this row. It may have paid it.
	pub death_since: Option<&'a Evidence>,
}

/// One crime whose fine or bounty is not known to be paid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CrimeRow<'a> {
	#[serde(rename = "type")]
	pub kind: DebtKind,
	pub jurisdiction: JurisdictionKind,
	pub name: &'a str,
	pub display_name: Option<&'a str>,
	/// `CrimeType`, the game's symbol. `None` when it was not captured.
	pub crime: Option<&'a str>,
	/// `None` is unknown, never zero.
	pub credits: Option<u64>,
	pub confirmed: bool,
	/// The `CommitCrime` record, or the `CrimeConfirm` when no crime matches it.
	pub committed: &'a Evidence,
	/// The later `CrimeConfirm`, for a crime that was unconfirmed at first.
	pub confirmed_by: Option<&'a Evidence>,
	/// Whether a later death or payment in part may have paid it.
	pub may_be_paid: bool,
}

/// Crimes that the authorities have not recorded, and may never.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Unconfirmed {
	pub jurisdictions: usize,
	pub credits: Option<u64>,
	pub known_credits: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Totals {
	pub standing: Standing,
	pub jurisdictions: usize,
	/// Of the confirmed debts. `None` when a part is unknown, also when nothing is
	/// listed and the journal doesn't support a clean record.
	pub credits: Option<u64>,
	/// The part that is known, and `None` when nothing is.
	pub known_credits: Option<u64>,
	pub credits_are_estimated: bool,
	pub jurisdictions_with_unknown_credits: usize,
	pub unconfirmed: Option<Unconfirmed>,
	/// The event after which nothing was owed.
	pub settled_by: Option<Source>,
	/// Payments since then that the rows still include.
	pub unmatched_payments: Option<Unmatched>,
	/// Empty when nothing known is missing.
	#[serde(skip)]
	pub doubts: Vec<Doubt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrimeDebts {
	limits: Limits,
	owner: Owner,
	debts: BTreeMap<Key, Debt>,
	bounties: Book,
	fines: Book,
	last_death: Option<Death>,
	omissions: Omissions,
}

impl Default for CrimeDebts {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl CrimeDebts {
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			owner: Owner::default(),
			debts: BTreeMap::new(),
			bounties: Book::default(),
			fines: Book::default(),
			last_death: None,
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
			// This commander may owe debts from before the last one.
			let owner = std::mem::take(&mut self.owner);
			*self = Self {
				owner,
				..Self::with_limits(self.limits)
			};
		}
		match kind {
			"CommitCrime" => self.commit(event, &Evidence::new(event, sequence)),
			"CrimeConfirm" => self.confirm(event, &Evidence::new(event, sequence)),
			"CrimeBountyPayoff" => self.pay_off(event, &Evidence::new(event, sequence)),
			"PayBounties" => {
				self.pay_contact(DebtKind::Bounty, event, &Evidence::new(event, sequence));
			}
			"PayFines" => {
				self.pay_contact(DebtKind::Fine, event, &Evidence::new(event, sequence));
			}
			// Surrendering respawns the commander without a death.
			"Died" | "Resurrect" => self.die(Source::new(kind, event, sequence), event),
			kind if starts_over(kind) => {
				let book = Book::settled(Source::new(kind, event, sequence));
				*self = Self {
					bounties: book.clone(),
					fines: book,
					..Self::with_limits(self.limits)
				};
			}
			_ => {}
		}
	}

	/// Counts a journal line that holds no readable event. It may have been any
	/// of the events read here.
	pub fn unreadable_line(&mut self) {
		self.omissions.unreadable_lines += 1;
		self.doubt_all(Doubt::UnreadableLine);
	}

	fn book(&self, kind: DebtKind) -> &Book {
		match kind {
			DebtKind::Bounty => &self.bounties,
			DebtKind::Fine => &self.fines,
		}
	}

	fn book_mut(&mut self, kind: DebtKind) -> &mut Book {
		match kind {
			DebtKind::Bounty => &mut self.bounties,
			DebtKind::Fine => &mut self.fines,
		}
	}

	fn doubt(&mut self, kind: DebtKind, doubt: Doubt) {
		self.book_mut(kind).doubts.insert(doubt);
	}

	fn doubt_all(&mut self, doubt: Doubt) {
		for kind in DebtKind::ALL {
			self.doubt(kind, doubt);
		}
	}

	/// Reads the jurisdictions of an event, and counts what could not be used.
	fn entries(&mut self, event: &Value, fields: [(DebtKind, &str); 2]) -> Vec<Entry> {
		let entries = Entries::new(event, fields);
		if !entries.are_whole() {
			self.omissions.invalid_events += 1;
		}
		// An unknown amount stays in the row of its jurisdiction instead.
		if entries.lost_some {
			self.doubt_all(Doubt::MalformedEvent);
		}
		entries.usable
	}

	fn add(
		&mut self,
		key: Key,
		entry: &Entry,
		credits: Option<u64>,
		crimes: Vec<Crime>,
	) -> Option<&mut Debt> {
		if !self.debts.contains_key(&key) && self.debts.len() >= self.limits.debts {
			self.omissions.debts += 1;
			self.doubt(key.kind, Doubt::LimitReached);
			return None;
		}
		let debt = self.debts.entry(key).or_insert_with(Debt::new);
		debt.add(credits, crimes, self.limits.crimes);
		debt.display_name = entry.display_name.clone().or(debt.display_name.take());
		debt.id = entry.id.or(debt.id);
		Some(debt)
	}

	fn commit(&mut self, event: &Value, evidence: &Evidence) {
		let fields = [(DebtKind::Bounty, "Bounty"), (DebtKind::Fine, "Fine")];
		for entry in self.entries(event, fields) {
			for &(kind, credits) in &entry.amounts {
				let key = Key {
					unconfirmed: !entry.confirmed,
					kind,
					jurisdiction: entry.jurisdiction.clone(),
				};
				let crime = Crime {
					symbol: label(event, "CrimeType"),
					credits,
					evidence: evidence.clone(),
					confirmed_by: None,
				};
				self.add(key, &entry, credits, vec![crime]);
			}
		}
	}

	fn confirm(&mut self, event: &Value, evidence: &Evidence) {
		let fields = [
			(DebtKind::Bounty, "ConfirmedBounty"),
			(DebtKind::Fine, "ConfirmedFine"),
		];
		for entry in self.entries(event, fields) {
			for &(kind, credits) in &entry.amounts {
				self.confirm_one(kind, &entry, credits, evidence);
			}
		}
	}

	/// Moves crimes onto the record.
	fn confirm_one(
		&mut self,
		kind: DebtKind,
		entry: &Entry,
		credits: Option<u64>,
		evidence: &Evidence,
	) {
		let key = |unconfirmed| Key {
			unconfirmed,
			kind,
			jurisdiction: entry.jurisdiction.clone(),
		};
		let mut crimes = Vec::new();
		let mut older_crimes = 0;
		// What no unconfirmed crime explains.
		let mut rest = Some(credits);
		if let Some(debt) = self.debts.get_mut(&key(true)) {
			let outcome = debt.pay(credits.map(Paid::exactly));
			if outcome == Outcome::InPart {
				crimes = credits.map_or_else(Vec::new, |credits| debt.take_latest(credits));
				if !crimes.is_empty() {
					rest = None;
				}
			} else if let Some(debt) = self.debts.remove(&key(true)) {
				(crimes, older_crimes) = (debt.crimes, debt.older_crimes);
				rest = match outcome {
					Outcome::Beyond(rest) => Some(Some(rest.credits)),
					_ => None,
				};
			}
			if matches!(outcome, Outcome::Beyond(_)) {
				self.doubt(kind, Doubt::MoreThanKnown);
			}
		} else {
			self.doubt(kind, Doubt::MoreThanKnown);
			// It can state again what is already on the record.
			let recorded = self.debts.get(&key(false)).and_then(Debt::known_credits);
			if credits.is_some() && recorded >= credits {
				return;
			}
		}
		for crime in &mut crimes {
			crime.confirmed_by = Some(evidence.clone());
		}
		if let Some(credits) = rest {
			crimes.push(Crime {
				symbol: None,
				credits,
				evidence: evidence.clone(),
				confirmed_by: None,
			});
		}
		if let Some(debt) = self.add(key(false), entry, credits, crimes) {
			debt.older_crimes += older_crimes;
		}
	}

	/// A payment since game update 4.5. `WasGlobalPayoff` isn't read: it covers
	/// only the crime tiers that the contact can clear, so what is paid is what is
	/// listed.
	fn pay_off(&mut self, event: &Value, evidence: &Evidence) {
		let fields = [(DebtKind::Bounty, "Bounty"), (DebtKind::Fine, "Fine")];
		if event["Jurisdictions"].as_array().is_some_and(Vec::is_empty) {
			for kind in DebtKind::ALL {
				self.book_mut(kind).pay_unmatched(None);
			}
		}
		for entry in self.entries(event, fields) {
			for (kind, credits) in entry.amounts {
				let paid = credits.map(Paid::exactly);
				self.pay(kind, &entry.jurisdiction, paid, evidence);
			}
		}
	}

	/// `PayFines` or `PayBounties`, from before update 4.5.
	fn pay_contact(&mut self, kind: DebtKind, event: &Value, evidence: &Evidence) {
		let paid = Paid::of(event);
		if paid.is_none() {
			self.omissions.invalid_events += 1;
		}
		if paid.is_some_and(|paid| paid.credits == 0) {
			return;
		}
		if let Some(name) = label(event, "Faction") {
			let jurisdiction = Jurisdiction {
				kind: JurisdictionKind::Faction,
				name,
			};
			self.pay(kind, &jurisdiction, paid, evidence);
		} else if event["AllFines"] == true {
			self.pay_all(kind, paid);
		} else {
			self.book_mut(kind).pay_unmatched(paid);
		}
	}

	/// Pays one jurisdiction: first what is confirmed. Beyond that, an
	/// unconfirmed crime must have been confirmed before it was paid.
	fn pay(
		&mut self,
		kind: DebtKind,
		jurisdiction: &Jurisdiction,
		mut paid: Option<Paid>,
		evidence: &Evidence,
	) {
		for unconfirmed in [false, true] {
			let key = Key {
				unconfirmed,
				kind,
				jurisdiction: jurisdiction.clone(),
			};
			let Some(debt) = self.debts.get_mut(&key) else {
				continue;
			};
			match debt.pay(paid) {
				Outcome::InPart => {
					debt.latest_payment = Some(evidence.clone());
					return;
				}
				Outcome::InFull => {
					self.debts.remove(&key);
					return;
				}
				Outcome::Beyond(rest) => {
					self.debts.remove(&key);
					paid = Some(rest);
				}
			}
		}
		self.doubt(kind, Doubt::MoreThanKnown);
	}

	/// Pays everyone at once. Before update 4.5, debts belonged to a ship, so a
	/// payment for less than is listed can have left the ones of other ships.
	fn pay_all(&mut self, kind: DebtKind, paid: Option<Paid>) {
		let is_paid = |key: &Key| key.kind == kind && !key.unconfirmed;
		let Some(paid) = paid else {
			return self.book_mut(kind).pay_unmatched(None);
		};
		let credits = u128::from(paid.credits);
		let (mut known, mut slack, mut complete) = (0_u128, 0_u128, true);
		for (_, debt) in self.debts.iter().filter(|(key, _)| is_paid(key)) {
			known += u128::from(debt.known_credits().unwrap_or(0));
			slack += u128::from(debt.slack()) + u128::from(paid.slack);
			complete &= debt.credits().is_some();
		}
		if credits + slack < known {
			return self.book_mut(kind).pay_unmatched(Some(paid));
		}
		self.debts.retain(|key, _| !is_paid(key));
		if complete && credits > known + slack {
			self.doubt(kind, Doubt::MoreThanKnown);
		}
	}

	/// The game can demand payment at the respawn. Every debt stays listed, and
	/// may have been paid.
	fn die(&mut self, source: Source, event: &Value) {
		for debt in self.debts.values_mut() {
			debt.death_since = Some(source.evidence.clone());
		}
		self.last_death = Some(Death {
			source,
			respawn_option: label(event, "Option"),
		});
	}

	/// What is owed: confirmed before unconfirmed, bounties before fines, the
	/// largest known amount first.
	#[must_use]
	pub fn debts(&self) -> Vec<DebtRow<'_>> {
		let mut rows: Vec<_> = self
			.debts
			.iter()
			.map(|(key, debt)| DebtRow {
				kind: key.kind,
				jurisdiction: key.jurisdiction.kind,
				name: &key.jurisdiction.name,
				display_name: debt.display_name.as_deref(),
				id: debt.id,
				confirmed: !key.unconfirmed,
				credits: debt.credits(),
				known_credits: debt.known_credits(),
				credits_are_estimated: debt.is_estimated(),
				crimes: debt.older_crimes + debt.crimes.len() as u64,
				latest_crime: debt.crimes.last().map(|crime| &crime.evidence),
				latest_payment: debt.latest_payment.as_ref(),
				death_since: debt.death_since.as_ref(),
			})
			.collect();
		rows.sort_by_key(|row| (!row.confirmed, row.kind, Reverse(row.known_credits)));
		rows
	}

	/// The crimes behind the debts, the latest first.
	#[must_use]
	pub fn crimes(&self) -> Vec<CrimeRow<'_>> {
		let mut rows: Vec<_> = self
			.debts
			.iter()
			.flat_map(|(key, debt)| {
				debt.crimes.iter().map(move |crime| CrimeRow {
					kind: key.kind,
					jurisdiction: key.jurisdiction.kind,
					name: &key.jurisdiction.name,
					display_name: debt.display_name.as_deref(),
					crime: crime.symbol.as_deref(),
					credits: crime.credits,
					confirmed: !key.unconfirmed,
					committed: &crime.evidence,
					confirmed_by: crime.confirmed_by.as_ref(),
					may_be_paid: crime.is_before(debt.latest_payment.as_ref())
						|| crime.is_before(debt.death_since.as_ref()),
				})
			})
			.collect();
		rows.sort_by_key(|row| Reverse(row.committed.sequence));
		rows
	}

	/// The totals of one kind. `pending` means that later records were not read,
	/// so that an empty list doesn't mean that nothing is owed.
	#[must_use]
	pub fn totals(&self, kind: DebtKind, pending: bool) -> Totals {
		let of_kind = |unconfirmed| {
			self.debts
				.iter()
				.filter(move |(key, _)| key.kind == kind && key.unconfirmed == unconfirmed)
				.map(|(_, debt)| debt)
		};
		let rows: Vec<_> = of_kind(false).collect();
		let unconfirmed: Vec<_> = of_kind(true).collect();
		let book = self.book(kind);
		let mut doubts = book.doubts.clone();
		for debt in rows.iter().chain(&unconfirmed) {
			let of_debt = [
				(debt.credits().is_none(), Doubt::MalformedEvent),
				(
					debt.latest_payment.is_some() && debt.credits().is_some(),
					Doubt::LessThanKnown,
				),
				(debt.death_since.is_some(), Doubt::UncertainDeath),
			];
			doubts.extend(of_debt.into_iter().filter(|(is, _)| *is).map(|(_, d)| d));
		}
		if !unconfirmed.is_empty() {
			doubts.insert(Doubt::UnconfirmedCrime);
		}
		let standing = if rows.iter().any(|debt| !debt.may_be_paid()) {
			Standing::Owes
		} else if !rows.is_empty() || !unconfirmed.is_empty() {
			Standing::MayOwe
		} else if pending || !doubts.is_empty() {
			Standing::NoKnownDebt
		} else {
			Standing::Clean
		};
		let (credits, known_credits) = if standing == Standing::Clean {
			(Some(0), Some(0))
		} else {
			sums(&rows)
		};
		Totals {
			standing,
			jurisdictions: rows.len(),
			credits,
			known_credits,
			credits_are_estimated: rows.iter().any(|debt| debt.is_estimated()),
			jurisdictions_with_unknown_credits: rows
				.iter()
				.filter(|debt| debt.credits().is_none())
				.count(),
			unconfirmed: (!unconfirmed.is_empty()).then(|| {
				let (credits, known_credits) = sums(&unconfirmed);
				Unconfirmed {
					jurisdictions: unconfirmed.len(),
					credits,
					known_credits,
				}
			}),
			settled_by: book.settled_by.clone(),
			unmatched_payments: book.unmatched,
			doubts: doubts.into_iter().collect(),
		}
	}

	#[must_use]
	pub fn last_death(&self) -> Option<&Death> {
		self.last_death.as_ref()
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

/// The whole amount and the known part of it. `None` is unknown, also for no
/// debts and for a sum that doesn't fit.
fn sums(debts: &[&Debt]) -> (Option<u64>, Option<u64>) {
	let known = debts
		.iter()
		.filter_map(|debt| debt.known_credits())
		.map(Some)
		.reduce(|sum, credits| sum?.checked_add(credits?))
		.flatten();
	let complete = debts.iter().all(|debt| debt.credits().is_some());
	(known.filter(|_| complete), known)
}
