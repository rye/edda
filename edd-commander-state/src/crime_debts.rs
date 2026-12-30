//! Fines and bounties that the commander owes, by faction or power.
//!
//! This is debt. The vouchers that the commander earned are in
//! [`vouchers`](crate::vouchers), and the two are never subtracted from each other.
//!
//! No event lists what is owed. So [`CrimeDebts`] adds up the crimes and takes away the
//! payments, for each [`DebtKind`] and each *jurisdiction*: a faction or a Powerplay
//! power that records crimes.
//!
//! # Terms
//!
//! - A crime is *confirmed* once the authorities have it on record. Since game update
//!   4.5, most crimes start as unconfirmed, and can be dropped without any event. They
//!   have rows of their own and are not owed yet, so [`Totals::credits`] leaves them out.
//! - [`Standing`] sums up what can be said. Read it first: only [`Standing::Clean`] means
//!   that nothing is owed.
//! - A [`Doubt`] is a reason why the list can be wrong.
//!
//! # What is unknown
//!
//! An amount that is `None` is not known, which never means zero. A payment to a
//! jurisdiction can end some doubts about its debts. Other doubts stay until a [commander
//! reset](crate#when-another-commander-begins), after which nothing is owed. A
//! `Commander` or `LoadGame` that names somebody else clears everything, but leaves what
//! they owe unknown.
//!
//! A death can cost money too, and no event says what was paid. So a death takes nothing
//! off the list, and marks the debts instead: see [`DebtRow::death_since`].
//!
//! # Example
//!
//! ```
//! use edd_commander_state::crime_debts::{CrimeDebts, DebtKind, Standing};
//! use serde_json::json;
//!
//! let mut debts = CrimeDebts::default();
//! debts.apply(&json!({"event": "NewCommander"}), 1);
//! debts.apply(
//!     &json!({"event": "CommitCrime", "CrimeType": "dockingMinorTresspass",
//!         "Faction": "Alpha Union", "Fine": 400}),
//!     2,
//! );
//! let fines = debts.totals(DebtKind::Fine, false);
//! assert_eq!((fines.standing, fines.credits), (Standing::Owes, Some(400)));
//! assert_eq!(debts.debts()[0].name, "Alpha Union");
//!
//! debts.apply(&json!({"event": "PayFines", "Faction": "Alpha Union", "Amount": 400}), 3);
//! assert_eq!(debts.totals(DebtKind::Fine, false).standing, Standing::Clean);
//! ```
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

/// How much [`CrimeDebts`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Rows of [`CrimeDebts::debts`]. A debt that would need a further one is left out,
	/// with [`Doubt::LimitReached`].
	pub debts: usize,
	/// Crimes listed for each row. Older ones still count in its amount.
	pub crimes: usize,
}

/// The limits of [`CrimeDebts::default`], which [`Commander`](crate::Commander) uses:
/// 1,024 rows, and 50 crimes for each.
pub const LIMITS: Limits = Limits {
	debts: 1_024,
	crimes: 50,
};

/// What a limit or an unusable record kept out, since everything was last cleared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Fines and bounties that were left out because their row did not fit the limit.
	pub debts: u64,
	/// Events with a part too malformed to use. The rest of them counts.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// Why the debts can differ from what is listed.
///
/// [`LessThanKnown`](Self::LessThanKnown), [`UncertainDeath`](Self::UncertainDeath) and
/// [`UnconfirmedCrime`](Self::UnconfirmedCrime) go away with the debts that they are
/// about. So does a [`MalformedEvent`](Self::MalformedEvent) if only the amount was
/// unusable. The others stay until a [commander
/// reset](crate#when-another-commander-begins).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Doubt {
	/// Debts from before the first record are unknown. If the journal starts in the middle
	/// of a career, this stays until a commander reset.
	StartUnknown,
	/// A line could not be read. It may have been any event.
	UnreadableLine,
	/// A crime or payment had a part that could not be used.
	MalformedEvent,
	/// A debt did not fit the limit.
	LimitReached,
	/// A payment can't be matched with the rows, so they still include it.
	UnmatchedPayment,
	/// A payment or confirmation was for more than was listed, so a crime may be missing.
	MoreThanKnown,
	/// A payment was for less than was listed. The rest may not be owed.
	LessThanKnown,
	/// After a death or respawn the game can demand payment, and no event says what was
	/// paid.
	UncertainDeath,
	/// No event says when an unconfirmed crime is dropped.
	UnconfirmedCrime,
}

