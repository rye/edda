//! Bounty vouchers and combat bonds that the commander has not redeemed, and
//! the ones that deaths may have cost.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! No event lists the vouchers held, so the amounts are awards minus
//! redemptions. Only a new commander, or for bounties the loss of the ship,
//! settles what is held. Until then a missed record stays a [`Doubt`].
mod holding;
#[cfg(test)]
mod tests;

use crate::event::{Owner, starts_over};
use crate::fields::label;
use crate::vehicle::ship_was_lost;
use crate::{Evidence, Source, Vehicle};
pub use holding::VoucherKind;
use holding::{Award, Holding, Redeemed, Redemption, Usable, Worth};
use serde::Serialize;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Factions with held vouchers, counted once for each kind.
	pub held: usize,
	/// Only the latest deaths that took vouchers are kept.
	pub losses: usize,
	/// Rows kept for all deaths together. The latest death keeps all of its own.
	pub lost: usize,
}

pub const LIMITS: Limits = Limits {
	held: 1_024,
	losses: 32,
	lost: 2_048,
};

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Awards by a faction that did not fit the bound.
	pub awards: u64,
	/// Deaths older than the ones kept.
	pub older_losses: u64,
	/// Events with a part too malformed to use. The rest of them counts.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// Why the vouchers held can differ from what is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Doubt {
	/// Vouchers from before the first record are unknown.
	StartUnknown,
	/// A line could not be read. It may have been any event.
	UnreadableLine,
	/// A voucher event had a part that could not be used.
	MalformedEvent,
	/// An award did not fit the bound.
	LimitReached,
	/// A redemption named no faction, so the rows still include it.
	RedeemedWithoutFaction,
	/// A redemption paid for more than was held. An award is missing, or the
	/// game added a bonus.
	RedeemedMoreThanKnown,
	/// A death took vouchers off the list, and may not have cost them.
	UncertainDeath,
}

impl Doubt {
	/// Whether a voucher that is listed may be gone already.
	fn is_about_listed(self) -> bool {
		matches!(
			self,
			Self::UnreadableLine | Self::MalformedEvent | Self::RedeemedWithoutFaction
		)
	}
}

/// Redemptions that named no faction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Unnamed {
	pub redemptions: u64,
	/// What the vouchers were worth. `None` when one amount is unknown.
	pub credits: Option<u64>,
}

/// What is known of all vouchers of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Book {
	doubts: BTreeSet<Doubt>,
	settled_by: Option<Source>,
	unnamed: Option<Unnamed>,
}

impl Default for Book {
	fn default() -> Self {
		Self {
			doubts: BTreeSet::from([Doubt::StartUnknown]),
			settled_by: None,
			unnamed: None,
		}
	}
}

impl Book {
	/// Nothing is held after this event.
	fn settled(by: Source) -> Self {
		Self {
			doubts: BTreeSet::new(),
			settled_by: Some(by),
			unnamed: None,
		}
	}

	fn redeem_unnamed(&mut self, worth: Option<Worth>) {
		self.doubts.insert(Doubt::RedeemedWithoutFaction);
		let before = self.unnamed.unwrap_or(Unnamed {
			redemptions: 0,
			credits: Some(0),
		});
		self.unnamed = Some(Unnamed {
			redemptions: before.redemptions + 1,
			credits: before
				.credits
				.zip(worth)
				.and_then(|(before, worth)| before.checked_add(worth.credits)),
		});
	}
}

/// What a death was taken to cost. Player reports, not an official rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathRule {
	/// The ship was lost with all bounty vouchers. Combat bonds may be kept.
	BountiesLost,
	/// On foot, in an SRV or unclear. Any voucher may be kept.
	PossiblyLost,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Death {
	/// The `Died` record.
	pub evidence: Evidence,
	pub vehicle: Vehicle,
	pub rule: DeathRule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lost {
	holding: Holding,
	/// The first later redemption that paid for more than was held.
	redeemed_later: Option<Evidence>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Loss {
	death: Death,
	/// Whether a listed bounty may have been gone before the death.
	bounties_in_doubt: bool,
	rows: BTreeMap<Key, Lost>,
}

/// Kept between `Died` and `Resurrect`, which can correct the rule.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Awaiting {
	/// The bounties as they are when the death may not have cost them.
	bounties: Book,
	missed_line: bool,
}

type Key = (VoucherKind, String);

/// The credits of one faction's vouchers of one kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VoucherRow<'a> {
	#[serde(rename = "type")]
	pub kind: VoucherKind,
	pub faction: &'a str,
	/// For display only, in the game's language.
	pub faction_name: Option<&'a str>,
	/// `None` when a part of it is unknown.
	pub credits: Option<u64>,
	/// The part that is known, and `None` when nothing is.
	pub known_credits: Option<u64>,
	/// A broker's rounding can put the amount off by a few credits.
	pub credits_are_estimated: bool,
	pub first_award: &'a Evidence,
	pub latest_award: &'a Evidence,
	/// The latest redemption that left something.
	pub latest_redemption: Option<&'a Evidence>,
}

