//! The amounts that crime and payment events state, and what is owed of them.
use crate::Evidence;
use crate::fields::{credits, label};
use serde::Serialize;
use serde_json::Value;

/// The kinds of debt. They are kept apart, also for the same jurisdiction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DebtKind {
	/// A price on the commander's head.
	Bounty,
	/// A penalty for a lesser crime.
	Fine,
}

impl DebtKind {
	/// Both kinds.
	pub const ALL: [Self; 2] = [Self::Bounty, Self::Fine];
}

/// Who can record a crime. Since game update 4.5 a power can too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JurisdictionKind {
	/// A minor faction.
	Faction,
	/// A Powerplay power.
	Power,
}

/// Whom a debt is owed to, by the game's own name or symbol.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Jurisdiction {
	pub(super) kind: JurisdictionKind,
	pub(super) name: String,
}

/// What one event states for one jurisdiction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
	pub(super) jurisdiction: Jurisdiction,
	pub(super) display_name: Option<String>,
	pub(super) id: Option<u64>,
	/// Crimes from before update 4.5 don't say, and were always on the record.
	pub(super) confirmed: bool,
	/// Without the ones that are zero. `None` is unknown, never zero.
	pub(super) amounts: Vec<(DebtKind, Option<u64>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entries {
	pub(super) usable: Vec<Entry>,
	/// Whether a part could not be used, so that not even its jurisdiction or
	/// kind of debt is known.
	pub(super) lost_some: bool,
}

impl Entries {
	/// The fines and bounties in an event, by the names of their fields.
	/// `Jurisdictions` came with update 4.5. Before it, a crime named one faction
	/// beside the event.
	pub(super) fn new(event: &Value, fields: [(DebtKind, &str); 2]) -> Self {
		match &event["Jurisdictions"] {
			Value::Array(rows) => Self::of(rows, "Name", fields),
			Value::Null => Self::of([event], "Faction", fields),
			_ => Self {
				usable: Vec::new(),
				lost_some: true,
			},
		}
	}

	fn of<'a>(
		rows: impl IntoIterator<Item = &'a Value>,
		name: &str,
		fields: [(DebtKind, &str); 2],
	) -> Self {
		let mut entries = Self {
			usable: Vec::new(),
			lost_some: false,
		};
		for row in rows {
			let stated: Vec<_> = fields
				.into_iter()
				.filter(|(_, field)| !row[*field].is_null())
				.map(|(kind, field)| (kind, credits(&row[field])))
				.collect();
			let any_stated = !stated.is_empty();
			let amounts: Vec<_> = stated
				.into_iter()
				.filter(|(_, amount)| *amount != Some(0))
				.collect();
			if any_stated && amounts.is_empty() {
				continue;
			}
			let kind = match row["Type"].as_str() {
				Some("Power") => Some(JurisdictionKind::Power),
				Some("Faction") => Some(JurisdictionKind::Faction),
				_ if row["Type"].is_null() => Some(JurisdictionKind::Faction),
				_ => None,
			};
			let Some((kind, name_text)) = kind.zip(label(row, name)).filter(|_| any_stated) else {
				entries.lost_some = true;
				continue;
			};
			entries.usable.push(Entry {
				jurisdiction: Jurisdiction {
					kind,
					name: name_text,
				},
				display_name: label(row, &format!("{name}_Localised")),
				id: row["FactionID"].as_u64().or(row["PowerID"].as_u64()),
				confirmed: row["Confirmed"].as_bool() != Some(false),
				amounts,
			});
		}
		entries
	}

	/// Whether every part and amount could be used.
	pub(super) fn are_whole(&self) -> bool {
		!self.lost_some
			&& self
				.usable
				.iter()
				.flat_map(|entry| &entry.amounts)
				.all(|(_, amount)| amount.is_some())
	}
}

/// How much debt a payment is for, without a broker's fee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Paid {
	pub(super) credits: u64,
	/// How far the broker's rounding can put it off.
	pub(super) slack: u64,
}

impl Paid {
	pub(super) fn exactly(credits: u64) -> Self {
		Self { credits, slack: 0 }
	}

