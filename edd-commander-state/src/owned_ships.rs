//! Ships that the commander owns, where each one is, and their modules.
//!
//! [`OwnedShips`] reads this from the events of one journal. No single event says it all:
//!
//! - `StoredShips` lists all ships except the one that the commander came in.
//! - `Loadout` has the ship that the commander flies, with its modules.
//! - `StoredModules` lists all modules in storage.
//!
//! These three are *full lists* at their time. Between them, purchases, sales, swaps and
//! transfers of ships are applied. A change of a module or its engineering is not: it
//! only marks the older list as [changed](LoadoutSummary::changed_since). The game soon
//! writes a new one.
//!
//! # Terms
//!
//! - The *active ship* is the one that the commander boarded last. It stays active while
//!   they are on foot, in a taxi or in another commander's ship, for example until a
//!   `StoredShips` has it in storage. See [`OwnedShips::active`] for when there is none.
//! - A [`Place`] is where a ship is, with the event that says so. Only an event moves a
//!   ship: one in transit does not arrive because its time has passed.
//! - A *market* is a station, by the game's market ID. A fleet carrier is one too, and
//!   moves. When an event names a known market in another system, everything recorded
//!   there moves along.
//! - A [`FormerShip`] is one that left the list. [`FormerShip::reason`] says why.
//! - The state *may be outdated* if something can have been missed.
//!   [`OwnedShips::ships_may_be_outdated`] and [`OwnedShips::modules_may_be_outdated`]
//!   tell.
//!
//! A [commander reset](crate#when-another-commander-begins) clears everything. An event
//! that only names another commander, such as `LoadGame`, does not: this assumes one
//! commander per journal.
//!
//! # Example
//!
//! ```
//! use edd_commander_state::owned_ships::{OwnedShips, PlaceKind};
//! use serde_json::json;
//!
//! let events = [
//!     json!({"event": "Docked", "StarSystem": "Alpha", "StationName": "Alpha Port",
//!         "MarketID": 100}),
//!     json!({"event": "Loadout", "Ship": "python", "ShipID": 1, "Modules": []}),
//!     json!({"event": "StoredShips", "StarSystem": "Alpha", "StationName": "Alpha Port",
//!         "MarketID": 100, "ShipsHere": [{"ShipID": 2, "ShipType": "adder"}],
//!         "ShipsRemote": []}),
//! ];
//! let mut owned = OwnedShips::default();
//! for (event, sequence) in events.iter().zip(1..) {
//!     owned.apply(event, sequence);
//! }
//!
//! let ships = owned.ships();
//! assert!(ships[0].active);
//! assert_eq!(ships[0].ship_type, "python");
//! assert_eq!(ships[1].place.kind, PlaceKind::Stored);
//! assert_eq!(ships[1].place.station_name.as_deref(), Some("Alpha Port"));
//! assert!(!owned.ships_may_be_outdated());
//! ```
mod rows;
#[cfg(test)]
mod tests;

use crate::event::starts_over;
use crate::fields::label;
use crate::{Source, Vehicle};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
pub use rows::{
	Engineering, FittedModule, FormerReason, FormerShip, Listing, LoadoutSummary, Place, PlaceKind,
	ShipRow, StoredEngineering, StoredModule, Visit,
};
use rows::{listed_ship, loadout, stored_module};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// How much [`OwnedShips`] keeps, and the longest lists that it reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Owned ships. A `StoredShips` with more rows is refused as a whole. A further ship
	/// that another event names is left out and counted in [`Omissions::ships`].
	pub ships: usize,
	/// Modules in one `Loadout`. A longer one is refused as a whole.
	pub modules_per_ship: usize,
	/// Modules in one `StoredModules`. A longer one is refused as a whole.
	pub stored_modules: usize,
	/// Markets whose system and station name are remembered. The names of further ones
	/// stay unknown.
	pub markets: usize,
	/// Former ships. The one that left first is dropped for a new one.
	pub former_ships: usize,
}

