//! Who the commander is, the credits and the game mode at the last game start,
//! and the lifetime totals that the game keeps.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! The game writes `Commander`, `LoadGame` and `Statistics` when a game starts,
//! so each is as old as that start. Later events are never added to the credits:
//! the journal doesn't state every payment.
//!
//! This state never keeps the player ID in these events. The stored journal has it.
#[cfg(test)]
mod tests;

use crate::Source;
use crate::event::starts_over;
use crate::fields::{credits, label};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Counts since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events too malformed to use. They changed nothing.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// The credits in the last `LoadGame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Credits {
	pub balance: u64,
	/// `None` when the event left it out.
	pub loan: Option<u64>,
}

/// One lifetime total.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Total {
	Whole(u64),
	/// An amount with a fraction. The game writes some credits this way, such as
	/// `Bounty_Hunting_Profit`.
	Decimal(f64),
}

/// How a total is written in `Statistics`.
#[derive(Clone, Copy, Debug)]
enum Kind {
	/// How many, or whole seconds. A fraction is unusable.
	Count,
	/// Credits or a distance. The journal documentation doesn't say which of
	/// them can have a fraction, so each can.
	Amount,
}
use Kind::{Amount, Count};

/// A total: its name here, its section and name in `Statistics`, and its kind.
type Field = (&'static str, &'static str, &'static str, Kind);

/// The totals that are read, by the section they are answered in.
const TOTALS: &[(&str, &[Field])] = &[
	(
		"wealth",
		&[
			("current_wealth", "Bank_Account", "Current_Wealth", Amount),
			("spent_on_ships", "Bank_Account", "Spent_On_Ships", Amount),
			(
				"spent_on_outfitting",
				"Bank_Account",
				"Spent_On_Outfitting",
				Amount,
			),
			(
				"spent_on_insurance",
				"Bank_Account",
				"Spent_On_Insurance",
				Amount,
			),
			(
				"insurance_claims",
				"Bank_Account",
				"Insurance_Claims",
				Count,
			),
			(
				"owned_ship_count",
				"Bank_Account",
				"Owned_Ship_Count",
				Count,
			),
		],
	),
	(
		"exploration",
		&[
			("systems_visited", "Exploration", "Systems_Visited", Count),
			(
				"exploration_profits",
				"Exploration",
				"Exploration_Profits",
				Amount,
			),
			(
				"planets_scanned_to_level_2",
				"Exploration",
				"Planets_Scanned_To_Level_2",
				Count,
			),
			(
				"planets_scanned_to_level_3",
				"Exploration",
				"Planets_Scanned_To_Level_3",
				Count,
			),
			("efficient_scans", "Exploration", "Efficient_Scans", Count),
			("highest_payout", "Exploration", "Highest_Payout", Amount),
			(
				"hyperspace_distance_ly",
				"Exploration",
				"Total_Hyperspace_Distance",
				Amount,
			),
			(
				"hyperspace_jumps",
				"Exploration",
				"Total_Hyperspace_Jumps",
				Count,
			),
			(
				"greatest_distance_from_start_ly",
				"Exploration",
				"Greatest_Distance_From_Start",
				Amount,
			),
			("planet_footfalls", "Exploration", "Planet_Footfalls", Count),
			("first_footfalls", "Exploration", "First_Footfalls", Count),
		],
	),
	(
		"trade",
		&[
			(
				"markets_traded_with",
				"Trading",
				"Markets_Traded_With",
				Count,
			),
			("market_profits", "Trading", "Market_Profits", Amount),
			("resources_traded", "Trading", "Resources_Traded", Count),
			("average_profit", "Trading", "Average_Profit", Amount),
			(
				"highest_single_transaction",
				"Trading",
				"Highest_Single_Transaction",
				Amount,
			),
		],
	),
	(
		"mining",
		&[
			("mining_profits", "Mining", "Mining_Profits", Amount),
			("quantity_mined", "Mining", "Quantity_Mined", Count),
			(
				"materials_collected",
				"Mining",
				"Materials_Collected",
				Count,
			),
		],
	),
	(
		"combat",
		&[
			("bounties_claimed", "Combat", "Bounties_Claimed", Count),
			(
				"bounty_hunting_profit",
				"Combat",
				"Bounty_Hunting_Profit",
				Amount,
			),
			("combat_bonds", "Combat", "Combat_Bonds", Count),
			(
				"combat_bond_profits",
				"Combat",
				"Combat_Bond_Profits",
				Amount,
			),
			("assassinations", "Combat", "Assassinations", Count),
			(
				"assassination_profits",
				"Combat",
				"Assassination_Profits",
				Amount,
			),
			(
				"highest_single_reward",
				"Combat",
				"Highest_Single_Reward",
				Amount,
			),
			("skimmers_killed", "Combat", "Skimmers_Killed", Count),
		],
	),
	(
		"exobiology",
		&[
			(
				"organic_genus_encountered",
				"Exobiology",
				"Organic_Genus_Encountered",
				Count,
			),
			(
				"organic_species_encountered",
				"Exobiology",
				"Organic_Species_Encountered",
				Count,
			),
			(
				"organic_variant_encountered",
				"Exobiology",
				"Organic_Variant_Encountered",
				Count,
			),
			("organic_data", "Exobiology", "Organic_Data", Count),
			(
				"organic_data_profits",
				"Exobiology",
				"Organic_Data_Profits",
				Amount,
			),
			("first_logged", "Exobiology", "First_Logged", Count),
			(
				"first_logged_profits",
				"Exobiology",
				"First_Logged_Profits",
				Amount,
			),
			("organic_systems", "Exobiology", "Organic_Systems", Count),
			("organic_planets", "Exobiology", "Organic_Planets", Count),
		],
	),
	(
		"time",
		&[("played_seconds", "Exploration", "Time_Played", Count)],
	),
];

/// Totals by section and name. Every total that is read is there; `None` is
/// unknown, never zero.
pub type Totals = BTreeMap<&'static str, BTreeMap<&'static str, Option<Total>>>;

/// What one `Statistics` says.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Statistics {
	pub totals: Totals,
	/// Totals, as `section.name`, whose value was there but unusable. They are
	/// `None`.
	pub unreadable: Vec<String>,
}