	/// What `PayFines` or `PayBounties` paid of the debt. The game's manual calls
	/// `Amount` the total "including any broker fee", so with a
	/// `BrokerPercentage` of 25 a payment of 1,250 is for a debt of 1,000.
	/// `None` when either is unusable.
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "checked to be between 0 and 10,000,000"
	)]
	pub(super) fn of(event: &Value) -> Option<Self> {
		const WHOLE: u64 = 1_000_000;
		let amount = credits(&event["Amount"])?;
		if event["BrokerPercentage"].is_null() {
			return Some(Self::exactly(amount));
		}
		let percent = event["BrokerPercentage"]
			.as_f64()
			.filter(|percent| (0.0..=900.0).contains(percent))?;
		let rate = ((100.0 + percent) * 10_000.0).round() as u64;
		if rate == WHOLE {
			return Some(Self::exactly(amount));
		}
		let debt =
			(u128::from(amount) * u128::from(WHOLE) + u128::from(rate / 2)) / u128::from(rate);
		Some(Self {
			credits: u64::try_from(debt).ok()?,
			slack: 1,
		})
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Crime {
	/// `CrimeType`. `None` when only a later `CrimeConfirm` is known.
	pub(super) symbol: Option<String>,
	pub(super) credits: Option<u64>,
	pub(super) evidence: Evidence,
	/// The later `CrimeConfirm` that put it on the record.
	pub(super) confirmed_by: Option<Evidence>,
}

impl Crime {
	/// The last record that states the debt.
	fn stated_at(&self) -> u64 {
		self.confirmed_by
			.as_ref()
			.unwrap_or(&self.evidence)
			.sequence
	}

	/// Whether something after it may have paid it.
	pub(super) fn is_before(&self, later: Option<&Evidence>) -> bool {
		later.is_some_and(|later| later.sequence > self.stated_at())
	}
}

/// What is owed of one kind to one jurisdiction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Debt {
	/// The game's own text for the jurisdiction, when it has one.
	pub(super) display_name: Option<String>,
	pub(super) id: Option<u64>,
	/// The part that is known. All of it when `complete`.
	known: Option<u64>,
	/// Whether every crime and payment stated its amount.
	complete: bool,
	/// How far `known` can be off, because brokers round what they charge.
	slack: u64,
	/// In journal order.
	pub(super) crimes: Vec<Crime>,
	/// Crimes that count in the amount and did not fit in `crimes`.
	pub(super) older_crimes: u64,
	/// The latest payment that left something.
	pub(super) latest_payment: Option<Evidence>,
	/// The latest death or respawn since the oldest part of it.
	pub(super) death_since: Option<Evidence>,
}

/// What a payment did to a debt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
	/// Something is left, or may be.
	InPart,
	InFull,
	/// It was for more than is known, by this much.
	Beyond(Paid),
}

impl Debt {
	pub(super) fn new() -> Self {
		Self {
			display_name: None,
			id: None,
			known: None,
			complete: true,
			slack: 0,
			crimes: Vec::new(),
			older_crimes: 0,
			latest_payment: None,
			death_since: None,
		}
	}

	/// Adds one amount and the crimes that it is for, and keeps the latest `kept`
	/// crimes.
	pub(super) fn add(&mut self, credits: Option<u64>, crimes: Vec<Crime>, kept: usize) {
		let sum = credits.and_then(|credits| self.known.unwrap_or(0).checked_add(credits));
		self.complete &= sum.is_some();
		self.known = sum.or(self.known);
		self.crimes.extend(crimes);
		self.crimes.sort_by_key(|crime| crime.evidence.sequence);
		let excess = self.crimes.len().saturating_sub(kept);
		self.crimes.drain(..excess);
		self.older_crimes += excess as u64;
	}

	/// Takes a payment off the amount. The game pays all debts of a kind to a
	/// jurisdiction at once, so a payment that covers the known part of an
	/// incomplete debt covers the rest too.
	pub(super) fn pay(&mut self, paid: Option<Paid>) -> Outcome {
		let Some(paid) = paid else {
			self.known = None;
			self.complete = false;
			return Outcome::InPart;
		};
		let slack = self.slack.saturating_add(paid.slack);
		let known = self.known.unwrap_or(0);
		if paid.credits.saturating_add(slack) < known {
			self.known = Some(known - paid.credits);
			self.slack = slack;
			return Outcome::InPart;
		}
		if self.complete && paid.credits > known.saturating_add(slack) {
			return Outcome::Beyond(Paid {
				credits: paid.credits - known,
				slack,
			});
		}
		Outcome::InFull
	}

	/// Removes the latest crimes when their amounts add up to exactly this one.
	/// Unconfirmed crimes can lapse without a record, so the latest are the
	/// likely ones to be confirmed. Empty when no such crimes are found.
	pub(super) fn take_latest(&mut self, credits: u64) -> Vec<Crime> {
		let mut sum = 0_u64;
		for start in (1..self.crimes.len()).rev() {
			let Some(next) = self.crimes[start]
				.credits
				.and_then(|credits| sum.checked_add(credits))
			else {
				break;
			};
			sum = next;
			if sum == credits {
				return self.crimes.split_off(start);
			}
			if sum > credits {
				break;
			}
		}
		Vec::new()
	}

	/// `None` when a part of it is unknown.
	pub(super) fn credits(&self) -> Option<u64> {
		self.known.filter(|_| self.complete)
	}

	pub(super) fn known_credits(&self) -> Option<u64> {
		self.known
	}

	pub(super) fn slack(&self) -> u64 {
		self.slack
	}

	pub(super) fn is_estimated(&self) -> bool {
		self.slack > 0 && self.known.is_some()
	}

	/// Whether a death or an earlier payment came after every crime in it, so
	/// that nothing may be left.
	pub(super) fn may_be_paid(&self) -> bool {
		self.crimes.iter().all(|crime| {
			crime.is_before(self.latest_payment.as_ref())
				|| crime.is_before(self.death_since.as_ref())
		})
	}
}