/// The limits of [`OwnedShips::default`], which [`Commander`](crate::Commander) uses: 1,000
/// ships, 256 modules in a ship, 2,000 stored modules, 20,000 markets and 256 former
/// ships.
pub const LIMITS: Limits = Limits {
	ships: 1_000,
	modules_per_ship: 256,
	stored_modules: 2_000,
	markets: 20_000,
	former_ships: 256,
};

/// The ship that the commander boarded last. See [`OwnedShips::active`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
	/// The [`ShipRow::ship_id`] of the ship.
	pub ship_id: u64,
	/// The latest event that says that they fly it: a `Loadout`, `ShipyardSwap` or
	/// `ShipyardNew`.
	pub source: Source,
}

#[derive(Clone, Debug, PartialEq)]
struct Ship {
	model: String,
	model_name: Option<String>,
	name: Option<String>,
	ident: Option<String>,
	name_source: Option<Source>,
	/// Out of date while the ship is active; see [`OwnedShips::here`].
	place: Place,
	listed: Option<Listing>,
	possibly_lost: Option<Source>,
	loadout: Option<(LoadoutSummary, Vec<FittedModule>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Market {
	star_system: String,
	/// Unknown while only a row of a list names the market.
	station_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct StoredModules {
	at: Visit,
	rows: Vec<StoredModule>,
	changed_since: Option<Source>,
}

/// What a limit or an unusable record kept out, since the last [commander
/// reset](crate#when-another-commander-begins).
///
/// All zero means that every record so far could be read and that everything fitted.
/// Records that never arrived are not counted, because nothing here knows of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// How often an event named a ship that did not fit. The same ship can count several
	/// times.
	pub ships: u64,
	/// Former ships that were dropped to make room.
	pub former_ships: u64,
	/// How often an event named a market that did not fit. The same one can count several
	/// times.
	pub market_names: u64,
	/// Events of a kind that is read here, but malformed or with too long a list. They
	/// changed no ship, place or module.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

impl Omissions {
	/// Whether anything was left out: true if any of the counts is not zero.
	#[must_use]
	pub fn truncated(self) -> bool {
		self != Self::default()
	}
}

/// The ships and modules of one commander, as the events applied so far say.
///
/// See the [module documentation](self) for the terms.
/// [`Commander::ships`](crate::Commander::ships) gives the one that a
/// [`Journal`](crate::Journal) maintains.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnedShips {
	limits: Limits,
	ships: BTreeMap<u64, Ship>,
	active: Option<Active>,
	/// The last record that said which ship is flown. `None` while that is open.
	/// A list never says it: it leaves out the ship that the commander came in.
	settled: Option<u64>,
	/// Where the commander last flew their own ship: the active ship's place.
	here: Option<Place>,
	markets: BTreeMap<u64, Market>,
	ships_listed: Option<Visit>,
	modules: Option<StoredModules>,
	former: VecDeque<FormerShip>,
	/// What the commander is in, and was in at a death that the next event read
	/// here may explain.
	vehicle: Vehicle,
	died_in: Option<Vehicle>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	/// The latest jump of a carrier that the event does not name.
	carrier_jumped: Option<u64>,
	omissions: Omissions,
}

impl Default for OwnedShips {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl OwnedShips {
	/// Knows nothing yet, and keeps no more than the limits. [`OwnedShips::default`] uses
	/// [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			ships: BTreeMap::new(),
			active: None,
			settled: None,
			here: None,
			markets: BTreeMap::new(),
			ships_listed: None,
			modules: None,
			former: VecDeque::new(),
			vehicle: Vehicle::default(),
			died_in: None,
			missed: None,
			carrier_jumped: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	///
	/// `sequence` is the [number of its record](crate#records-and-their-order). Apply the
	/// events in that order, which is not checked. An event that is read here but can't
	/// be used is counted in [`Omissions::invalid_events`]. One without an `event` name
	/// counts as an [unreadable line](Self::unreadable_line).
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source::new(kind, event, sequence);
		if matches!(
			kind,
			"Location"
				| "FSDJump"
				| "CarrierJump"
				| "Embark"
				| "Disembark"
				| "LaunchSRV"
				| "DockSRV"
				| "SRVDestroyed"
				| "Liftoff"
				| "JoinACrew"
		) {
			self.vehicle = self.vehicle.after(kind, event);
			self.died_in = None;
		}
		let applied = match kind {
			"Embark" | "Disembark" | "LaunchSRV" | "DockSRV" | "SRVDestroyed" | "Liftoff"
			| "JoinACrew" => Some(()),
			"Location" | "FSDJump" | "CarrierJump" | "Docked" | "Undocked" => {
				self.moved(kind, event, &source())
			}
			"StoredShips" => self.list_ships(event, source()),
			"StoredModules" => self.list_modules(event, source()),
			"Loadout" => self.fitted(event, source()),
			"ShipyardBuy" | "ShipyardSwap" => self.switch(kind, event, &source()),
			"ShipyardNew" | "ShipRedeemed" => self.new_ship(kind, event, source()),
			"ShipyardSell" | "SellShipOnRebuy" => self.sell(event, &source()),
			"ShipyardTransfer" => self.transfer(event, source()),
			"SetUserShipName" => self.rename(event, source()),
			"ModuleBuy" | "ModuleSell" | "ModuleStore" | "ModuleRetrieve" | "ModuleSwap"
			| "ModuleSellRemote" | "FetchRemoteModule" | "MassModuleStore" => {
				self.modules_changed(kind, event, &source())
			}
			// Engineering applies to the ship that the commander came in.
			"EngineerCraft" => {
				let ship = self.active.as_ref().map(|active| active.ship_id);
				self.mark_loadout(ship, &source());
				Some(())
			}
			"Died" => {
				if let Some(ship) = self.active_ship() {
					ship.possibly_lost = Some(source());
				}
				self.died_in = Some(std::mem::take(&mut self.vehicle));
				Some(())
			}
			"Resurrect" => self.resurrect(event, &source()),
			// Another commander starts with other ships.
			kind if starts_over(kind) => {
				*self = Self::with_limits(self.limits);
				Some(())
			}
			_ => return,
		};
		if applied.is_none() {
			self.omissions.invalid_events += 1;
			self.miss(sequence);
		}
	}

	/// The record may have said anything that is read here.
	fn miss(&mut self, sequence: u64) {
		self.missed = Some(sequence);
		self.vehicle = Vehicle::Unknown;
		self.died_in = None;
	}

	/// Counts a journal line that holds no readable event.
	///
	/// It may have been any of the events read here. So the ships, the stored modules and
	/// every loadout may be outdated until newer events state them again.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.miss(sequence);
	}

	fn active_ship(&mut self) -> Option<&mut Ship> {
		self.ships.get_mut(&self.active.as_ref()?.ship_id)
	}

	/// Makes sure that the ship has a record, unless the bound leaves it out.
	fn ensure(&mut self, id: u64, ship_type: &str, type_name: Option<String>, source: &Source) {
		if let Some(ship) = self.ships.get_mut(&id) {
			if ship_type.eq_ignore_ascii_case(&ship.model) {
				ship.model_name = type_name.or(ship.model_name.take());
				return;
			}
			// Another type under the same ID is another ship. Its sale is missing.
			self.remove(id, FormerReason::IdReused, source);
		}
		let ship_type = ship_type.to_ascii_lowercase();
		// The ship is there after all, so only a certain sale stays on record.
		self.former.retain(|former| {
			former.ship_id != id
				|| former.ship_type != ship_type
				|| !matches!(former.reason, FormerReason::NotListed | FormerReason::Lost)
		});
		if self.ships.len() >= self.limits.ships {
			self.omissions.ships += 1;
			self.missed = Some(source.evidence.sequence);
			return;
		}
		let ship = Ship {
			model: ship_type,
			model_name: type_name,
			name: None,
			ident: None,
			name_source: None,
			place: Place::unknown(source.clone()),
			listed: None,
			possibly_lost: None,
			loadout: None,
		};
		self.ships.insert(id, ship);
	}

	/// Moves a ship from the owned to the former ones.
	fn remove(&mut self, id: u64, reason: FormerReason, source: &Source) {
		let mut last_place = None;
		if self.active.as_ref().is_some_and(|a| a.ship_id == id) {
			self.active = None;
			self.settled = None;
			last_place.clone_from(&self.here);
		}
		let Some(ship) = self.ships.remove(&id) else {
			return;
		};
		if self.former.len() == self.limits.former_ships {
			self.former.pop_front();
			self.omissions.former_ships += 1;
		}
		self.former.push_back(FormerShip {
			ship_id: id,
			ship_type: ship.model,
			ship_type_name: ship.model_name,
			name: ship.name,
			reason,
			last_place: last_place.unwrap_or(ship.place),
			source: source.clone(),
		});
	}

	/// The active ship is no longer flown, and nothing says where it stayed.
	fn leave_active(&mut self, source: &Source) {
		if let Some(ship) = self.active_ship() {
			ship.place = Place::unknown(source.clone());
		}
		self.active = None;
	}

	/// Remembers a market and moves everything recorded at it along, because a
	/// carrier can turn up in another system.
	fn see_market(
		&mut self,
		id: u64,
		star_system: &str,
		station_name: Option<String>,
		source: &Source,
	) {
		let known = self.markets.get_mut(&id);
		let moved = known.as_ref().is_none_or(|m| m.star_system != star_system);
		if let Some(market) = known {
			star_system.clone_into(&mut market.star_system);
			market.station_name = station_name.or(market.station_name.take());
		} else if self.markets.len() < self.limits.markets {
			let market = Market {
				star_system: star_system.to_owned(),
				station_name,
			};
			self.markets.insert(id, market);
		} else {
			self.omissions.market_names += 1;
		}
		if moved {
			let ships = self.ships.values_mut().map(|ship| &mut ship.place);
			for place in ships.chain(&mut self.here) {
				place.follow(id, star_system, source);
			}
			for module in self.modules.iter_mut().flat_map(|m| &mut m.rows) {
				module.follow(id, star_system, source);
			}
		}
	}

	/// A place at a market, with the system last seen for it.
	fn at_market(&self, kind: PlaceKind, market_id: u64, source: Source) -> Place {
		let market = self.markets.get(&market_id);
		Place {
			kind,
			star_system: market.map(|market| market.star_system.clone()),
			market_id: Some(market_id),
			..Place::unknown(source)
		}
	}

	fn moved(&mut self, kind: &str, event: &Value, source: &Source) -> Option<()> {
		let flag = |key: &str| event[key] == true;
		// The commander's own ship stays behind.
		let without_ship = flag("Taxi") || flag("Multicrew") || flag("OnFoot");
		if kind == "Undocked" {
			let doubt = |here: &Place| self.place_missed_after(&here.source);
			let doubt = self.here.as_ref().is_some_and(doubt);
			if let Some(here) = self.here.as_mut().filter(|_| !without_ship) {
				here.market_id = None;
				// The event names no system, so it can't confirm a doubtful one.
				if !doubt {
					here.source = source.clone();
				}
			}
			return Some(());
		}
		let system = label(event, "StarSystem")?;
		let mut market_id = event["MarketID"].as_u64();
		let station_name = label(event, "StationName");
		if kind == "CarrierJump" {
			if let Some(id) = market_id {
				self.see_market(id, &system, station_name, source);
			} else {
				self.carrier_jumped = Some(source.evidence.sequence);
			}
		} else if kind == "Docked" || flag("Docked") {
			self.see_market(market_id?, &system, Some(station_name?), source);
		} else {
			market_id = None;
		}
		if !without_ship {
			self.here = Some(Place {
				kind: PlaceKind::Flown,
				star_system: Some(system),
				market_id,
				..Place::unknown(source.clone())
			});
		}
		Some(())
	}

	/// The markets that a full list names: its own station, then its rows.
	fn see_listed<'a>(
		&mut self,
		at: &Visit,
		rows: impl Iterator<Item = (Option<u64>, Option<&'a String>)>,
	) {
		let name = Some(at.station_name.clone());
		self.see_market(at.market_id, &at.star_system, name, &at.source);
		for (market_id, system) in rows {
			if let Some((id, system)) = market_id.zip(system) {
				self.see_market(id, system, None, &at.source);
			}
		}
	}

	fn list_ships(&mut self, event: &Value, source: Source) -> Option<()> {
		let here = event["ShipsHere"].as_array()?;
		let remote = event["ShipsRemote"].as_array()?;
		if here.len() + remote.len() > self.limits.ships {
			return None;
		}
		let at = visit(event, source)?;
		let mut rows = BTreeMap::new();
		let here = here.iter().map(|row| listed_ship(row, Some(&at), &at));
		for row in here.chain(remote.iter().map(|row| listed_ship(row, None, &at))) {
			let row = row?;
			// One ship in two places would be a guess.
			if rows.insert(row.ship_id, row).is_some() {
				return None;
			}
		}
		self.see_listed(
			&at,
			rows.values()
				.map(|row| (row.place.market_id, row.place.star_system.as_ref())),
		);
		let active = self.active.as_ref().map(|active| active.ship_id);
		let missing: Vec<u64> = self
			.ships
			.keys()
			.copied()
			.filter(|id| !rows.contains_key(id) && Some(*id) != active)
			.collect();
		for id in missing {
			self.remove(id, FormerReason::NotListed, &at.source);
			// Its sale was not captured, or the commander came in it.
			self.settled = None;
		}
		// Only ships without their commander are listed. They came another way.
		if active.is_some_and(|id| rows.contains_key(&id)) {
			self.active = None;
		}
		for (id, row) in rows {
			self.ensure(id, &row.ship_type, row.type_name, &at.source);
			let Some(ship) = self.ships.get_mut(&id) else {
				continue;
			};
			// The list has no destination, but the transfer order had.
			if row.place.kind != PlaceKind::InTransit || ship.place.kind != PlaceKind::InTransit {
				ship.place = row.place;
			}
			if ship.name != row.name || ship.name_source.is_none() {
				ship.name = row.name;
				ship.ident = None;
				ship.name_source = Some(at.source.clone());
			}
			ship.listed = Some(row.listing);
			ship.possibly_lost = None;
		}
		self.ships_listed = Some(at);
		Some(())
	}

	fn list_modules(&mut self, event: &Value, source: Source) -> Option<()> {
		let items = event["Items"].as_array()?;
		if items.len() > self.limits.stored_modules {
			return None;
		}
		let rows: Vec<_> = items.iter().map(stored_module).collect::<Option<_>>()?;
		let at = visit(event, source)?;
		self.see_listed(
			&at,
			rows.iter()
				.map(|row| (row.market_id, row.star_system.as_ref())),
		);
		self.modules = Some(StoredModules {
			at,
			rows,
			changed_since: None,
		});
		Some(())
	}

	fn fitted(&mut self, event: &Value, source: Source) -> Option<()> {
		let id = event["ShipID"].as_u64()?;
		let ship_type = label(event, "Ship")?;
		if event["Modules"].as_array()?.len() > self.limits.modules_per_ship {
			return None;
		}
		let loadout = loadout(event, source.clone())?;
		self.ensure(id, &ship_type, None, &source);
		if self.active.as_ref().is_none_or(|a| a.ship_id != id) {
			self.leave_active(&source);
			// Boarded where it was stored, unless a ship was flown since then.
			let place = self.ships.get(&id).map(|ship| &ship.place);
			if let Some(place) = place.filter(|place| place.kind != PlaceKind::Unknown)
				&& self.here.as_ref().is_none_or(|here| here.older_than(place))
			{
				self.here = Some(place.flown());
			}
		}
		self.board(id, source.clone());
		if let Some(ship) = self.ships.get_mut(&id) {
			ship.possibly_lost = None;
			ship.loadout = Some(loadout);
			if event["ShipName"].is_string() {
				ship.set_name(event, "ShipName", "ShipIdent", source);
			}
		}
		Some(())
	}

	fn board(&mut self, ship_id: u64, source: Source) {
		self.settled = Some(source.evidence.sequence);
		self.active = Some(Active { ship_id, source });
	}

	/// The commander leaves the active ship at a shipyard for another one.
	fn switch(&mut self, kind: &str, event: &Value, source: &Source) -> Option<()> {
		let market_id = event["MarketID"].as_u64()?;
		// A purchase does not state the new ship's ID. ShipyardNew follows.
		let next = if kind == "ShipyardSwap" {
			Some((event["ShipID"].as_u64()?, label(event, "ShipType")?))
		} else {
			None
		};
		let stored = event["StoreShipID"].as_u64();
		if let Some(id) = stored {
			self.ensure(id, &label(event, "StoreOldShip")?, None, source);
		}
		if let Some((id, ship_type)) = &next {
			let type_name = label(event, "ShipType_Localised");
			self.ensure(*id, ship_type, type_name, source);
		}
		if let Some(id) = event["SellShipID"].as_u64() {
			self.remove(id, FormerReason::Sold, source);
		}
		self.leave_active(source);
		let place = self.at_market(PlaceKind::Stored, market_id, source.clone());
		// After a taxi ride the ship left behind is named too. It has a place.
		if let Some(ship) = stored.and_then(|id| self.ships.get_mut(&id))
			&& ship.place.kind == PlaceKind::Unknown
		{
			ship.place = place.clone();
		}
		self.here = Some(place.flown());
		self.settled = None;
		if let Some((id, _)) = next {
			self.board(id, source.clone());
		}
		Some(())
	}

	fn new_ship(&mut self, kind: &str, event: &Value, source: Source) -> Option<()> {
		let id = event["NewShipID"].as_u64()?;
		let ship_type = label(event, "ShipType")?;
		// Even the same type under this ID would be an earlier ship, unless the
		// new one is boarded already.
		if self.active.as_ref().is_none_or(|a| a.ship_id != id) {
			self.remove(id, FormerReason::IdReused, &source);
		}
		let type_name = label(event, "ShipType_Localised");
		self.ensure(id, &ship_type, type_name, &source);
		// A redeemed ship waits in the shipyard. A bought one is boarded.
		if kind == "ShipyardNew" {
			self.leave_active(&source);
			self.board(id, source);
		}
		Some(())
	}

	fn sell(&mut self, event: &Value, source: &Source) -> Option<()> {
		let id = event["SellShipID"]
			.as_u64()
			.or_else(|| event["SellShipId"].as_u64())?;
		self.remove(id, FormerReason::Sold, source);
		Some(())
	}

	fn transfer(&mut self, event: &Value, source: Source) -> Option<()> {
		let id = event["ShipID"].as_u64()?;
		let market_id = event["MarketID"].as_u64()?;
		let type_name = label(event, "ShipType_Localised");
		self.ensure(id, &label(event, "ShipType")?, type_name, &source);
		if self.active.as_ref().is_some_and(|a| a.ship_id == id) {
			self.active = None;
		}
		let mut place = self.at_market(PlaceKind::InTransit, market_id, source);
		place.arrival_due_at = arrival(event);
		if let Some(ship) = self.ships.get_mut(&id) {
			ship.place = place;
		}
		Some(())
	}

	fn rename(&mut self, event: &Value, source: Source) -> Option<()> {
		let id = event["ShipID"].as_u64()?;
		self.ensure(id, &label(event, "Ship")?, None, &source);
		if let Some(ship) = self.ships.get_mut(&id) {
			ship.set_name(event, "UserShipName", "UserShipId", source);
		}
		Some(())
	}

	fn mark_loadout(&mut self, ship: Option<u64>, source: &Source) {
		if let Some((loadout, _)) = ship
			.and_then(|id| self.ships.get_mut(&id))
			.and_then(|ship| ship.loadout.as_mut())
		{
			loadout.changed_since = Some(source.clone());
		}
	}

	/// Only marks what is out of date. The game writes a new `StoredModules`
	/// right away, and a new `Loadout` on leaving outfitting.
	fn modules_changed(&mut self, kind: &str, event: &Value, source: &Source) -> Option<()> {
		if !matches!(kind, "ModuleSellRemote" | "FetchRemoteModule") {
			let id = event["ShipID"]
				.as_u64()
				.or_else(|| event["ShipId"].as_u64())?;
			self.mark_loadout(Some(id), source);
		}
		let storage_changed = match kind {
			"ModuleSell" | "ModuleSwap" => false,
			"ModuleBuy" => !event["StoredItem"].is_null(),
			_ => true,
		};
		if let Some(modules) = self.modules.as_mut().filter(|_| storage_changed) {
			modules.changed_since = Some(source.clone());
		}
		Some(())
	}

	/// `free` gives up the ship that was destroyed. It is certain which one only
	/// when the commander was in it. The other options keep the ship.
	fn resurrect(&mut self, event: &Value, source: &Source) -> Option<()> {
		let free = event["Option"].as_str()? == "free";
		let in_ship = self.died_in.take() == Some(Vehicle::Ship);
		let active = self.active.as_ref().map(|active| active.ship_id);
		if !free {
			if let Some(ship) = self.active_ship() {
				ship.possibly_lost = None;
			}
		} else if let Some(id) = active.filter(|_| in_ship && !self.flown_in_doubt()) {
			self.remove(id, FormerReason::Lost, source);
			self.here = None;
		} else {
			// The free ship is another one, and its Loadout follows.
			self.settled = None;
		}
		Some(())
	}

	fn missed_after(&self, source: &Source) -> bool {
		self.missed >= Some(source.evidence.sequence)
	}

	/// The same for a place, which an unnamed carrier can also have changed.
	fn place_missed_after(&self, source: &Source) -> bool {
		self.missed.max(self.carrier_jumped) >= Some(source.evidence.sequence)
	}

	fn flown_in_doubt(&self) -> bool {
		self.settled.is_none() || self.missed >= self.settled
	}

	/// Whether a ship may be missing, gone or elsewhere.
	///
	/// That is so if there is no full list, nothing says which ship is flown or where
	/// another one is, or something may have been missed since the list, the last
	/// boarding or a place. A new `StoredShips` alone does not always end it, because it
	/// leaves out the ship that the commander came in.
	///
	/// This is only about the records applied so far. The caller has to know whether
	/// there are later ones.
	#[must_use]
	pub fn ships_may_be_outdated(&self) -> bool {
		let here = self.here.as_ref().filter(|_| self.active.is_some());
		self.flown_in_doubt()
			|| here.is_some_and(|here| self.place_missed_after(&here.source))
			|| self.ships.iter().any(|(id, ship)| match ship.place.kind {
				// Left without a captured swap, or not listed yet.
				PlaceKind::Unknown => self.active.as_ref().is_none_or(|a| a.ship_id != *id),
				// A list confirms the transfer, but not where it goes.
				PlaceKind::InTransit => self.place_missed_after(&ship.place.source),
				_ => false,
			})
			|| self
				.ships_listed
				.as_ref()
				.is_none_or(|at| self.place_missed_after(&at.source))
	}

	/// Whether the stored modules may differ from the last full list.
	///
	/// That is so if there is no list, if a module changed after it, or if something may
	/// have been missed since. The next `StoredModules` ends it.
	#[must_use]
	pub fn modules_may_be_outdated(&self) -> bool {
		self.modules.as_ref().is_none_or(|modules| {
			modules.changed_since.is_some() || self.place_missed_after(&modules.at.source)
		})
	}

	/// The ship that the commander boarded last. `None` if no event says which ship that
	/// is.
	///
	/// A `StoredShips` that lists the active ship ends this: the commander came another
	/// way, for example in a taxi. So do the sale, the transfer and the certain loss of the
	/// ship. So does buying a ship, until the event that gives the new ship's ID.
	#[must_use]
	pub fn active(&self) -> Option<&Active> {
		self.active.as_ref()
	}

	/// Where and when the last `StoredShips` was written. `None` if there was none.
	///
	/// The transfer prices and times in a [`Place`] are for a transfer to that station.
	#[must_use]
	pub fn ships_listed(&self) -> Option<&Visit> {
		self.ships_listed.as_ref()
	}

	/// Where and when the last `StoredModules` was written. `None` if there was none, so
	/// that no stored module is known.
	///
	/// The transfer costs and times in a [`StoredModule`] are for a transfer to that
	/// station.
	#[must_use]
	pub fn modules_listed(&self) -> Option<&Visit> {
		self.modules.as_ref().map(|modules| &modules.at)
	}

	/// The latest event that changed the stored modules after the last `StoredModules`.
	/// `None` if none was seen.
	#[must_use]
	pub fn modules_changed_since(&self) -> Option<&Source> {
		self.modules.as_ref()?.changed_since.as_ref()
	}

	/// The number of ships that [`OwnedShips::ships`] gives.
	#[must_use]
	pub fn ship_count(&self) -> usize {
		self.ships.len()
	}

	/// The ships known to be owned: the active one first, then by ID.
	#[must_use]
	pub fn ships(&self) -> Vec<ShipRow> {
		let active = self.active.as_ref().map(|active| active.ship_id);
		let others = self.ships.keys().copied().filter(|id| Some(*id) != active);
		active
			.into_iter()
			.chain(others)
			.filter_map(|id| self.ship(id))
			.collect()
	}

	/// One owned ship by its ID. `None` if no such ship is known to be owned.
	#[must_use]
	pub fn ship(&self, id: u64) -> Option<ShipRow> {
		let ship = self.ships.get(&id)?;
		let active = self.active.as_ref().is_some_and(|a| a.ship_id == id);
		let place = self.here.as_ref().filter(|_| active).unwrap_or(&ship.place);
		let loadout = ship.loadout.as_ref().map(|(summary, _)| {
			let mut summary = summary.clone();
			summary.may_be_outdated =
				summary.changed_since.is_some() || self.missed_after(&summary.source);
			summary
		});
		Some(ShipRow {
			ship_id: id,
			active,
			ship_type: ship.model.clone(),
			ship_type_name: ship.model_name.clone(),
			name: ship.name.clone(),
			ident: ship.ident.clone(),
			name_source: ship.name_source.clone(),
			place: self.named(place),
			possibly_lost: ship.possibly_lost.clone(),
			last_listing: ship.listed.clone(),
			loadout,
		})
	}

	/// The modules in the ship's last `Loadout`, in the game's order.
	///
	/// Empty if the ship is not known or has no `Loadout`. An empty slot is not in the
	/// list. Check [`LoadoutSummary::may_be_outdated`] for changes since then.
	#[must_use]
	pub fn fitted_modules(&self, id: u64) -> &[FittedModule] {
		self.ships
			.get(&id)
			.and_then(|ship| ship.loadout.as_ref())
			.map_or(&[], |(_, modules)| modules)
	}

	/// The modules in the last `StoredModules`, in the game's order. Empty if there was
	/// none: see [`OwnedShips::modules_listed`].
	pub fn stored_modules(&self) -> impl ExactSizeIterator<Item = StoredModule> {
		let rows = self.modules.as_ref().map_or(&[][..], |m| &m.rows);
		rows.iter().map(|row| StoredModule {
			station_name: self.station_name(row.market_id),
			..row.clone()
		})
	}

	/// Ships that the commander no longer has, or that a list left out. The latest comes
	/// first.
	///
	/// One that turns out to be there after all moves back to the owned ships, if the
	/// reason was [`FormerReason::NotListed`] or [`FormerReason::Lost`].
	pub fn former_ships(&self) -> impl ExactSizeIterator<Item = FormerShip> {
		self.former.iter().rev().map(|ship| FormerShip {
			last_place: self.named(&ship.last_place),
			..ship.clone()
		})
	}

	fn named(&self, place: &Place) -> Place {
		Place {
			station_name: self.station_name(place.market_id),
			..place.clone()
		}
	}

	fn station_name(&self, market_id: Option<u64>) -> Option<String> {
		self.markets.get(&market_id?)?.station_name.clone()
	}

	/// What was left out or could not be read.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

/// The station where a full list was written.
fn visit(event: &Value, source: Source) -> Option<Visit> {
	Some(Visit {
		star_system: label(event, "StarSystem")?,
		station_name: label(event, "StationName")?,
		market_id: event["MarketID"].as_u64()?,
		source,
	})
}

/// When an ordered transfer is due: the event's time plus `TransferTime`.
fn arrival(event: &Value) -> Option<String> {
	let ordered = DateTime::parse_from_rfc3339(event["timestamp"].as_str()?).ok()?;
	let wait = TimeDelta::try_seconds(event["TransferTime"].as_i64()?)?;
	let due = ordered.with_timezone(&Utc).checked_add_signed(wait)?;
	Some(due.to_rfc3339_opts(SecondsFormat::Secs, true))
}