/// What can be said about one kind of debt.
///
/// The variants go from no debt to the most certain one. So the highest standing of both
/// kinds is the standing of all debts together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
	/// Nothing is owed. This needs a [commander
	/// reset](crate#when-another-commander-begins) in the journal. Since then, nothing is
	/// listed and no doubt is left.
	Clean,
	/// Nothing is listed, and something can be missing.
	NoKnownDebt,
	/// Everything listed is unconfirmed or may have been paid.
	MayOwe,
	/// A confirmed debt is listed, and no death, respawn or payment in part came after all
	/// of its crimes. [`Totals::doubts`] can still have reasons to doubt it.
	Owes,
}

/// Payments that can't be matched with the rows: for example, one that names nobody, or
/// one for all fines that is for less than is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Unmatched {
	/// How many there were.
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

/// The latest death or respawn. It takes nothing off the list, because no event says what
/// it paid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Death {
	/// `Died`, or the `Resurrect` after it. A `Resurrect` can also come without a death,
	/// for example when the commander surrenders.
	#[serde(flatten)]
	pub source: Source,
	/// `Option` of the `Resurrect`, such as `rebuy` or `handin`. `None` for a `Died`, or
	/// if the `Resurrect` states none.
	pub respawn_option: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
	/// Unconfirmed crimes are kept apart. The authorities don't know them yet.
	unconfirmed: bool,
	kind: DebtKind,
	jurisdiction: Jurisdiction,
}

/// The fines or the bounties of one jurisdiction. Its unconfirmed crimes have a row of
/// their own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DebtRow<'a> {
	/// Whether it is a bounty or a fine. In JSON this is `type`.
	#[serde(rename = "type")]
	pub kind: DebtKind,
	/// Whether `name` is a faction or a power.
	pub jurisdiction: JurisdictionKind,
	/// The faction or power, by the game's own name or symbol.
	pub name: &'a str,
	/// That name for display, in the language of the game. `None` if the game wrote no
	/// other text.
	pub display_name: Option<&'a str>,
	/// The game's ID of the faction or power. `None` if the events have none, as before
	/// game update 4.5. Text in JSON.
	#[serde(serialize_with = "optional_decimal")]
	pub id: Option<u64>,
	/// False while the authorities have not recorded the crimes, so that nothing is owed
	/// for them yet.
	pub confirmed: bool,
	/// The amount, in credits. `None` when a part of it is unknown.
	pub credits: Option<u64>,
	/// The part that is known, and `None` when nothing is.
	pub known_credits: Option<u64>,
	/// Whether the amounts can be off by a few credits. A broker adds a fee and rounds, so
	/// what is left after a payment in part is not exact.
	pub credits_are_estimated: bool,
	/// How many crimes are in it, including those too old to be listed and those that a
	/// payment in part may have covered.
	pub crimes: u64,
	/// The record of the latest crime listed for it. `None` if none is listed.
	pub latest_crime: Option<&'a Evidence>,
	/// The latest payment that left something, or may have. The game pays all debts of one
	/// kind to a jurisdiction at once, so the rest may not be owed. `None` if there was
	/// none.
	pub latest_payment: Option<&'a Evidence>,
	/// The latest death or respawn after a crime in this row. It may have paid the debt.
	/// `None` if there was none.
	pub death_since: Option<&'a Evidence>,
}

/// One crime whose fine or bounty is not known to be paid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CrimeRow<'a> {
	/// Whether it is about a bounty or a fine. In JSON this is `type`. A crime with both
	/// has a row for each.
	#[serde(rename = "type")]
	pub kind: DebtKind,
	/// Whether `name` is a faction or a power.
	pub jurisdiction: JurisdictionKind,
	/// The faction or power, as in [`DebtRow::name`].
	pub name: &'a str,
	/// That name for display, as in [`DebtRow::display_name`].
	pub display_name: Option<&'a str>,
	/// `CrimeType`, the game's symbol. `None` when it was not captured.
	pub crime: Option<&'a str>,
	/// The fine or bounty in credits. `None` is unknown, never zero.
	pub credits: Option<u64>,
	/// False while the authorities have not recorded it.
	pub confirmed: bool,
	/// The `CommitCrime` record, or the `CrimeConfirm` when no crime matches it.
	pub committed: &'a Evidence,
	/// The later `CrimeConfirm`, for a crime that was unconfirmed at first.
	pub confirmed_by: Option<&'a Evidence>,
	/// Whether a later death, respawn or payment in part may have paid it.
	pub may_be_paid: bool,
}

