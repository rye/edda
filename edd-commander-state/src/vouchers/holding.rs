//! The amounts that voucher events state, and what is held of them.
use crate::Evidence;
use crate::fields::{credits, label};
use serde::Serialize;
use serde_json::Value;

/// The kinds of vouchers that are followed. The game has others, for example for trade,
/// which are ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoucherKind {
	/// For example for destroying a wanted ship or a skimmer. Earned with `Bounty`.
	Bounty,
	/// For a fight on the side of a faction. Earned with `FactionKillBond` or
	/// `CapShipBond`.
	CombatBond,
}

impl VoucherKind {
	/// Both kinds.
	pub const ALL: [Self; 2] = [Self::Bounty, Self::CombatBond];

	/// The kind that a `Type` of `RedeemVoucher` names. The game has others, for
	/// example for trade. Their case differs between the game and its manual.
	pub(super) fn of_type(name: &str) -> Option<Self> {
		if name.eq_ignore_ascii_case("bounty") {
			Some(Self::Bounty)
		} else if name.eq_ignore_ascii_case("CombatBond") {
			Some(Self::CombatBond)
		} else {
			None
		}
	}
}

/// What one faction owes for vouchers of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Holding {
	/// The game's own text for the faction, when it has one.
	pub(super) faction_name: Option<String>,
	/// The part that is known. All of it when `complete`.
	known: Option<u64>,
	/// Whether every award and redemption stated its amount.
	complete: bool,
	/// How far `known` can be off, because brokers round what they pay.
	slack: u64,
	pub(super) first_award: Evidence,
	pub(super) latest_award: Evidence,
	/// The latest redemption that left something.
	pub(super) latest_redemption: Option<Evidence>,
}

/// What a redemption did to a holding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Redeemed {
	/// Something is left, or may be.
	InPart,
	InFull,
	/// It paid for more than was held.
	Beyond,
}

impl Holding {
	pub(super) fn new(evidence: Evidence) -> Self {
		Self {
			faction_name: None,
			known: None,
			complete: true,
			slack: 0,
			latest_award: evidence.clone(),
			first_award: evidence,
			latest_redemption: None,
		}
	}

	pub(super) fn award(&mut self, award: Award, evidence: Evidence) {
		let sum = award
			.credits
			.and_then(|credits| self.known.unwrap_or(0).checked_add(credits));
		self.complete &= sum.is_some();
		self.known = sum.or(self.known);
		self.faction_name = award.faction_name.or(self.faction_name.take());
		self.latest_award = evidence;
	}

	pub(super) fn redeem(&mut self, worth: Option<Worth>, evidence: &Evidence) -> Redeemed {
		self.latest_redemption = Some(evidence.clone());
		let Some(worth) = worth else {
			self.known = None;
			self.complete = false;
			return Redeemed::InPart;
		};
		let slack = self.slack.saturating_add(worth.slack);
		let known = self.known.unwrap_or(0);
		if self.complete {
			if known.abs_diff(worth.credits) <= slack {
				return Redeemed::InFull;
			}
			if known < worth.credits {
				return Redeemed::Beyond;
			}
		}
		// Of an incomplete holding, the unknown part can cover the rest.
		self.known = known
			.checked_sub(worth.credits)
			.filter(|credits| *credits > 0);
		self.slack = slack;
		Redeemed::InPart
	}

	/// `None` when a part of it is unknown.
	pub(super) fn credits(&self) -> Option<u64> {
		self.known.filter(|_| self.complete)
	}

	pub(super) fn known_credits(&self) -> Option<u64> {
		self.known
	}

	pub(super) fn is_estimated(&self) -> bool {
		self.slack > 0 && self.known.is_some()
	}
}

/// What one event awards for one faction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Award {
	pub(super) faction: String,
	faction_name: Option<String>,
	/// `None` is unknown, never zero.
	credits: Option<u64>,
}

/// The parts of an event that could be used, and whether that was all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Usable<T> {
	pub(super) parts: Vec<T>,
	pub(super) whole: bool,
}

/// The awards in a `Bounty`. One for a skimmer names its only faction beside
/// the event instead of in `Rewards`.
pub(super) fn bounty(event: &Value) -> Usable<Award> {
	match &event["Rewards"] {
		Value::Null => awards([event], "Faction", &Value::Null),
		Value::Array(rows) => awards(rows, "Faction", &event["TotalReward"]),
		_ => Usable {
			parts: Vec::new(),
			whole: false,
		},
	}
}

/// The award in a `FactionKillBond` or `CapShipBond`.
pub(super) fn bond(event: &Value) -> Usable<Award> {
	awards([event], "AwardingFaction", &Value::Null)
}

