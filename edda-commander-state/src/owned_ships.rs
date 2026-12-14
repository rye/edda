//! Ships that the commander owns, where each one is, and their modules.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! `StoredShips`, `Loadout` and `StoredModules` are full statements at their
//! time. Between them, ship trades are applied; module changes only mark the
//! older statement. A ship leaves the list only with a reason.
mod rows;
#[cfg(test)]
mod tests;

use crate::unsold_data::{Evidence, evidence, label};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
pub use rows::{
	Engineering, FittedModule, FormerReason, FormerShip, Listing, LoadoutSummary, Place, PlaceKind,
	ShipRow, StoredEngineering, StoredModule, Visit,
};
use rows::{listed_ship, loadout, stored_module};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	pub ships: usize,
	pub modules_per_ship: usize,
	pub stored_modules: usize,
	/// Markets whose system and station name are remembered.
	pub markets: usize,
	pub former_ships: usize,
}

pub const LIMITS: Limits = Limits {
	ships: 1_000,
	modules_per_ship: 256,
	stored_modules: 2_000,
	markets: 20_000,
	former_ships: 256,
};

/// The journal event that states a fact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
	pub event: String,
	#[serde(flatten)]
	pub evidence: Evidence,
}

/// The ship that the commander flew last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
	pub ship_id: u64,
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
	station_name: String,
}

#[derive(Clone, Debug, PartialEq)]
struct StoredModules {
	at: Visit,
	rows: Vec<StoredModule>,
	changed_since: Option<Source>,
}

/// Facts that a bound or a malformed event kept out. All zero means that the
/// journal prefix was reduced in full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	pub ships: u64,
	pub former_ships: u64,
	pub market_names: u64,
	/// Events too malformed or too long to use. They changed nothing.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