impl Statistics {
	/// `None` when the event gives none of the totals.
	fn read(event: &Value) -> Option<Self> {
		let mut totals = Totals::new();
		let mut unreadable = Vec::new();
		let mut known = false;
		for (section, fields) in TOTALS {
			let mut row = BTreeMap::new();
			for (name, game_section, game_name, kind) in *fields {
				let value = &event[game_section][game_name];
				let total = kind.read(value);
				if total.is_none() && !value.is_null() {
					unreadable.push(format!("{section}.{name}"));
				}
				known |= total.is_some();
				row.insert(*name, total);
			}
			totals.insert(section, row);
		}
		known.then_some(Self { totals, unreadable })
	}
}

impl Kind {
	fn read(self, value: &Value) -> Option<Total> {
		let whole = credits(value).map(Total::Whole);
		match self {
			Count => whole,
			Amount => whole.or_else(|| {
				value
					.as_f64()
					.filter(|total| total.is_finite() && *total >= 0.0)
					.map(Total::Decimal)
			}),
		}
	}
}

/// The latest value of one fact, and the event that stated it.
type Stated<T> = Option<(T, Source)>;

/// `None` is unknown, never zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
	name: Stated<String>,
	credits: Stated<Credits>,
	/// The value is `None` when the last `LoadGame` left it out.
	mode: Stated<Option<String>>,
	/// The optional fields of the last `LoadGame` whose value was unusable.
	unreadable_fields: Vec<&'static str>,
	statistics: Stated<Statistics>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Profile {
	/// Applies one journal event. Other kinds change nothing.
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

	/// Counts a journal line that holds no readable event. It may have been any
	/// of the events read here.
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
		Some(())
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
		}
		self.name = Some((name, source));
	}

	#[must_use]
	pub fn name(&self) -> Option<&str> {
		self.name.as_ref().map(|(name, _)| name.as_str())
	}

	#[must_use]
	pub fn name_source(&self) -> Option<&Source> {
		source(&self.name)
	}

	/// The credits at the last game start, not the current ones.
	#[must_use]
	pub fn credits(&self) -> Option<Credits> {
		self.credits.as_ref().map(|(credits, _)| *credits)
	}

	#[must_use]
	pub fn credits_source(&self) -> Option<&Source> {
		source(&self.credits)
	}

	/// The game's word for the mode, such as `Open`, `Solo` or `Group`.
	#[must_use]
	pub fn game_mode(&self) -> Option<&str> {
		self.mode.as_ref()?.0.as_deref()
	}

	#[must_use]
	pub fn game_mode_source(&self) -> Option<&Source> {
		source(&self.mode)
	}

	/// Fields of the last `LoadGame`, by the game's name, whose value was there
	/// but unusable. They are `None`.
	#[must_use]
	pub fn unreadable_fields(&self) -> &[&'static str] {
		&self.unreadable_fields
	}

	#[must_use]
	pub fn statistics(&self) -> Option<&Statistics> {
		self.statistics.as_ref().map(|(statistics, _)| statistics)
	}

	#[must_use]
	pub fn statistics_source(&self) -> Option<&Source> {
		source(&self.statistics)
	}

	/// Whether the name may be missing or wrong: nothing gave it, or something
	/// was missed since.
	#[must_use]
	pub fn name_may_be_outdated(&self) -> bool {
		self.outdated(self.name_source())
	}

	/// Whether there may have been a later `LoadGame`. It says nothing about
	/// credits earned or spent since.
	#[must_use]
	pub fn credits_may_be_outdated(&self) -> bool {
		self.outdated(self.credits_source())
	}

	/// The same for `Statistics`.
	#[must_use]
	pub fn statistics_may_be_outdated(&self) -> bool {
		self.outdated(self.statistics_source())
	}

	fn outdated(&self, statement: Option<&Source>) -> bool {
		statement.is_none_or(|statement| self.missed >= Some(statement.evidence.sequence))
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

#[expect(clippy::ref_option, reason = "it reads a field in place")]
fn source<T>(stated: &Stated<T>) -> Option<&Source> {
	stated.as_ref().map(|(_, source)| source)
}