/// Crimes that the authorities have not recorded, and may never.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Unconfirmed {
	/// How many jurisdictions they concern.
	pub jurisdictions: usize,
	/// The fines or bounties for them together, in credits. `None` when a part is
	/// unknown.
	pub credits: Option<u64>,
	/// The part that is known. `None` when nothing is.
	pub known_credits: Option<u64>,
}

/// All debts of one kind. See [`CrimeDebts::totals`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Totals {
	/// What can be said about this kind. Read it first.
	pub standing: Standing,
	/// How many jurisdictions have a confirmed debt listed.
	pub jurisdictions: usize,
	/// The confirmed debts together, in credits. `None` when a part is unknown, also when
	/// no confirmed debt is listed and the standing is not [`Standing::Clean`].
	///
	/// A number is the sum of the rows. While there are `doubts`, more or less can be
	/// owed.
	pub credits: Option<u64>,
	/// The part of the confirmed debts that is known. `None` when nothing is.
	pub known_credits: Option<u64>,
	/// Whether a confirmed debt has [`DebtRow::credits_are_estimated`].
	pub credits_are_estimated: bool,
	/// Confirmed debts where [`DebtRow::credits`] is `None`.
	pub jurisdictions_with_unknown_credits: usize,
	/// The unconfirmed crimes, which `credits` leaves out. `None` if none are listed.
	pub unconfirmed: Option<Unconfirmed>,
	/// The commander reset, after which nothing was owed. `None` if there was none. A
	/// payment does not count, because it does not say what else is owed.
	pub settled_by: Option<Source>,
	/// Payments since then that the rows still include, because they can't be matched.
	/// `None` if there were none.
	pub unmatched_payments: Option<Unmatched>,
	/// Why the debts can differ from this. Empty when there is no known reason.
	///
	/// Later records that wait to be read are not a reason here, because the caller knows
	/// of them. JSON leaves this field out.
	#[serde(skip)]
	pub doubts: Vec<Doubt>,
}

/// The fines and bounties of one commander, as the events applied so far say.
///
/// See the [module documentation](self) for how to read it.
/// [`Commander::crime_debts`](crate::Commander::crime_debts) gives the one that a
/// [`Journal`](crate::Journal) maintains.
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
	/// Knows nothing yet, and keeps no more than the limits. [`CrimeDebts::default`] uses
	/// [`LIMITS`].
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
	///
	/// `sequence` is the [number of its record](crate#records-and-their-order). Apply the
	/// events in that order, which is not checked. An event with an unusable part is
	/// counted in [`Omissions::invalid_events`]. One without an `event` name counts as an
	/// [unreadable line](Self::unreadable_line).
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

	/// Counts a journal line that holds no readable event.
	///
	/// It may have been any of the events read here, so both kinds get
	/// [`Doubt::UnreadableLine`].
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

	/// A row for each kind and jurisdiction: the confirmed debts, then the unconfirmed
	/// crimes, which are not owed yet.
	///
	/// In both groups the bounties come before the fines, and then the largest known
	/// amount first.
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

	/// The crimes behind the rows of [`debts`](Self::debts), the latest first.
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

	/// The totals of one kind.
	///
	/// Pass `pending: true` if later records were received and not yet applied. An empty
	/// list does not mean that nothing is owed then, so the standing is
	/// [`Standing::NoKnownDebt`] instead of [`Standing::Clean`].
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

	/// The latest death or respawn. `None` if there was none since everything was last
	/// cleared.
	#[must_use]
	pub fn last_death(&self) -> Option<&Death> {
		self.last_death.as_ref()
	}

	/// What was left out or could not be read.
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