/// Vouchers taken off the list at a death.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LostRow<'a> {
	/// The `Died` record.
	pub lost: &'a Evidence,
	/// False when the death may not have cost them, or when they may have been
	/// redeemed before it.
	pub loss_is_certain: bool,
	/// A later redemption for this faction paid for more than was held then, so
	/// these vouchers may not have been lost.
	pub redeemed_later: Option<&'a Evidence>,
	#[serde(flatten)]
	pub row: VoucherRow<'a>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Totals {
	pub factions: usize,
	/// `None` when a part is unknown, also when nothing is listed and the
	/// journal doesn't say that nothing is held.
	pub credits: Option<u64>,
	/// The part that is known, and `None` when nothing is.
	pub known_credits: Option<u64>,
	pub credits_are_estimated: bool,
	pub factions_with_unknown_credits: usize,
	/// The event after which nothing was held.
	pub settled_by: Option<Source>,
	/// Redemptions since then that the rows still include.
	pub redeemed_without_faction: Option<Unnamed>,
	/// Empty when nothing known is missing.
	#[serde(skip)]
	pub doubts: Vec<Doubt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vouchers {
	limits: Limits,
	owner: Owner,
	held: BTreeMap<Key, Holding>,
	bounties: Book,
	combat_bonds: Book,
	/// The latest one last. Only deaths that took something off the list.
	losses: VecDeque<Loss>,
	last_death: Option<Death>,
	vehicle: Vehicle,
	awaiting_resurrect: Option<Awaiting>,
	omissions: Omissions,
}

