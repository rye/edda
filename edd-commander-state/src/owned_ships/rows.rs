//! Rows of the full lists in the journal, and the rows that a read returns.
use super::Ship;
use crate::Source;
use crate::fields::{decimal, label, optional_decimal};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
	/// Where the commander last flew it. `market_id` is set while it is docked.
	Flown,
	Stored,
	/// On the way to `market_id`, when the transfer order is known.
	InTransit,
	/// No event says where it is.
	Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
	pub kind: PlaceKind,
	pub star_system: Option<String>,
	/// The name last seen for `market_id`. Filled in when read.
	pub station_name: Option<String>,
	#[serde(serialize_with = "optional_decimal")]
	pub market_id: Option<u64>,
	/// To the station of the last full list.
	pub transfer_price: Option<u64>,
	pub transfer_time_seconds: Option<u64>,
	pub arrival_due_at: Option<String>,
	/// The later event that gave `star_system`, when a carrier has moved or the
	/// market's system was unknown.
	pub system_source: Option<Source>,
	pub source: Source,
}

impl Place {
	pub(super) fn unknown(source: Source) -> Self {
		Self {
			kind: PlaceKind::Unknown,
			star_system: None,
			station_name: None,
			market_id: None,
			transfer_price: None,
			transfer_time_seconds: None,
			arrival_due_at: None,
			system_source: None,
			source,
		}
	}

	/// The same spot for a ship that is flown from there.
	pub(super) fn flown(&self) -> Self {
		Self {
			kind: PlaceKind::Flown,
			star_system: self.star_system.clone(),
			market_id: self.market_id,
			system_source: self.system_source.clone(),
			..Self::unknown(self.source.clone())
		}
	}

	/// Follows the market to the system where it was seen. Prices for a
	/// transfer from the old system no longer apply.
	pub(super) fn follow(&mut self, market_id: u64, star_system: &str, source: &Source) {
		if self.market_id == Some(market_id) && self.star_system.as_deref() != Some(star_system) {
			self.star_system = Some(star_system.to_owned());
			self.transfer_price = None;
			self.transfer_time_seconds = None;
			self.system_source = Some(source.clone());
		}
	}

	pub(super) fn older_than(&self, other: &Self) -> bool {
		self.source.evidence.sequence < other.source.evidence.sequence
	}
}

/// Where and when the game wrote a full list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Visit {
	pub star_system: String,
	pub station_name: String,
	#[serde(serialize_with = "decimal")]
	pub market_id: u64,
	pub source: Source,
}

