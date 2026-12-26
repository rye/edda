//! The lifetime totals that are read from `Statistics`.
use crate::fields::credits;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// One lifetime total.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Total {
	/// A count, credits or seconds.
	Whole(u64),
	/// A distance or an average.
	Decimal(f64),
}

/// How a total is written in `Statistics`.
#[derive(Clone, Copy, Debug)]
enum Kind {
	Whole,
	Decimal,
}
use Kind::{Decimal, Whole};

/// A total: its name here, its section and name in `Statistics`, and its kind.
type Field = (&'static str, &'static str, &'static str, Kind);

/// The totals that are read, by the section they are answered in.
const TOTALS: &[(&str, &[Field])] = &[
	(
		"wealth",
		&[
			("current_wealth", "Bank_Account", "Current_Wealth", Whole),
			("spent_on_ships", "Bank_Account", "Spent_On_Ships", Whole),
			(
				"spent_on_outfitting",
				"Bank_Account",
				"Spent_On_Outfitting",
				Whole,
			),
			(
				"spent_on_insurance",
				"Bank_Account",
				"Spent_On_Insurance",
				Whole,
			),
			(
				"insurance_claims",
				"Bank_Account",
				"Insurance_Claims",
				Whole,
			),
			(
				"owned_ship_count",
				"Bank_Account",
				"Owned_Ship_Count",
				Whole,
			),
		],
	),
	(
		"exploration",
		&[
			("systems_visited", "Exploration", "Systems_Visited", Whole),
			(
				"exploration_profits",
				"Exploration",
				"Exploration_Profits",
				Whole,
			),
			(
				"planets_scanned_to_level_2",
				"Exploration",
				"Planets_Scanned_To_Level_2",
				Whole,
			),
			(
				"planets_scanned_to_level_3",
				"Exploration",
				"Planets_Scanned_To_Level_3",
				Whole,
			),
			("efficient_scans", "Exploration", "Efficient_Scans", Whole),
			("highest_payout", "Exploration", "Highest_Payout", Whole),
			(
				"hyperspace_distance_ly",
				"Exploration",
				"Total_Hyperspace_Distance",
				Decimal,
			),
			(
				"hyperspace_jumps",
				"Exploration",
				"Total_Hyperspace_Jumps",
				Whole,
			),
			(
				"greatest_distance_from_start_ly",
				"Exploration",
				"Greatest_Distance_From_Start",
				Decimal,
			),
			("planet_footfalls", "Exploration", "Planet_Footfalls", Whole),
			("first_footfalls", "Exploration", "First_Footfalls", Whole),
			(
				"settlements_visited",
				"Exploration",
				"Settlements_Visited",
				Whole,
			),
			("shuttle_journeys", "Exploration", "Shuttle_Journeys", Whole),
		],
	),
	(
		"trade",
		&[
			(
				"markets_traded_with",
				"Trading",
				"Markets_Traded_With",
				Whole,
			),
			("market_profits", "Trading", "Market_Profits", Whole),
			("resources_traded", "Trading", "Resources_Traded", Whole),
			("average_profit", "Trading", "Average_Profit", Decimal),
			(
				"highest_single_transaction",
				"Trading",
				"Highest_Single_Transaction",
				Whole,
			),
		],
	),
	(
		"mining",
		&[
			("mining_profits", "Mining", "Mining_Profits", Whole),
			("quantity_mined", "Mining", "Quantity_Mined", Whole),
			(
				"materials_collected",
				"Mining",
				"Materials_Collected",
				Whole,
			),
		],
	),
	(
		"combat",
		&[
			("bounties_claimed", "Combat", "Bounties_Claimed", Whole),
			(
				"bounty_hunting_profit",
				"Combat",
				"Bounty_Hunting_Profit",
				Whole,
			),
			("combat_bonds", "Combat", "Combat_Bonds", Whole),
			(
				"combat_bond_profits",
				"Combat",
				"Combat_Bond_Profits",
				Whole,
			),
			("assassinations", "Combat", "Assassinations", Whole),
			(
				"assassination_profits",
				"Combat",
				"Assassination_Profits",
				Whole,
			),
			(
				"highest_single_reward",
				"Combat",
				"Highest_Single_Reward",
				Whole,
			),
			("skimmers_killed", "Combat", "Skimmers_Killed", Whole),
			(
				"on_foot_combat_bonds",
				"Combat",
				"OnFoot_Combat_Bonds",
				Whole,
			),
			(
				"on_foot_combat_bond_profits",
				"Combat",
				"OnFoot_Combat_Bonds_Profits",
				Whole,
			),
			("conflict_zones", "Combat", "ConflictZone_Total", Whole),
			(
				"conflict_zone_wins",
				"Combat",
				"ConflictZone_Total_Wins",
				Whole,
			),
			(
				"settlements_defended",
				"Combat",
				"Settlement_Defended",
				Whole,
			),
			(
				"settlements_conquered",
				"Combat",
				"Settlement_Conquered",
				Whole,
			),
			(
				"thargoid_encounters",
				"TG_ENCOUNTERS",
				"TG_ENCOUNTER_TOTAL",
				Whole,
			),
			(
				"thargoids_killed",
				"TG_ENCOUNTERS",
				"TG_ENCOUNTER_KILLED",
				Whole,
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
				Whole,
			),
			(
				"organic_species_encountered",
				"Exobiology",
				"Organic_Species_Encountered",
				Whole,
			),
			(
				"organic_variant_encountered",
				"Exobiology",
				"Organic_Variant_Encountered",
				Whole,
			),
			("organic_data", "Exobiology", "Organic_Data", Whole),
			(
				"organic_data_profits",
				"Exobiology",
				"Organic_Data_Profits",
				Whole,
			),
			("first_logged", "Exobiology", "First_Logged", Whole),
			(
				"first_logged_profits",
				"Exobiology",
				"First_Logged_Profits",
				Whole,
			),
			("organic_systems", "Exobiology", "Organic_Systems", Whole),
			("organic_planets", "Exobiology", "Organic_Planets", Whole),
		],
	),
	(
		"smuggling",
		&[
			(
				"black_markets_traded_with",
				"Smuggling",
				"Black_Markets_Traded_With",
				Whole,
			),
			(
				"black_market_profits",
				"Smuggling",
				"Black_Markets_Profits",
				Whole,
			),
			(
				"resources_smuggled",
				"Smuggling",
				"Resources_Smuggled",
				Whole,
			),
			("average_profit", "Smuggling", "Average_Profit", Decimal),
			(
				"highest_single_transaction",
				"Smuggling",
				"Highest_Single_Transaction",
				Whole,
			),
		],
	),
	(
		"crime",
		&[
			("notoriety", "Crime", "Notoriety", Whole),
			("total_fines", "Crime", "Total_Fines", Whole),
			("bounties_received", "Crime", "Bounties_Received", Whole),
			("total_bounties", "Crime", "Total_Bounties", Whole),
			("highest_bounty", "Crime", "Highest_Bounty", Whole),
		],
	),
	(
		"passengers",
		&[
			(
				"missions_accepted",
				"Passengers",
				"Passengers_Missions_Accepted",
				Whole,
			),
			("bulk", "Passengers", "Passengers_Missions_Bulk", Whole),
			("vip", "Passengers", "Passengers_Missions_VIP", Whole),
			(
				"delivered",
				"Passengers",
				"Passengers_Missions_Delivered",
				Whole,
			),
			(
				"ejected",
				"Passengers",
				"Passengers_Missions_Ejected",
				Whole,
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
				Whole,
			),
			("profit", "Search_And_Rescue", "SearchRescue_Profit", Whole),
			("count", "Search_And_Rescue", "SearchRescue_Count", Whole),
		],
	),
	(
		"engineering",
		&[
			(
				"engineers_used",
				"Crafting",
				"Count_Of_Used_Engineers",
				Whole,
			),
			("recipes_generated", "Crafting", "Recipes_Generated", Whole),
			(
				"recipes_generated_grade_1",
				"Crafting",
				"Recipes_Generated_Rank_1",
				Whole,
			),
			(
				"recipes_generated_grade_2",
				"Crafting",
				"Recipes_Generated_Rank_2",
				Whole,
			),
			(
				"recipes_generated_grade_3",
				"Crafting",
				"Recipes_Generated_Rank_3",
				Whole,
			),
			(
				"recipes_generated_grade_4",
				"Crafting",
				"Recipes_Generated_Rank_4",
				Whole,
			),
			(
				"recipes_generated_grade_5",
				"Crafting",
				"Recipes_Generated_Rank_5",
				Whole,
			),
			("suit_mods_applied", "Crafting", "Suit_Mods_Applied", Whole),
			(
				"weapon_mods_applied",
				"Crafting",
				"Weapon_Mods_Applied",
				Whole,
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
				Whole,
			),
			(
				"materials_traded",
				"Material_Trader_Stats",
				"Materials_Traded",
				Whole,
			),
		],
	),
	(
		"time",
		&[("played_seconds", "Exploration", "Time_Played", Whole)],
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

	pub(super) fn current_wealth(&self) -> Option<u64> {
		match self.totals["wealth"]["current_wealth"]? {
			Total::Whole(wealth) => Some(wealth),
			Total::Decimal(_) => None,
		}
	}
}

impl Kind {
	fn read(self, value: &Value) -> Option<Total> {
		match self {
			Whole => credits(value).map(Total::Whole),
			Decimal => value
				.as_f64()
				.filter(|total| total.is_finite() && *total >= 0.0)
				.map(Total::Decimal),
		}
	}
}
