//! Rows of the full lists in the journal, and the rows that a read returns.
use super::Ship;
use crate::Source;
use crate::fields::{decimal, label, optional_decimal};
use serde::Serialize;
use serde_json::Value;

/// What is known of where a ship is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
	/// Where the commander last flew it. `market_id` is set while it is docked.
	///
	/// Only the active ship has this, or a former ship that was the active one.
	Flown,
	/// In the shipyard at `market_id`.
	Stored,
	/// On the way. The destination is known only if the order of the transfer was
	/// captured.
	InTransit,
	/// No event says where it is.
	Unknown,
}

/// Where a ship is, and which event says so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
	/// Whether it is flown, stored or on the way. The other fields depend on it.
	pub kind: PlaceKind,
	/// The name of the system, or of the destination for a ship in transit. `None` if
	/// unknown.
	pub star_system: Option<String>,
	/// The name last seen for `market_id`. `None` without a market, or if no event named
	/// the station.
	pub station_name: Option<String>,
	/// The game's ID of the station where it is docked or stored, or that it is on the
	/// way to. Text in JSON.
	///
	/// `None` if a flown ship is not docked, and otherwise if the station is not known.
	#[serde(serialize_with = "optional_decimal")]
	pub market_id: Option<u64>,
	/// What a transfer to the station of the last full list costs, in credits. See
	/// [`OwnedShips::ships_listed`](super::OwnedShips::ships_listed).
	///
	/// Only for a stored ship. `None` for example if it was at that station, or if its
	/// market has moved since.
	pub transfer_price: Option<u64>,
	/// How long that transfer takes. `None` in the same cases as `transfer_price`.
	pub transfer_time_seconds: Option<u64>,
	/// When a transfer should arrive: the time of the order plus the stated duration, by
	/// the game's clock, as an RFC 3339 text in UTC.
	///
	/// Only for a ship in transit whose order was captured with usable times. The ship
	/// stays in transit after this time, until an event shows it elsewhere.
	pub arrival_due_at: Option<String>,
	/// The later event that gave `star_system`, when a carrier has moved or the market's
	/// system was unknown. `None` if there was none.
	pub system_source: Option<Source>,
	/// The event that put the ship there, or the one after which its place is not known.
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

/// The station where the game wrote a full list, and the event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Visit {
	/// The system that the list names. A carrier may have moved since.
	pub star_system: String,
	/// The station that the list names.
	pub station_name: String,
	/// The game's ID of the station. Text in JSON.
	#[serde(serialize_with = "decimal")]
	pub market_id: u64,
	/// The event with the list.
	pub source: Source,
}

/// What the last `StoredShips` that listed a ship says about its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listing {
	/// The value of the ship in credits. `None` if the list does not state it.
	pub value: Option<u64>,
	/// The game's `Hot` flag. It is passed on as it is, and nothing here interprets it.
	/// `None` if the list does not state it.
	pub hot: Option<bool>,
	/// The event with the list. It can be older than the latest list, for example for the
	/// active ship.
	pub source: Source,
}

/// One ship that the commander owns.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShipRow {
	/// The game's number for the ship among those of this commander. Text in JSON.
	///
	/// Whether the game uses a number again is not documented. So another type under a
	/// known ID, or a new ship with that ID, counts as another ship.
	#[serde(serialize_with = "decimal")]
	pub ship_id: u64,
	/// Whether it is the [active](super::OwnedShips::active) ship.
	pub active: bool,
	/// The game's symbol for the type in lower case, such as `python`.
	pub ship_type: String,
	/// The name of the type for display, in the language of the game. `None` if no event
	/// gave one.
	pub ship_type_name: Option<String>,
	/// The name that the commander gave the ship. `None` if it has none, or if
	/// `name_source` is `None`.
	pub name: Option<String>,
	/// The short ID that the commander gave the ship. `None` if it has none or it is not
	/// known.
	///
	/// `StoredShips` does not state it. If such a list shows a new name, the old ID is
	/// dropped.
	pub ident: Option<String>,
	/// The event that stated the name, or that there is none. `None` while no event did.
	pub name_source: Option<Source>,
	/// Where it is, as far as it is known.
	pub place: Place,
	/// The `Died` after which it may be lost. `None` if nothing suggests that.
	///
	/// The death marks the active ship, wherever the commander was. If they then take the
	/// free ship, this one becomes a [former ship](FormerReason::Lost), but only when
	/// they certainly died in it. Otherwise the mark stays until another respawn option,
	/// a `Loadout` of the ship or a list that has it shows that it is still there.
	pub possibly_lost: Option<Source>,
	/// What the last `StoredShips` that had the ship says. `None` if none had it.
	pub last_listing: Option<Listing>,
	/// The ship's last `Loadout`, however old. `None` if none was captured.
	pub loadout: Option<LoadoutSummary>,
}

/// Why a ship is no longer among the owned ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormerReason {
	/// A sale was captured.
	Sold,
	/// Destroyed, and the commander took the free ship.
	Lost,
	/// A later `StoredShips` does not list it, and no sale was captured. It may still be
	/// owned: the commander can have come in it.
	NotListed,
	/// Another ship has its ID now, and no sale was captured.
	IdReused,
}

/// A ship that left the list of owned ones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FormerShip {
	/// The [`ShipRow::ship_id`] that it had. Another ship can have it now.
	#[serde(serialize_with = "decimal")]
	pub ship_id: u64,
	/// The type, as in [`ShipRow::ship_type`].
	pub ship_type: String,
	/// The name of the type, as in [`ShipRow::ship_type_name`].
	pub ship_type_name: Option<String>,
	/// The last name known. `None` if it had none or it is not known.
	pub name: Option<String>,
	/// Why it left the list.
	pub reason: FormerReason,
	/// The last place known.
	pub last_place: Place,
	/// The event that took it off the list.
	pub source: Source,
}

