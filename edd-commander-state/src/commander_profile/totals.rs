//! The lifetime totals that are read from `Statistics`.
use crate::fields::credits;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// One lifetime total.
///
/// What it counts depends on its name in [`Totals`]. A name that ends with `_ly` is a
/// distance in light-years, and one that ends with `_seconds` a time. Names with
/// `profit`, `spent` or `wealth`, for example, are credits. Most others count something.
/// In JSON it is a plain number.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Total {
	/// A whole number.
	Whole(u64),
	/// A number with a fraction, or one that is too large to be exact. The game writes
	/// some credits this way.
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
			(
				"settlements_visited",
				"Exploration",
				"Settlements_Visited",
				Count,
			),
			("shuttle_journeys", "Exploration", "Shuttle_Journeys", Count),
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
			(
				"on_foot_combat_bonds",
				"Combat",
				"OnFoot_Combat_Bonds",
				Count,
			),
			(
				"on_foot_combat_bond_profits",
				"Combat",
				"OnFoot_Combat_Bonds_Profits",
				Amount,
			),
			("conflict_zones", "Combat", "ConflictZone_Total", Count),
			(
				"conflict_zone_wins",
				"Combat",
				"ConflictZone_Total_Wins",
				Count,
			),
			(
				"settlements_defended",
				"Combat",
				"Settlement_Defended",
				Count,
			),
			(
				"settlements_conquered",
				"Combat",
				"Settlement_Conquered",
				Count,
			),
			(
				"thargoid_encounters",
				"TG_ENCOUNTERS",
				"TG_ENCOUNTER_TOTAL",
				Count,
			),
			(
				"thargoids_killed",
				"TG_ENCOUNTERS",
				"TG_ENCOUNTER_KILLED",
				Count,
			),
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
		"smuggling",
		&[
			(
				"black_markets_traded_with",
				"Smuggling",
				"Black_Markets_Traded_With",
				Count,
			),
			(
				"black_market_profits",
				"Smuggling",
				"Black_Markets_Profits",
				Amount,
			),
			(
				"resources_smuggled",
				"Smuggling",
				"Resources_Smuggled",
				Count,
			),
			("average_profit", "Smuggling", "Average_Profit", Amount),
			(
				"highest_single_transaction",
				"Smuggling",
				"Highest_Single_Transaction",
				Amount,
			),
		],
	),
	(
		"crime",
		&[
			("notoriety", "Crime", "Notoriety", Count),
			("total_fines", "Crime", "Total_Fines", Amount),
			("bounties_received", "Crime", "Bounties_Received", Count),
			("total_bounties", "Crime", "Total_Bounties", Amount),
			("highest_bounty", "Crime", "Highest_Bounty", Amount),
		],
	),
	(
		"passengers",
		&[
			(
				"missions_accepted",
				"Passengers",
				"Passengers_Missions_Accepted",
				Count,
			),
			("bulk", "Passengers", "Passengers_Missions_Bulk", Count),
			("vip", "Passengers", "Passengers_Missions_VIP", Count),
			(
				"delivered",
				"Passengers",
				"Passengers_Missions_Delivered",
				Count,
			),
			(
				"ejected",
				"Passengers",
				"Passengers_Missions_Ejected",
				Count,
			),
		],
	),
	(
		"rescue",
		&[
			(
				"items_traded",
				"Search_And_Rescue",
				"SearchRescue_Traded",
				Count,
			),
			("profit", "Search_And_Rescue", "SearchRescue_Profit", Amount),
			("count", "Search_And_Rescue", "SearchRescue_Count", Count),
		],
	),
	(
		"engineering",
		&[
			(
				"engineers_used",
				"Crafting",
				"Count_Of_Used_Engineers",
				Count,
			),
			("recipes_generated", "Crafting", "Recipes_Generated", Count),
			(
				"recipes_generated_grade_1",
				"Crafting",
				"Recipes_Generated_Rank_1",
				Count,
			),
			(
				"recipes_generated_grade_2",
				"Crafting",
				"Recipes_Generated_Rank_2",
				Count,
			),
			(
				"recipes_generated_grade_3",
				"Crafting",
				"Recipes_Generated_Rank_3",
				Count,
			),
			(
				"recipes_generated_grade_4",
				"Crafting",
				"Recipes_Generated_Rank_4",
				Count,
			),
			(
				"recipes_generated_grade_5",
				"Crafting",
				"Recipes_Generated_Rank_5",
				Count,
			),
			("suit_mods_applied", "Crafting", "Suit_Mods_Applied", Count),
			(
				"weapon_mods_applied",
				"Crafting",
				"Weapon_Mods_Applied",
				Count,
			),
		],
	),
	(
		"material_trading",
		&[
			(
				"trades_completed",
				"Material_Trader_Stats",
				"Trades_Completed",
				Count,
			),
			(
				"materials_traded",
				"Material_Trader_Stats",
				"Materials_Traded",
				Count,
			),
		],
	),
	(
		"time",
		&[("played_seconds", "Exploration", "Time_Played", Count)],
	),
];

/// The totals by section and name, such as `exploration` and `systems_visited`.
///
/// The sections and names are chosen here, after those in the event. Each total that this
/// crate reads is there. `None` means that the event did not have it, or that its value
/// was unusable. It does not mean zero.
pub type Totals = BTreeMap<&'static str, BTreeMap<&'static str, Option<Total>>>;

/// What one `Statistics` event says.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Statistics {
	/// The lifetime totals.
	pub totals: Totals,
	/// Totals whose value was in the event but unusable, as `section.name`. They are
	/// `None` in `totals`.
	pub unreadable: Vec<String>,
}

impl Statistics {
	/// `None` when the event gives none of the totals.
	pub(super) fn read(event: &Value) -> Option<Self> {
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

	pub(super) fn current_wealth(&self) -> Option<Total> {
		self.totals["wealth"]["current_wealth"]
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