/// What the last `StoredShips` that listed a ship says about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listing {
	pub value: Option<u64>,
	pub hot: Option<bool>,
	pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShipRow {
	#[serde(serialize_with = "decimal")]
	pub ship_id: u64,
	pub active: bool,
	pub ship_type: String,
	pub ship_type_name: Option<String>,
	pub name: Option<String>,
	pub ident: Option<String>,
	/// `None` while no event stated the name.
	pub name_source: Option<Source>,
	pub place: Place,
	/// A death that no later event explains yet.
	pub possibly_lost: Option<Source>,
	pub last_listing: Option<Listing>,
	/// `None` when no `Loadout` of this ship was captured.
	pub loadout: Option<LoadoutSummary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormerReason {
	Sold,
	/// Destroyed, and the commander took the free ship.
	Lost,
	/// A later `StoredShips` does not list it, and no sale was captured.
	NotListed,
	/// Another ship has its ID now, and no sale was captured.
	IdReused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FormerShip {
	#[serde(serialize_with = "decimal")]
	pub ship_id: u64,
	pub ship_type: String,
	pub ship_type_name: Option<String>,
	pub name: Option<String>,
	pub reason: FormerReason,
	pub last_place: Place,
	/// The event that ended the ownership.
	pub source: Source,
}

/// Figures that `Loadout` states. Nothing here is calculated.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LoadoutSummary {
	pub cargo_capacity: Option<u64>,
	/// With an empty hold and just enough fuel for one jump.
	pub max_jump_range_ly: Option<f64>,
	pub fuel_capacity_main: Option<f64>,
	pub fuel_capacity_reserve: Option<f64>,
	pub unladen_mass: Option<f64>,
	/// From 0 to 1, where 1 is undamaged.
	pub hull_health: Option<f64>,
	pub hull_value: Option<u64>,
	pub modules_value: Option<u64>,
	pub rebuy: Option<u64>,
	pub module_count: usize,
	/// The latest module change after this `Loadout`.
	pub changed_since: Option<Source>,
	/// Filled in when read.
	pub may_be_outdated: bool,
	pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Engineering {
	pub blueprint_name: String,
	pub level: Option<u64>,
	/// From 0 to 1.
	pub quality: Option<f64>,
	pub experimental_effect: Option<String>,
	pub experimental_effect_name: Option<String>,
	pub engineer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FittedModule {
	pub slot: String,
	pub item: String,
	pub on: Option<bool>,
	pub priority: Option<u64>,
	/// From 0 to 1, where 1 is undamaged.
	pub health: Option<f64>,
	pub ammo_in_clip: Option<u64>,
	pub ammo_in_hopper: Option<u64>,
	pub value: Option<u64>,
	/// `None` when the module is not engineered.
	pub engineering: Option<Engineering>,
}

/// `StoredModules` does not state the experimental effect.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StoredEngineering {
	pub blueprint_name: String,
	pub level: Option<u64>,
	/// From 0 to 1.
	pub quality: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StoredModule {
	pub item: String,
	pub item_name: Option<String>,
	pub storage_slot: Option<u64>,
	/// The list gives no place for a module in transit.
	pub in_transit: bool,
	pub star_system: Option<String>,
	/// The name last seen for `market_id`. Filled in when read.
	pub station_name: Option<String>,
	#[serde(serialize_with = "optional_decimal")]
	pub market_id: Option<u64>,
	/// To the station where the list was written.
	pub transfer_cost: Option<u64>,
	pub transfer_time_seconds: Option<u64>,
	/// The event after the list that saw the market in this system.
	pub system_source: Option<Source>,
	pub buy_price: Option<u64>,
	pub hot: Option<bool>,
	pub engineering: Option<StoredEngineering>,
}

impl StoredModule {
	/// See [`Place::follow`].
	pub(super) fn follow(&mut self, market_id: u64, star_system: &str, source: &Source) {
		if self.market_id == Some(market_id) && self.star_system.as_deref() != Some(star_system) {
			self.star_system = Some(star_system.to_owned());
			self.transfer_cost = None;
			self.transfer_time_seconds = None;
			self.system_source = Some(source.clone());
		}
	}
}

impl Ship {
	pub(super) fn set_name(&mut self, event: &Value, name: &str, ident: &str, source: Source) {
		self.name = text(event, name);
		self.ident = text(event, ident);
		self.name_source = Some(source);
	}
}

/// The game writes a space for a ship without a name.
fn text(event: &Value, key: &str) -> Option<String> {
	label(event, key).filter(|text| !text.trim().is_empty())
}

pub(super) struct ListedShip {
	pub ship_id: u64,
	pub ship_type: String,
	pub type_name: Option<String>,
	pub name: Option<String>,
	pub place: Place,
	pub listing: Listing,
}

/// One row of `StoredShips`. `here` is the station for a row of `ShipsHere`.
pub(super) fn listed_ship(row: &Value, here: Option<&Visit>, at: &Visit) -> Option<ListedShip> {
	let mut place = Place::unknown(at.source.clone());
	if let Some(here) = here {
		place.kind = PlaceKind::Stored;
		place.star_system = Some(here.star_system.clone());
		place.market_id = Some(here.market_id);
	} else if row["InTransit"] == true {
		place.kind = PlaceKind::InTransit;
	} else {
		place.kind = PlaceKind::Stored;
		place.star_system = Some(label(row, "StarSystem")?);
		place.market_id = row["ShipMarketID"].as_u64();
		place.transfer_price = row["TransferPrice"].as_u64();
		place.transfer_time_seconds = row["TransferTime"].as_u64();
	}
	Some(ListedShip {
		ship_id: row["ShipID"].as_u64()?,
		ship_type: label(row, "ShipType")?,
		type_name: label(row, "ShipType_Localised"),
		name: text(row, "Name"),
		place,
		listing: Listing {
			value: row["Value"].as_u64(),
			hot: row["Hot"].as_bool(),
			source: at.source.clone(),
		},
	})
}

pub(super) fn stored_module(row: &Value) -> Option<StoredModule> {
	let in_transit = row["InTransit"] == true;
	Some(StoredModule {
		item: label(row, "Name")?,
		item_name: label(row, "Name_Localised"),
		storage_slot: row["StorageSlot"].as_u64(),
		in_transit,
		star_system: if in_transit {
			None
		} else {
			Some(label(row, "StarSystem")?)
		},
		station_name: None,
		market_id: row["MarketID"].as_u64(),
		transfer_cost: row["TransferCost"].as_u64(),
		transfer_time_seconds: row["TransferTime"].as_u64(),
		system_source: None,
		buy_price: row["BuyPrice"].as_u64(),
		hot: row["Hot"].as_bool(),
		engineering: label(row, "EngineerModifications").map(|blueprint_name| StoredEngineering {
			blueprint_name,
			level: row["Level"].as_u64(),
			quality: row["Quality"].as_f64(),
		}),
	})
}

fn fitted_module(row: &Value) -> Option<FittedModule> {
	let engineering = match &row["Engineering"] {
		Value::Null => None,
		stated => Some(Engineering {
			blueprint_name: label(stated, "BlueprintName")?,
			level: stated["Level"].as_u64(),
			quality: stated["Quality"].as_f64(),
			experimental_effect: label(stated, "ExperimentalEffect"),
			experimental_effect_name: label(stated, "ExperimentalEffect_Localised"),
			engineer: label(stated, "Engineer"),
		}),
	};
	Some(FittedModule {
		slot: label(row, "Slot")?,
		item: label(row, "Item")?,
		on: row["On"].as_bool(),
		priority: row["Priority"].as_u64(),
		health: row["Health"].as_f64(),
		ammo_in_clip: row["AmmoInClip"].as_u64(),
		ammo_in_hopper: row["AmmoInHopper"].as_u64(),
		value: row["Value"].as_u64(),
		engineering,
	})
}

pub(super) fn loadout(
	event: &Value,
	source: Source,
) -> Option<(LoadoutSummary, Vec<FittedModule>)> {
	let modules: Vec<_> = event["Modules"]
		.as_array()?
		.iter()
		.map(fitted_module)
		.collect::<Option<_>>()?;
	let summary = LoadoutSummary {
		cargo_capacity: event["CargoCapacity"].as_u64(),
		max_jump_range_ly: event["MaxJumpRange"].as_f64(),
		fuel_capacity_main: event["FuelCapacity"]["Main"].as_f64(),
		fuel_capacity_reserve: event["FuelCapacity"]["Reserve"].as_f64(),
		unladen_mass: event["UnladenMass"].as_f64(),
		hull_health: event["HullHealth"].as_f64(),
		hull_value: event["HullValue"].as_u64(),
		modules_value: event["ModulesValue"].as_u64(),
		rebuy: event["Rebuy"].as_u64(),
		module_count: modules.len(),
		changed_since: None,
		may_be_outdated: false,
		source,
	};
	Some((summary, modules))
}