/// The figures in a ship's `Loadout`, without the modules.
///
/// They are the game's own. Only `module_count` and `may_be_outdated` are worked out
/// here. A `None` means that the event did not state a usable value. Get the modules from
/// [`OwnedShips::fitted_modules`](super::OwnedShips::fitted_modules).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LoadoutSummary {
	/// How many units of cargo fit, which are tons.
	pub cargo_capacity: Option<u64>,
	/// The longest jump in light years, with an empty hold and just enough fuel for one
	/// jump.
	pub max_jump_range_ly: Option<f64>,
	/// The size of the main fuel tank, in tons.
	pub fuel_capacity_main: Option<f64>,
	/// The size of the reserve tank, in tons.
	pub fuel_capacity_reserve: Option<f64>,
	/// The mass of the hull and the modules in tons, without fuel and cargo.
	pub unladen_mass: Option<f64>,
	/// From 0 to 1, where 1 is undamaged. As old as the event: later damage is not
	/// tracked.
	pub hull_health: Option<f64>,
	/// The value of the hull, in credits.
	pub hull_value: Option<u64>,
	/// The value of all modules together, in credits.
	pub modules_value: Option<u64>,
	/// What it costs to get the ship back after its loss, in credits.
	pub rebuy: Option<u64>,
	/// The number of modules in the event.
	pub module_count: usize,
	/// The latest event that changed the modules or their engineering after this
	/// `Loadout`. `None` if none was seen.
	pub changed_since: Option<Source>,
	/// Whether a module may have changed since: `changed_since` is set, or a later record
	/// could not be read or used.
	///
	/// False means that no change was recorded, which is no proof.
	pub may_be_outdated: bool,
	/// The `Loadout` event.
	pub source: Source,
}

/// The engineering of a fitted module.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Engineering {
	/// The game's symbol for the blueprint, such as `PowerPlant_Boosted`.
	pub blueprint_name: String,
	/// The grade of the blueprint. `None` if not stated.
	pub level: Option<u64>,
	/// The progress within the grade, from 0 to 1. `None` if not stated.
	pub quality: Option<f64>,
	/// The game's symbol for the experimental effect. `None` if the event names none.
	pub experimental_effect: Option<String>,
	/// The name of the effect for display, in the language of the game. `None` if the
	/// event has none.
	pub experimental_effect_name: Option<String>,
	/// The name of the engineer. `None` if the event names none.
	pub engineer: Option<String>,
}

/// One module in a ship's `Loadout`. A `None` means that the event did not state a usable
/// value.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FittedModule {
	/// The game's name for the slot, such as `PowerPlant` or `Slot01_Size5`.
	pub slot: String,
	/// The game's symbol for the module as the event writes it, such as
	/// `int_engine_size4_class5`.
	///
	/// [`StoredModule::item`] writes the same module in another form.
	pub item: String,
	/// Whether it is switched on.
	pub on: Option<bool>,
	/// Its power priority, as the event numbers them.
	pub priority: Option<u64>,
	/// From 0 to 1, where 1 is undamaged.
	pub health: Option<f64>,
	/// Shots left in the clip.
	pub ammo_in_clip: Option<u64>,
	/// Shots left besides the clip.
	pub ammo_in_hopper: Option<u64>,
	/// Its value in credits.
	pub value: Option<u64>,
	/// `None` when the module is not engineered.
	pub engineering: Option<Engineering>,
}

/// The engineering of a stored module. `StoredModules` does not state the experimental
/// effect.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StoredEngineering {
	/// The game's symbol for the blueprint.
	pub blueprint_name: String,
	/// The grade of the blueprint. `None` if not stated.
	pub level: Option<u64>,
	/// The progress within the grade, from 0 to 1. `None` if not stated.
	pub quality: Option<f64>,
}

/// One module in storage, from the last `StoredModules`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StoredModule {
	/// The game's symbol for the module as the event writes it, such as
	/// `$int_engine_size4_class5_name;`.
	///
	/// [`FittedModule::item`] is written without the `$` and `_name;`.
	pub item: String,
	/// Its name for display, in the language of the game. `None` if the list has none.
	pub item_name: Option<String>,
	/// The game's number for its place in storage. `None` if the list does not state it.
	pub storage_slot: Option<u64>,
	/// Whether it was on the way when the list was written. The list gives no place for
	/// such a module.
	pub in_transit: bool,
	/// The system where it is stored. The list gives none for a module in transit.
	pub star_system: Option<String>,
	/// The name last seen for `market_id`. `None` without a market, or if no event named
	/// the station.
	pub station_name: Option<String>,
	/// The game's ID of the station where it is stored. `None` if the list does not state
	/// it. Text in JSON.
	#[serde(serialize_with = "optional_decimal")]
	pub market_id: Option<u64>,
	/// What a transfer to the station where the list was written costs, in credits.
	/// `None` if the list does not state it, or if the module's market has moved since.
	pub transfer_cost: Option<u64>,
	/// How long that transfer takes. `None` in the same cases as `transfer_cost`.
	pub transfer_time_seconds: Option<u64>,
	/// The event that gave `star_system`, if the market was seen in another system than
	/// the list says. Otherwise `None`.
	pub system_source: Option<Source>,
	/// The game's `BuyPrice`, in credits. `None` if the list does not state it.
	pub buy_price: Option<u64>,
	/// The game's `Hot` flag. It is passed on as it is, and nothing here interprets it.
	/// `None` if the list does not state it.
	pub hot: Option<bool>,
	/// `None` if the list names no usable blueprint, as for a module that is not
	/// engineered.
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