impl Omissions {
	#[must_use]
	pub fn truncated(self) -> bool {
		self != Self::default()
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct OwnedShips {
	limits: Limits,
	ships: BTreeMap<u64, Ship>,
	active: Option<Active>,
	/// Where the commander last flew their own ship: the active ship's place.
	here: Option<Place>,
	markets: BTreeMap<u64, Market>,
	ships_listed: Option<Visit>,
	modules: Option<StoredModules>,
	former: VecDeque<FormerShip>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Default for OwnedShips {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl OwnedShips {
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			ships: BTreeMap::new(),
			active: None,
			here: None,
			markets: BTreeMap::new(),
			ships_listed: None,
			modules: None,
			former: VecDeque::new(),
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source {
			event: kind.to_owned(),
			evidence: evidence(event, sequence),
		};
		let applied = match kind {
			"Location" | "FSDJump" | "CarrierJump" | "Docked" | "Undocked" => {
				self.moved(kind, event, source())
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
				Some(())
			}
			"Resurrect" => self.resurrect(event, &source()),
			// Another commander starts with other ships.
			"ClearSavedGame" | "NewCommander" => {
				*self = Self::with_limits(self.limits);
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

	fn learn_market(&mut self, id: u64, star_system: &str, station_name: &str) {
		if self.markets.contains_key(&id) || self.markets.len() < self.limits.markets {
			let market = Market {
				star_system: star_system.to_owned(),
				station_name: station_name.to_owned(),
			};
			self.markets.insert(id, market);
		} else {
			self.omissions.market_names += 1;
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

	fn moved(&mut self, kind: &str, event: &Value, source: Source) -> Option<()> {
		let flag = |key: &str| event[key] == true;
		// The commander's own ship stays behind.
		let without_ship = flag("Taxi") || flag("Multicrew") || flag("OnFoot");
		if kind == "Undocked" {
			if let Some(here) = self.here.as_mut().filter(|_| !without_ship) {
				here.market_id = None;
				here.source = source;
			}
			return Some(());
		}
		let system = label(event, "StarSystem")?;
		let mut market_id = None;
		if kind == "Docked" || flag("Docked") {
			let id = event["MarketID"].as_u64()?;
			self.learn_market(id, &system, &label(event, "StationName")?);
			market_id = Some(id);
		}
		let mut aboard = !without_ship;
		if kind == "CarrierJump" && market_id.is_some() {
			// The carrier takes every ship along that is docked or stored on it.
			aboard |= self.here.as_ref().is_some_and(|h| h.market_id == market_id);
			for ship in self.ships.values_mut() {
				if ship.place.kind == PlaceKind::Stored && ship.place.market_id == market_id {
					ship.place = Place {
						kind: PlaceKind::Stored,
						star_system: Some(system.clone()),
						market_id,
						..Place::unknown(source.clone())
					};
				}
			}
		}
		if aboard {
			self.here = Some(Place {
				kind: PlaceKind::Flown,
				star_system: Some(system),
				market_id,
				..Place::unknown(source)
			});
		}
		Some(())
	}

	/// The station where a full list was written.
	fn visit(&mut self, event: &Value, source: Source) -> Option<Visit> {
		let visit = Visit {
			star_system: label(event, "StarSystem")?,
			station_name: label(event, "StationName")?,
			market_id: event["MarketID"].as_u64()?,
			source,
		};
		self.learn_market(visit.market_id, &visit.star_system, &visit.station_name);
		Some(visit)
	}

	fn list_ships(&mut self, event: &Value, source: Source) -> Option<()> {
		let here = event["ShipsHere"].as_array()?;
		let remote = event["ShipsRemote"].as_array()?;
		if here.len() + remote.len() > self.limits.ships {
			return None;
		}
		let at = self.visit(event, source)?;
		let mut rows = BTreeMap::new();
		let here = here.iter().map(|row| listed_ship(row, Some(&at), &at));
		for row in here.chain(remote.iter().map(|row| listed_ship(row, None, &at))) {
			let row = row?;
			// One ship in two places would be a guess.
			if rows.insert(row.ship_id, row).is_some() {
				return None;
			}
		}
		let active = self.active.as_ref().map(|active| active.ship_id);
		let missing: Vec<u64> = self
			.ships
			.keys()
			.copied()
			.filter(|id| !rows.contains_key(id) && Some(*id) != active)
			.collect();
		for id in missing {
			self.remove(id, FormerReason::NotListed, &at.source);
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
		let rows = items.iter().map(stored_module).collect::<Option<_>>()?;
		self.modules = Some(StoredModules {
			at: self.visit(event, source)?,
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
				self.here = Some(Place {
					kind: PlaceKind::Flown,
					star_system: place.star_system.clone(),
					market_id: place.market_id,
					..Place::unknown(place.source.clone())
				});
			}
		}
		self.active = Some(Active {
			ship_id: id,
			source: source.clone(),
		});
		if let Some(ship) = self.ships.get_mut(&id) {
			ship.possibly_lost = None;
			ship.loadout = Some(loadout);
			if event["ShipName"].is_string() {
				ship.set_name(event, "ShipName", "ShipIdent", source);
			}
		}
		Some(())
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
		self.here = Some(Place {
			kind: PlaceKind::Flown,
			..place
		});
		self.active = next.map(|(ship_id, _)| Active {
			ship_id,
			source: source.clone(),
		});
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
			self.active = Some(Active {
				ship_id: id,
				source,
			});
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

	/// `free` is the choice to give the destroyed ship up. The others keep it.
	fn resurrect(&mut self, event: &Value, source: &Source) -> Option<()> {
		let free = event["Option"].as_str()? == "free";
		let active = self.active.as_ref().map(|active| active.ship_id);
		if let Some(ship) = self.active_ship()
			&& ship.possibly_lost.take().is_some()
			&& free
			&& let Some(id) = active
		{
			self.remove(id, FormerReason::Lost, source);
			self.here = None;
		}
		Some(())
	}

	fn missed_after(&self, source: &Source) -> bool {
		self.missed
			.is_some_and(|missed| missed > source.evidence.sequence)
	}

	/// Whether a ship may be missing, gone or elsewhere: there is no full list,
	/// or something may have been missed since the list or the last boarding.
	#[must_use]
	pub fn ships_may_be_outdated(&self) -> bool {
		self.ships_listed
			.as_ref()
			.is_none_or(|at| self.missed_after(&at.source))
			|| self
				.active
				.as_ref()
				.is_some_and(|active| self.missed_after(&active.source))
	}

	/// Whether the stored modules may differ from the last full list.
	#[must_use]
	pub fn modules_may_be_outdated(&self) -> bool {
		self.modules.as_ref().is_none_or(|modules| {
			modules.changed_since.is_some() || self.missed_after(&modules.at.source)
		})
	}

	#[must_use]
	pub fn active(&self) -> Option<&Active> {
		self.active.as_ref()
	}

	/// Where the last full list of stored ships was written. Its transfer
	/// prices and times are for a transfer to that station.
	#[must_use]
	pub fn ships_listed(&self) -> Option<&Visit> {
		self.ships_listed.as_ref()
	}

	/// The same for the stored modules.
	#[must_use]
	pub fn modules_listed(&self) -> Option<&Visit> {
		self.modules.as_ref().map(|modules| &modules.at)
	}

	/// The latest module change after the last full list.
	#[must_use]
	pub fn modules_changed_since(&self) -> Option<&Source> {
		self.modules.as_ref()?.changed_since.as_ref()
	}

	#[must_use]
	pub fn ship_count(&self) -> usize {
		self.ships.len()
	}

	/// Owned ships: the active one first, then by ID.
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
	#[must_use]
	pub fn fitted_modules(&self, id: u64) -> &[FittedModule] {
		self.ships
			.get(&id)
			.and_then(|ship| ship.loadout.as_ref())
			.map_or(&[], |(_, modules)| modules)
	}

	/// The modules in the last `StoredModules`, in the game's order.
	pub fn stored_modules(&self) -> impl ExactSizeIterator<Item = StoredModule> {
		let rows = self.modules.as_ref().map_or(&[][..], |m| &m.rows);
		rows.iter().map(|row| StoredModule {
			station_name: self.station_name(row.market_id),
			..row.clone()
		})
	}

	/// Ships that left the list, the latest first.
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
		let market = self.markets.get(&market_id?)?;
		Some(market.station_name.clone())
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

/// When an ordered transfer is due: the event's time plus `TransferTime`.
fn arrival(event: &Value) -> Option<String> {
	let ordered = DateTime::parse_from_rfc3339(event["timestamp"].as_str()?).ok()?;
	let wait = TimeDelta::try_seconds(event["TransferTime"].as_i64()?)?;
	let due = ordered.with_timezone(&Utc).checked_add_signed(wait)?;
	Some(due.to_rfc3339_opts(SecondsFormat::Secs, true))
}