fn awards<'a>(
	rows: impl IntoIterator<Item = &'a Value>,
	faction: &str,
	total: &Value,
) -> Usable<Award> {
	let mut whole = true;
	let mut sum = Some(0_u64);
	let mut parts = Vec::new();
	for row in rows {
		let reward = credits(&row["Reward"]);
		sum = sum
			.zip(reward)
			.and_then(|(sum, reward)| sum.checked_add(reward));
		if reward == Some(0) {
			continue;
		}
		whole &= reward.is_some();
		if let Some(name) = label(row, faction) {
			parts.push(Award {
				faction: name,
				faction_name: label(row, &format!("{faction}_Localised")),
				credits: reward,
			});
		} else {
			whole = false;
		}
	}
	if !total.is_null() && sum != credits(total) {
		whole = false;
		// The event contradicts itself, so no amount in it is known.
		if sum.is_some() && credits(total).is_some() {
			for part in &mut parts {
				part.credits = None;
			}
		}
	}
	Usable { parts, whole }
}

/// What the vouchers handed in were worth before the broker's cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Worth {
	pub(super) credits: u64,
	/// How far the broker's rounding can put it off.
	slack: u64,
}

/// What one event redeems of one faction's vouchers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Redemption {
	/// Brokers can leave it blank.
	pub(super) faction: Option<String>,
	/// `None` is unknown, never zero.
	pub(super) worth: Option<Worth>,
}

/// The game's manual calls `Amount` what was received after the broker's fee,
/// and doesn't say which side of it the amounts by faction are on. Their sum
/// tells. When it fits neither side, no amount by faction is known.
pub(super) fn redemptions(event: &Value) -> Usable<Redemption> {
	let total = &event["Amount"];
	let stated: Vec<(Option<String>, Option<u64>)> = match &event["Factions"] {
		Value::Array(rows) if !rows.is_empty() => rows
			.iter()
			.map(|row| (label(row, "Faction"), credits(&row["Amount"])))
			.collect(),
		Value::Null | Value::Array(_) => vec![(label(event, "Faction"), credits(total))],
		_ => {
			return Usable {
				parts: Vec::new(),
				whole: false,
			};
		}
	};
	let rate = Rate::of(event);
	let sum = stated
		.iter()
		.try_fold(0_u64, |sum, (_, amount)| sum.checked_add((*amount)?));
	let worth = match (rate, sum, credits(total)) {
		(Some(rate), Some(sum), Some(total)) if sum == total => Some(rate),
		(Some(rate), Some(sum), Some(total)) => rate
			.leaves(sum)
			.is_some_and(|paid| paid.abs_diff(total) <= stated.len() as u64)
			.then_some(Rate::FULL),
		(Some(Rate::FULL), _, _) => Some(Rate::FULL),
		_ => None,
	};
	let whole = worth.is_some() && sum.is_some() && (total.is_null() || credits(total).is_some());
	let parts = stated
		.into_iter()
		.filter(|(_, amount)| *amount != Some(0))
		.map(|(faction, amount)| Redemption {
			faction,
			worth: worth.zip(amount).and_then(|(rate, paid)| rate.worth(paid)),
		})
		.collect();
	Usable { parts, whole }
}

/// How many millionths of a voucher the commander receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rate(u64);

impl Rate {
	const FULL: Self = Self(1_000_000);

	/// `None` when `BrokerPercentage` is there but unusable. The manual gives no
	/// unit; its examples are like 25.0.
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "checked to be between 0 and 1,000,000"
	)]
	fn of(event: &Value) -> Option<Self> {
		if event["BrokerPercentage"].is_null() {
			return Some(Self::FULL);
		}
		let percent = event["BrokerPercentage"].as_f64()?;
		(0.0..100.0)
			.contains(&percent)
			.then(|| Self(((100.0 - percent) * 10_000.0).round() as u64))
			.filter(|rate| rate.0 > 0)
	}

	fn leaves(self, worth: u64) -> Option<u64> {
		let paid = u128::from(worth) * u128::from(self.0) / u128::from(Self::FULL.0);
		u64::try_from(paid).ok()
	}

	fn worth(self, paid: u64) -> Option<Worth> {
		if self == Self::FULL {
			return Some(Worth {
				credits: paid,
				slack: 0,
			});
		}
		let rate = u128::from(self.0);
		let worth = (u128::from(paid) * u128::from(Self::FULL.0) + rate / 2) / rate;
		Some(Worth {
			credits: u64::try_from(worth).ok()?,
			slack: Self::FULL.0.div_ceil(self.0),
		})
	}
}