impl Default for Vouchers {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl Vouchers {
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			owner: Owner::default(),
			held: BTreeMap::new(),
			bounties: Book::default(),
			combat_bonds: Book::default(),
			losses: VecDeque::new(),
			last_death: None,
			vehicle: Vehicle::default(),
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
			// This commander may hold vouchers from before the last one.
			let owner = std::mem::take(&mut self.owner);
			*self = Self {
				owner,
				..Self::with_limits(self.limits)
			};
		}
		let evidence = || Evidence::new(event, sequence);
		let awaiting = match kind {
			"Bounty" => {
				self.award(VoucherKind::Bounty, holding::bounty(event), &evidence());
				None
			}
			"FactionKillBond" | "CapShipBond" => {
				self.award(VoucherKind::CombatBond, holding::bond(event), &evidence());
				None
			}
			"RedeemVoucher" => {
				self.redeem(event, &evidence());
				None
			}
			"Died" => Some(self.die(evidence())),
			"Resurrect" => {
				self.resurrect(event["Option"].as_str());
				None
			}
			kind if Vehicle::is_reported_by(kind) => {
				self.vehicle = self.vehicle.after(kind, event);
				None
			}
			// Another commander starts with nothing. This is no loss.
			kind if starts_over(kind) => {
				let book = Book::settled(Source::new(kind, event, sequence));
				*self = Self {
					bounties: book.clone(),
					combat_bonds: book,
					..Self::with_limits(self.limits)
				};
				None
			}
			_ => return,
		};
		self.awaiting_resurrect = awaiting;
	}

	/// Counts a journal line that holds no readable event. It may have been any
	/// of the events read here.
	pub fn unreadable_line(&mut self) {
		self.omissions.unreadable_lines += 1;
		self.doubt_all(Doubt::UnreadableLine);
		if let Some(awaiting) = &mut self.awaiting_resurrect {
			awaiting.bounties.doubts.insert(Doubt::UnreadableLine);
			awaiting.missed_line = true;
		}
	}

	fn book(&self, kind: VoucherKind) -> &Book {
		match kind {
			VoucherKind::Bounty => &self.bounties,
			VoucherKind::CombatBond => &self.combat_bonds,
		}
	}

	fn book_mut(&mut self, kind: VoucherKind) -> &mut Book {
		match kind {
			VoucherKind::Bounty => &mut self.bounties,
			VoucherKind::CombatBond => &mut self.combat_bonds,
		}
	}

	fn doubt(&mut self, kind: VoucherKind, doubt: Doubt) {
		self.book_mut(kind).doubts.insert(doubt);
	}

	fn doubt_all(&mut self, doubt: Doubt) {
		for kind in VoucherKind::ALL {
			self.doubt(kind, doubt);
		}
	}

	fn award(&mut self, kind: VoucherKind, awards: Usable<Award>, evidence: &Evidence) {
		if !awards.whole {
			self.omissions.invalid_events += 1;
			self.doubt(kind, Doubt::MalformedEvent);
		}
		for award in awards.parts {
			let key = (kind, award.faction.clone());
			if !self.held.contains_key(&key) && self.held.len() >= self.limits.held {
				self.omissions.awards += 1;
				self.doubt(kind, Doubt::LimitReached);
				continue;
			}
			self.held
				.entry(key)
				.or_insert_with(|| Holding::new(evidence.clone()))
				.award(award, evidence.clone());
		}
	}

	fn redeem(&mut self, event: &Value, evidence: &Evidence) {
		let Some(name) = label(event, "Type") else {
			// It may have been about either kind.
			self.omissions.invalid_events += 1;
			self.doubt_all(Doubt::MalformedEvent);
			return;
		};
		let Some(kind) = VoucherKind::of_type(&name) else {
			return;
		};
		let redemptions = holding::redemptions(event);
		if !redemptions.whole {
			self.omissions.invalid_events += 1;
			self.doubt(kind, Doubt::MalformedEvent);
		}
		for Redemption { faction, worth } in redemptions.parts {
			let Some(faction) = faction else {
				self.book_mut(kind).redeem_unnamed(worth);
				continue;
			};
			let key = (kind, faction);
			let redeemed = self
				.held
				.get_mut(&key)
				.map_or(Redeemed::Beyond, |held| held.redeem(worth, evidence));
			if redeemed == Redeemed::InPart {
				continue;
			}
			self.held.remove(&key);
			if redeemed == Redeemed::Beyond {
				self.doubt(kind, Doubt::RedeemedMoreThanKnown);
				self.question_losses(&key, evidence);
			}
		}
	}

	/// Marks the vouchers that uncertain deaths took off the list. This
	/// redemption may have been for them.
	fn question_losses(&mut self, key: &Key, evidence: &Evidence) {
		let settled = self
			.book(key.0)
			.settled_by
			.as_ref()
			.map(|source| source.evidence.sequence);
		for loss in &mut self.losses {
			if Some(loss.death.evidence.sequence) > settled
				&& let Some(lost) = loss.rows.get_mut(key)
			{
				lost.redeemed_later.get_or_insert_with(|| evidence.clone());
			}
		}
	}

	fn die(&mut self, evidence: Evidence) -> Awaiting {
		let bounties_in_doubt = self.bounties.doubts.iter().any(|d| d.is_about_listed());
		let rows: BTreeMap<_, _> = std::mem::take(&mut self.held)
			.into_iter()
			.map(|(key, holding)| {
				let lost = Lost {
					holding,
					redeemed_later: None,
				};
				(key, lost)
			})
			.collect();
		for kind in VoucherKind::ALL {
			// Without a voucher, this death leaves nothing unclear.
			if rows.keys().any(|key| key.0 == kind) {
				self.doubt(kind, Doubt::UncertainDeath);
			}
		}
		let vehicle = std::mem::take(&mut self.vehicle);
		let death = Death {
			evidence,
			vehicle,
			rule: DeathRule::PossiblyLost,
		};
		self.last_death = Some(death.clone());
		if !rows.is_empty() {
			self.losses.push_back(Loss {
				death,
				bounties_in_doubt,
				rows,
			});
			self.trim_losses();
		}
		let awaiting = Awaiting {
			bounties: self.bounties.clone(),
			missed_line: false,
		};
		if vehicle == Vehicle::Ship {
			self.lose_bounties();
		}
		awaiting
	}

	/// The ship was lost at the last death, so no bounty is held after it.
	fn lose_bounties(&mut self) {
		self.set_rule(DeathRule::BountiesLost);
		if let Some(death) = &self.last_death {
			self.bounties = Book::settled(Source {
				event: "Died".to_owned(),
				evidence: death.evidence.clone(),
			});
		}
	}

	fn set_rule(&mut self, rule: DeathRule) {
		let Some(death) = &mut self.last_death else {
			return;
		};
		death.rule = rule;
		if let Some(loss) = self.losses.back_mut()
			&& loss.death.evidence == death.evidence
		{
			loss.death.rule = rule;
		}
	}

	/// The way back into the game can confirm or contradict a lost ship.
	fn resurrect(&mut self, option: Option<&str>) {
		let Some((awaiting, option)) = self.awaiting_resurrect.take().zip(option) else {
			return;
		};
		let Some(death) = &self.last_death else {
			return;
		};
		match (death.rule, death.vehicle) {
			(DeathRule::BountiesLost, _) if !ship_was_lost(option) => {
				self.set_rule(DeathRule::PossiblyLost);
				self.bounties = awaiting.bounties;
			}
			(DeathRule::PossiblyLost, Vehicle::Unknown) if ship_was_lost(option) => {
				self.lose_bounties();
				if awaiting.missed_line {
					self.doubt(VoucherKind::Bounty, Doubt::UnreadableLine);
				}
			}
			_ => {}
		}
	}

	fn trim_losses(&mut self) {
		while self.losses.len() > 1
			&& (self.losses.len() > self.limits.losses
				|| self
					.losses
					.iter()
					.map(|loss| loss.rows.len())
					.sum::<usize>()
					> self.limits.lost)
		{
			self.losses.pop_front();
			self.omissions.older_losses += 1;
		}
	}

	/// Vouchers that are not redeemed: bounties before bonds, the largest known
	/// amount first.
	#[must_use]
	pub fn held(&self) -> Vec<VoucherRow<'_>> {
		let mut rows: Vec<_> = self.held.iter().map(voucher_row).collect();
		rows.sort_by_key(|row| (row.kind, Reverse(row.known_credits)));
		rows
	}

	/// Vouchers taken off the list at deaths, the latest death first.
	#[must_use]
	pub fn lost(&self) -> Vec<LostRow<'_>> {
		self.losses
			.iter()
			.rev()
			.flat_map(|loss| {
				let bounties_lost =
					loss.death.rule == DeathRule::BountiesLost && !loss.bounties_in_doubt;
				loss.rows.iter().map(move |(key, lost)| LostRow {
					lost: &loss.death.evidence,
					loss_is_certain: bounties_lost && key.0 == VoucherKind::Bounty,
					redeemed_later: lost.redeemed_later.as_ref(),
					row: voucher_row((key, &lost.holding)),
				})
			})
			.collect()
	}

	/// The totals of one kind. `pending` means that later records were not read,
	/// so that an empty list doesn't mean that nothing is held.
	#[must_use]
	pub fn totals(&self, kind: VoucherKind, pending: bool) -> Totals {
		let rows: Vec<_> = self
			.held
			.iter()
			.filter(|(key, _)| key.0 == kind)
			.map(|(_, holding)| holding)
			.collect();
		let unknown = rows.iter().filter(|row| row.credits().is_none()).count();
		let book = self.book(kind);
		let nothing_is_certain = rows.is_empty() && !pending && book.doubts.is_empty();
		let known = rows.iter().any(|row| row.known_credits().is_some());
		Totals {
			factions: rows.len(),
			credits: (nothing_is_certain || (!rows.is_empty() && unknown == 0))
				.then(|| sum(rows.iter().map(|row| row.credits())))
				.flatten(),
			known_credits: (nothing_is_certain || known)
				.then(|| sum(rows.iter().map(|row| row.known_credits())))
				.flatten(),
			credits_are_estimated: rows.iter().any(|row| row.is_estimated()),
			factions_with_unknown_credits: unknown,
			settled_by: book.settled_by.clone(),
			redeemed_without_faction: book.unnamed,
			doubts: book.doubts.iter().copied().collect(),
		}
	}

	/// The latest death and the rule applied to it, also when no voucher was
	/// known to be held.
	#[must_use]
	pub fn last_death(&self) -> Option<&Death> {
		self.last_death.as_ref()
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

/// Adds the amounts that are known. `None` when the sum doesn't fit.
fn sum(amounts: impl Iterator<Item = Option<u64>>) -> Option<u64> {
	amounts.flatten().try_fold(0, u64::checked_add)
}

fn voucher_row<'a>((key, holding): (&'a Key, &'a Holding)) -> VoucherRow<'a> {
	VoucherRow {
		kind: key.0,
		faction: &key.1,
		faction_name: holding.faction_name.as_deref(),
		credits: holding.credits(),
		known_credits: holding.known_credits(),
		credits_are_estimated: holding.is_estimated(),
		first_award: &holding.first_award,
		latest_award: &holding.latest_award,
		latest_redemption: holding.latest_redemption.as_ref(),
	}
}
