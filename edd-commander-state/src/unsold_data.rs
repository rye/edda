//! Exploration and exobiology data that the commander holds and has not sold, and what
//! sales and deaths did to it.
//!
//! The commander gets data by scanning and mapping bodies and by sampling organisms. The
//! game pays for it only when it is sold, and a death can lose it. The journal never
//! lists what is held. So [`UnsoldData`] adds and removes it event by event:
//!
//! - A `Scan` or `SAAScanComplete` holds the body, and a `ScanOrganic` with the
//!   `ScanType` `Analyse` holds the organism. Doing it again holds nothing more. But a
//!   sale or a loss is not remembered: a body that is scanned after it is held again.
//! - `SellExplorationData` and `MultiSellExplorationData` name systems, and all that is
//!   held for them is gone. `SellOrganicData` names species, and one organism is gone for
//!   each.
//! - `Died` loses the organisms. What it does to the exploration data depends on where
//!   the commander was: see [`DeathRule`].
//! - A commander reset clears everything. That is neither a sale nor a loss.
//!
//! What a navigation beacon hands out can't be sold and is not held. Neither is the map
//! of a ring, which the game does not buy.
//!
//! # When it is not certain
//!
//! If it is not clear that something is gone, it stays and is marked.
//!
//! - A sale names its systems without their addresses. The address comes from earlier
//!   events with that name. If several systems had the name, nothing is cleared, and each
//!   of them that is held is marked as *possibly sold*.
//! - After a death that may or may not have lost the exploration data, all of it stays,
//!   and each system is marked as *possibly lost*.
//! - A sale of samples does not name the body. The oldest one that fits is taken, and
//!   others that fit are marked as [ambiguous](OrganismRow::body_ambiguous).
//!
//! [`UnsoldData::may_overstate`] says whether something listed may be gone. What the
//! commander collected or sold while no journal was recorded is not known.
//!
//! # What it is worth
//!
//! All estimates are in credits.
//!
//! - A scanned or mapped body has the value that a formula of the community gives, in the
//!   crate `edd-exploration-scoring`. For a planet it has the bonuses for a first
//!   discovery and a first map, by what the scan said, and the one for using few probes.
//!   For a star it has no bonus.
//! - A discovery scan, the *honk*, adds a third of the scan value of each body, without
//!   bonuses and without the arrival star. For a planet that is at least 500 credits, and
//!   so much is also added for each body that was not scanned. A system where nothing
//!   else is held adds nothing.
//! - An organism has the value that the commander last got for that species. If they
//!   never sold one, its value is not known. The bonus for the first to log it is
//!   [apart](ExobiologyTotals::possible_first_logged_bonus).
//!
//! What has no known value is left out of the sum, and counted. So the estimate is too
//! low then.
pub(crate) mod held;
#[cfg(test)]
mod tests;

use crate::event::starts_over;
use crate::fields::{credits, label, optional_decimal};
use crate::vehicle::ship_was_lost;
use crate::{Evidence, Vehicle};
use chrono::DateTime;
pub(crate) use edd_exploration_scoring::body_value::BodyValueInput;
use held::{Body, Organism, System};
pub use held::{ExobiologyTotals, ExplorationTotals, OrganismRow, SystemRow, Unvalued};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};

/// How much an [`UnsoldData`] keeps. What does not fit is counted in [`Omissions`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// The most bodies held. A further one is left out.
	pub unsold_bodies: usize,
	/// The most organisms held. A further one is left out.
	pub unsold_organisms: usize,
	/// The most discovery scans of systems without a held body. A further one is left
	/// out.
	pub discovery_scans: usize,
	/// The most names of systems, which are needed to find what a sale clears. A further
	/// one is left out.
	pub system_names: usize,
	/// The most species whose value is known from a sale. A further one is left out.
	pub species_values: usize,
	/// The most sales. The oldest is dropped.
	pub sales: usize,
	/// The most rows in [`ExplorationSale::systems`]. A sale clears all the systems it
	/// names, also those without a row.
	pub systems_per_sale: usize,
	/// The most deaths. The oldest is dropped.
	pub losses: usize,
	/// The most bodies and organisms in all kept deaths together. The oldest deaths are
	/// dropped, but never the latest.
	pub lost_items: usize,
}

/// The limits of [`UnsoldData::default`].
///
/// - Held: 100,000 bodies, 10,000 organisms, and 100,000 discovery scans.
/// - Known: 200,000 names of systems, and the values of 1,024 species.
/// - Sales: 256, with 64 systems each.
/// - Deaths: 64, with 110,000 bodies and organisms in all.
pub const LIMITS: Limits = Limits {
	unsold_bodies: 100_000,
	unsold_organisms: 10_000,
	discovery_scans: 100_000,
	system_names: 200_000,
	species_values: 1_024,
	sales: 256,
	systems_per_sale: 64,
	losses: 64,
	lost_items: 110_000,
};

/// What became of one system named in a sale.
///
/// JSON has it in snake case, such as `nothing_held`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SaleMatch {
	/// Something was held for it, and is gone now.
	Cleared,
	/// Several systems had this name in the journal. Nothing was cleared, and those that
	/// are held are marked as possibly sold.
	Ambiguous,
	/// The system is known, but nothing was held for it. Also if the same sale has named
	/// it before.
	NothingHeld,
	/// No event gave the address of a system with this name.
	UnknownName,
}

/// One system named in a sale of exploration data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SoldSystem {
	/// The name in the sale, cut off after 256 characters.
	pub system_name: String,
	/// The game's address of the system. `None` if the name fits none or several. JSON
	/// has it as text.
	#[serde(serialize_with = "optional_decimal")]
	pub system_address: Option<u64>,
	/// What the sale did to the system. In JSON the name is `match`.
	#[serde(rename = "match")]
	pub outcome: SaleMatch,
	/// How many bodies were held for it just before the sale. 0 unless it was
	/// [`Cleared`](SaleMatch::Cleared).
	pub bodies_held: u64,
	/// How many bodies the sale says it had. `None` if it doesn't say: only a
	/// `MultiSellExplorationData` does.
	pub bodies_reported: Option<u64>,
	/// What the held data was estimated to be worth, with `discovery_scan_credits`.
	/// `None` if nothing was held or could be valued.
	pub estimated_credits: Option<u64>,
	/// The part of the estimate for the discovery scan. `None` if there was none.
	pub discovery_scan_credits: Option<u64>,
}

/// What the game says a sale paid. `None` in a field means that the event did not say it,
/// or not in a usable way.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReportedCredits {
	/// The value without bonuses: `BaseValue`, or the sum of `Value` over all organisms.
	pub base_value: Option<u64>,
	/// The bonuses: `Bonus`, or the sum of `Bonus` over all organisms.
	pub bonus: Option<u64>,
	/// `base_value` plus `bonus`. Estimates are compared with this.
	pub value: Option<u64>,
	/// `TotalEarnings`, what the commander got. It can be less than `value`, and the event
	/// does not say why. A sale of organisms does not have it, so take `value` there.
	pub total_earnings: Option<u64>,
}

/// What a sale of exploration data named, and what it cleared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExplorationSale {
	/// How many systems the sale names. The next four add up to it.
	pub systems_listed: u64,
	/// How many of them were [`Cleared`](SaleMatch::Cleared).
	pub systems_cleared: u64,
	/// How many were [`Ambiguous`](SaleMatch::Ambiguous).
	pub systems_ambiguous: u64,
	/// How many were [`NothingHeld`](SaleMatch::NothingHeld).
	pub systems_nothing_held: u64,
	/// How many were [`UnknownName`](SaleMatch::UnknownName).
	pub systems_unknown_name: u64,
	/// How many bodies the sale says it had in all systems. `None` if it did not say so
	/// for each of them.
	pub bodies_reported: Option<u64>,
	/// What was held for the cleared systems just before the sale.
	pub held: ExplorationTotals,
	/// The systems in the order of the sale, at most [`Limits::systems_per_sale`].
	pub systems: Vec<SoldSystem>,
	/// Whether the sale named more systems than `systems` has.
	pub systems_truncated: bool,
}

/// What a sale of samples named, and what it cleared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExobiologySale {
	/// How many organisms the sale names. The next two add up to it.
	pub organisms_listed: u64,
	/// How many of them were held, and are gone now.
	pub organisms_cleared: u64,
	/// How many did not fit any that was held.
	pub organisms_nothing_held: u64,
	/// What was held of the cleared organisms. The estimate uses the values from before
	/// this sale.
	pub held: ExobiologyTotals,
}

/// What was sold. In JSON the field `kind` says which, as `exploration` or `exobiology`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SaleDetail {
	/// Scans and maps, sold with `SellExplorationData` or `MultiSellExplorationData`.
	Exploration(ExplorationSale),
	/// Samples of organisms, sold with `SellOrganicData`.
	Exobiology(ExobiologySale),
}

/// One sale, with what it paid and what it cleared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sale {
	/// The record of the sale.
	pub evidence: Evidence,
	/// What the game says it paid.
	pub reported: ReportedCredits,
	/// What the cleared data was estimated to be worth just before the sale. `None` if
	/// nothing was cleared or could be valued.
	pub estimated_credits: Option<u64>,
	/// [`ReportedCredits::value`] minus `estimated_credits`, to see how good the
	/// estimates are. `None` if one of them is.
	pub reported_minus_estimated: Option<i64>,
	/// What was sold. In JSON its fields are beside those of the sale.
	#[serde(flatten)]
	pub detail: SaleDetail,
}

/// What a death is taken to have cost.
///
/// The journal does not say it. The rule follows what players have reported, and is not
/// an official one. Samples are lost with either rule. JSON has it in snake case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathRule {
	/// The commander lost their ship, and with it all exploration data.
	///
	/// The next event read here can be a `Resurrect`, which says whether the ship was
	/// lost. It decides, if the commander died in the ship or if it is
	/// [not known](Vehicle::Unknown) where. Without it, a death in the ship has this
	/// rule.
	EverythingLost,
	/// Any other death, for example on foot or in a surface vehicle. The exploration data
	/// stays on the list of what is held, and is marked as possibly lost.
	ExplorationPossiblyLost,
}

/// One death, and what it is taken to have cost.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Death {
	/// The `Died` record.
	pub evidence: Evidence,
	/// What the commander was in or on when they died.
	pub vehicle: Vehicle,
	/// What it is taken to have cost.
	pub rule: DeathRule,
}

/// The discovery scan of a system without a held scan.
#[derive(Clone, Debug, PartialEq)]
struct DiscoveryScan {
	body_count: u64,
	/// The first death after it that may have lost it.
	possibly_lost: Option<Evidence>,
}

/// What a lost ship took besides the recorded loss. `Resurrect` can undo it.
#[derive(Clone, Debug, Default, PartialEq)]
struct ShipLoss {
	discovery_scans: BTreeMap<u64, DiscoveryScan>,
	missed_clearing: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Loss {
	death: Death,
	systems: BTreeMap<u64, System>,
	organisms: Vec<Organism>,
}

impl Loss {
	fn items(&self) -> usize {
		self.organisms.len() + self.systems.values().map(|s| s.bodies.len()).sum::<usize>()
	}
}

/// One death with the total of what it lost.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LossRow {
	/// The death. In JSON its fields are beside the others.
	#[serde(flatten)]
	pub death: Death,
	/// The exploration data that is counted as lost. All 0 or `None` with
	/// [`DeathRule::ExplorationPossiblyLost`].
	pub exploration: ExplorationTotals,
	/// The samples that were lost. Their estimate uses the values that are known today,
	/// not those at the time of the death.
	pub exobiology: ExobiologyTotals,
}

/// Something that was lost, with the death that lost it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Lost<T> {
	/// The `Died` record.
	pub lost: Evidence,
	/// What was lost: a [`SystemRow`] or an [`OrganismRow`]. In JSON its fields are
	/// beside `lost`.
	#[serde(flatten)]
	pub row: T,
}

/// What could not be used or kept since the last commander reset. All 0 means that
/// nothing was left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Scans and maps of bodies that did not fit [`Limits::unsold_bodies`].
	pub unsold_bodies: u64,
	/// Samples that did not fit [`Limits::unsold_organisms`].
	pub unsold_organisms: u64,
	/// Discovery scans that did not fit [`Limits::discovery_scans`].
	pub discovery_scans: u64,
	/// Events with the name of a system that did not fit [`Limits::system_names`].
	/// Several in a row from one system count once.
	pub system_names: u64,
	/// Values of species that a sale gave and that did not fit
	/// [`Limits::species_values`].
	pub species_values: u64,
	/// Old sales that were dropped.
	pub sales: u64,
	/// Old deaths that were dropped, with what they lost.
	pub losses: u64,
	/// Scans, maps, discovery scans and samples that lack something needed. They added
	/// nothing.
	pub invalid_events: u64,
	/// Sales that were too malformed to use. They cleared nothing, so what is held can be
	/// too much.
	pub invalid_sales: u64,
	/// Journal lines that could not be read as an event. Each may have been a sale or a
	/// death.
	pub unreadable_lines: u64,
}

impl Omissions {
	/// Whether anything was left out, for any reason.
	#[must_use]
	pub fn truncated(self) -> bool {
		self != Self::default()
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Named {
	One(u64),
	Several,
}

/// The data that the commander holds, with the latest sales and deaths.
#[derive(Clone, Debug, PartialEq)]
pub struct UnsoldData {
	limits: Limits,
	systems: BTreeMap<u64, System>,
	bodies: usize,
	organisms: Vec<Organism>,
	/// By system, for systems without a held scan.
	discovery_scans: BTreeMap<u64, DiscoveryScan>,
	names: HashMap<String, Named>,
	current: Option<(u64, String)>,
	species_values: BTreeMap<String, u64>,
	sales: VecDeque<Sale>,
	// None if no sale was evicted or any evicted sale had no usable time.
	latest_omitted_sale: Option<DateTime<chrono::FixedOffset>>,
	losses: VecDeque<Loss>,
	vehicle: Vehicle,
	/// Whether the last event read here was `Died`.
	awaiting_resurrect: bool,
	/// Kept only while awaiting `Resurrect`.
	ship_loss: ShipLoss,
	/// A sale, death or name went missing since the last certain ship loss.
	missed_clearing: bool,
	omissions: Omissions,
}

impl Default for UnsoldData {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl UnsoldData {
	/// An empty state with other limits than [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			systems: BTreeMap::new(),
			bodies: 0,
			organisms: Vec::new(),
			discovery_scans: BTreeMap::new(),
			names: HashMap::new(),
			current: None,
			species_values: BTreeMap::new(),
			sales: VecDeque::new(),
			latest_omitted_sale: None,
			losses: VecDeque::new(),
			vehicle: Vehicle::default(),
			awaiting_resurrect: false,
			ship_loss: ShipLoss::default(),
			missed_clearing: false,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Kinds that it does not use change nothing.
	///
	/// Beside those in the [module documentation](self), it uses `FSSDiscoveryScan` for
	/// the estimate, the arrivals for the names of systems, `Resurrect` to correct the
	/// last death, and the events that say which vehicle the commander is in.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line();
			return;
		};
		if matches!(kind, "Location" | "FSDJump" | "CarrierJump" | "Scan") {
			self.learn_name(event);
		}
		let after_death = self.awaiting_resurrect;
		let applied = match kind {
			kind if Vehicle::is_reported_by(kind) => {
				self.vehicle = self.vehicle.after(kind, event);
				Some(())
			}
			"FSSDiscoveryScan" => self.discovery_scan(event),
			"Scan" => self.scan(event, sequence),
			"SAAScanComplete" => self.mapped(event, sequence),
			"ScanOrganic" => self.sampled(event, sequence),
			"SellExplorationData" | "MultiSellExplorationData" => {
				self.sell_exploration(event, kind, sequence)
			}
			"SellOrganicData" => self.sell_organisms(event, sequence),
			"Died" => {
				self.die(Evidence::new(event, sequence));
				Some(())
			}
			"Resurrect" => {
				if after_death {
					self.resurrect(event["Option"].as_str());
				}
				Some(())
			}
			// Another commander starts with nothing. This is no sale or loss.
			kind if starts_over(kind) => {
				*self = Self::with_limits(self.limits);
				Some(())
			}
			_ => return,
		};
		self.awaiting_resurrect = kind == "Died";
		if !self.awaiting_resurrect {
			self.ship_loss = ShipLoss::default();
		}
		if applied.is_none() {
			if kind.starts_with("Sell") || kind.starts_with("MultiSell") {
				self.omissions.invalid_sales += 1;
				self.missed_clearing = true;
			} else {
				self.omissions.invalid_events += 1;
			}
		}
	}

	/// Counts a journal line that holds no readable event. It may have been a sale or a
	/// death.
	pub fn unreadable_line(&mut self) {
		self.omissions.unreadable_lines += 1;
		self.missed_clearing = true;
	}

	fn learn_name(&mut self, event: &Value) {
		let Some((address, name)) = address(event).zip(label(event, "StarSystem")) else {
			return;
		};
		if self
			.current
			.as_ref()
			.is_some_and(|(known, known_name)| *known == address && *known_name == name)
		{
			return;
		}
		let key = name.to_lowercase();
		if let Some(named) = self.names.get_mut(&key) {
			if *named != Named::One(address) {
				*named = Named::Several;
			}
		} else if self.names.len() < self.limits.system_names {
			self.names.insert(key, Named::One(address));
		} else {
			self.omissions.system_names += 1;
			self.missed_clearing = true;
		}
		self.current = Some((address, name));
	}

	fn name_of(&self, address: u64) -> Option<String> {
		self.current
			.as_ref()
			.filter(|(current, _)| *current == address)
			.map(|(_, name)| name.clone())
	}

	/// The held record for a body, or `None` when the bound leaves it out.
	fn body(&mut self, address: u64, body_id: u64, evidence: Evidence) -> Option<&mut Body> {
		let held = self
			.systems
			.get(&address)
			.is_some_and(|system| system.bodies.contains_key(&body_id));
		if !held {
			if self.bodies >= self.limits.unsold_bodies {
				self.omissions.unsold_bodies += 1;
				return None;
			}
			self.bodies += 1;
		}
		let name = self.name_of(address);
		let system = self.systems.entry(address).or_insert_with(|| {
			let mut system = System::new(evidence.clone());
			if let Some(scan) = self.discovery_scans.remove(&address) {
				system.body_count = Some(scan.body_count);
				system.possibly_lost = scan.possibly_lost;
			}
			system
		});
		system.latest = evidence;
		if name.is_some() {
			system.name = name;
		}
		Some(system.bodies.entry(body_id).or_default())
	}

	/// Alone, a discovery scan holds nothing: sales list systems by their
	/// scanned bodies. It adds credit once a body is held.
	fn discovery_scan(&mut self, event: &Value) -> Option<()> {
		let (address, count) = (address(event)?, event["BodyCount"].as_u64()?);
		if let Some(system) = self.systems.get_mut(&address) {
			system.body_count = Some(count);
		} else if self.discovery_scans.contains_key(&address)
			|| self.discovery_scans.len() < self.limits.discovery_scans
		{
			self.discovery_scans.insert(
				address,
				DiscoveryScan {
					body_count: count,
					possibly_lost: None,
				},
			);
		} else {
			self.omissions.discovery_scans += 1;
		}
		Some(())
	}

	fn scan(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let (address, body_id) = (address(event)?, event["BodyID"].as_u64()?);
		// A navigation beacon hands out data that can't be sold.
		if event["ScanType"]
			.as_str()
			.is_some_and(|kind| kind.starts_with("NavBeacon"))
		{
			return Some(());
		}
		let value = held::scan_value(event);
		if let Some(body) = self.body(address, body_id, Evidence::new(event, sequence)) {
			body.scanned(value, held::is_arrival_star(event));
		}
		Some(())
	}

	fn mapped(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let (address, body_id) = (address(event)?, event["BodyID"].as_u64()?);
		// Ring maps reveal hotspots. They have no cartographic value.
		if event["BodyName"]
			.as_str()
			.is_some_and(|name| name.ends_with(" Ring"))
		{
			return Some(());
		}
		let efficient = held::is_efficient(event);
		if let Some(body) = self.body(address, body_id, Evidence::new(event, sequence)) {
			body.mapped(efficient);
		}
		Some(())
	}

	fn sampled(&mut self, event: &Value, sequence: u64) -> Option<()> {
		// Log and Sample are unfinished. Only Analyse makes a species sellable.
		if event["ScanType"].as_str()? != "Analyse" {
			return Some(());
		}
		let address = address(event)?;
		let organism = Organism {
			system_address: address,
			system_name: self.name_of(address),
			body_id: event["Body"].as_u64()?,
			genus: label(event, "Genus"),
			species: label(event, "Species")?,
			species_name: label(event, "Species_Localised"),
			variant: label(event, "Variant"),
			was_logged: event["WasLogged"].as_bool(),
			evidence: Evidence::new(event, sequence),
			body_ambiguous: false,
		};
		if self
			.organisms
			.iter()
			.any(|held| held.same_sample(&organism))
		{
			return Some(());
		}
		if self.organisms.len() < self.limits.unsold_organisms {
			self.organisms.push(organism);
		} else {
			self.omissions.unsold_organisms += 1;
		}
		Some(())
	}

	fn sell_exploration(&mut self, event: &Value, kind: &str, sequence: u64) -> Option<()> {
		let listed: Vec<(&str, Option<u64>)> = if kind == "SellExplorationData" {
			let systems = event["Systems"].as_array()?;
			systems
				.iter()
				.map(|row| Some((row.as_str()?, None)))
				.collect::<Option<_>>()?
		} else {
			let systems = event["Discovered"].as_array()?;
			systems
				.iter()
				.map(|row| Some((row["SystemName"].as_str()?, row["NumBodies"].as_u64())))
				.collect::<Option<_>>()?
		};
		let mut cleared = BTreeMap::new();
		let mut rows = Vec::new();
		let mut counts = [0_u64; 4];
		for &(name, bodies_reported) in &listed {
			let (outcome, address) = self.clear_system(name, &mut cleared);
			counts[outcome as usize] += 1;
			if rows.len() < self.limits.systems_per_sale {
				let system = address
					.filter(|_| outcome == SaleMatch::Cleared)
					.and_then(|address| cleared.get(&address));
				let value = system.map(System::value);
				rows.push(SoldSystem {
					system_name: name.chars().take(256).collect(),
					system_address: address,
					outcome,
					bodies_held: system.map_or(0, |system: &System| count(system.bodies.len())),
					bodies_reported,
					estimated_credits: value.as_ref().and_then(held::SystemValue::total),
					discovery_scan_credits: value.and_then(|value| value.discovery_scan),
				});
			}
		}
		let held = held::exploration_totals(&cleared);
		let [
			systems_cleared,
			systems_ambiguous,
			systems_nothing_held,
			systems_unknown_name,
		] = counts;
		self.record_sale(
			Evidence::new(event, sequence),
			reported(
				credits(&event["BaseValue"]),
				credits(&event["Bonus"]),
				credits(&event["TotalEarnings"]),
			),
			held.estimated_credits,
			SaleDetail::Exploration(ExplorationSale {
				systems_listed: count(listed.len()),
				systems_cleared,
				systems_ambiguous,
				systems_nothing_held,
				systems_unknown_name,
				bodies_reported: listed.iter().map(|(_, bodies)| *bodies).sum(),
				held,
				systems_truncated: rows.len() < listed.len(),
				systems: rows,
			}),
		);
		Some(())
	}

	fn clear_system(
		&mut self,
		name: &str,
		cleared: &mut BTreeMap<u64, System>,
	) -> (SaleMatch, Option<u64>) {
		match self.names.get(&name.to_lowercase()) {
			None => (SaleMatch::UnknownName, None),
			Some(Named::One(address)) => {
				let address = *address;
				self.discovery_scans.remove(&address);
				let outcome = if let Some(system) = self.systems.remove(&address) {
					self.bodies -= system.bodies.len();
					cleared.insert(address, system);
					SaleMatch::Cleared
				} else {
					SaleMatch::NothingHeld
				};
				(outcome, Some(address))
			}
			Some(Named::Several) => {
				// Report every candidate as possibly sold, and keep them all.
				for system in self.systems.values_mut() {
					if system
						.name
						.as_deref()
						.is_some_and(|held| held.to_lowercase() == name.to_lowercase())
					{
						system.possibly_sold = true;
					}
				}
				(SaleMatch::Ambiguous, None)
			}
		}
	}

	fn sell_organisms(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let rows = event["BioData"].as_array()?;
		let listed: Vec<(&str, Option<&str>, &Value)> = rows
			.iter()
			.map(|row| Some((row["Species"].as_str()?, row["Variant"].as_str(), row)))
			.collect::<Option<_>>()?;
		let mut cleared = Vec::new();
		for &(species, variant, _) in &listed {
			// The sale names no body. Take the oldest match, and say so when
			// another body holds the same thing.
			let matches = |held: &Organism| held.matches(species, variant);
			if let Some(index) = self.organisms.iter().position(matches) {
				cleared.push(self.organisms.remove(index));
			}
		}
		for held in &mut self.organisms {
			held.body_ambiguous |= cleared
				.iter()
				.any(|sold| held.matches(&sold.species, sold.variant.as_deref()));
		}
		// Value the sale before learning from it, so the comparison is honest.
		let held = held::exobiology_totals(&cleared, &self.species_values);
		self.record_sale(
			Evidence::new(event, sequence),
			reported(
				listed.iter().try_fold(0_u64, |total, (_, _, row)| {
					total.checked_add(credits(&row["Value"])?)
				}),
				listed.iter().try_fold(0_u64, |total, (_, _, row)| {
					total.checked_add(credits(&row["Bonus"])?)
				}),
				None,
			),
			held.estimated_credits,
			SaleDetail::Exobiology(ExobiologySale {
				organisms_listed: count(listed.len()),
				organisms_cleared: count(cleared.len()),
				organisms_nothing_held: count(listed.len() - cleared.len()),
				held,
			}),
		);
		for (species, _, row) in listed {
			let Some(value) = credits(&row["Value"]).filter(|value| *value > 0) else {
				continue;
			};
			let key = species.to_lowercase();
			if key.len() <= 256
				&& (self.species_values.contains_key(&key)
					|| self.species_values.len() < self.limits.species_values)
			{
				self.species_values.insert(key, value);
			} else {
				self.omissions.species_values += 1;
			}
		}
		Some(())
	}

	fn record_sale(
		&mut self,
		evidence: Evidence,
		reported: ReportedCredits,
		estimated_credits: Option<u64>,
		detail: SaleDetail,
	) {
		if self.sales.len() == self.limits.sales {
			// Retention follows journal sequence. Game timestamps can tie or go backwards.
			let at = self
				.sales
				.pop_front()
				.and_then(|sale| sale.evidence.observed_at)
				.and_then(|text| DateTime::parse_from_rfc3339(&text).ok());
			self.latest_omitted_sale = if self.omissions.sales == 0 {
				at
			} else {
				self.latest_omitted_sale
					.zip(at)
					.map(|(latest, at)| latest.max(at))
			};
			self.omissions.sales += 1;
		}
		self.sales.push_back(Sale {
			evidence,
			reported_minus_estimated: reported.value.zip(estimated_credits).and_then(
				|(reported, estimated)| {
					i64::try_from(i128::from(reported) - i128::from(estimated)).ok()
				},
			),
			reported,
			estimated_credits,
			detail,
		});
	}

	fn die(&mut self, evidence: Evidence) {
		let rule = if self.vehicle == Vehicle::Ship {
			DeathRule::EverythingLost
		} else {
			DeathRule::ExplorationPossiblyLost
		};
		self.losses.push_back(Loss {
			death: Death {
				evidence,
				vehicle: std::mem::take(&mut self.vehicle),
				rule,
			},
			systems: BTreeMap::new(),
			organisms: std::mem::take(&mut self.organisms),
		});
		match rule {
			DeathRule::EverythingLost => self.lose_exploration(),
			DeathRule::ExplorationPossiblyLost => self.mark_possibly_lost(),
		}
		self.trim_losses();
	}

	/// The way back into the game can confirm or contradict a lost ship.
	fn resurrect(&mut self, option: Option<&str>) {
		let Some((option, death)) = option.zip(self.losses.back_mut().map(|l| &mut l.death)) else {
			return;
		};
		let ship_lost = ship_was_lost(option);
		match (death.rule, death.vehicle) {
			(DeathRule::EverythingLost, _) if !ship_lost => {
				death.rule = DeathRule::ExplorationPossiblyLost;
				if let Some(loss) = self.losses.back_mut() {
					self.systems = std::mem::take(&mut loss.systems);
				}
				let undone = std::mem::take(&mut self.ship_loss);
				self.discovery_scans = undone.discovery_scans;
				self.missed_clearing = undone.missed_clearing;
				self.bodies = self.systems.values().map(|s| s.bodies.len()).sum();
				self.mark_possibly_lost();
			}
			(DeathRule::ExplorationPossiblyLost, Vehicle::Unknown) if ship_lost => {
				death.rule = DeathRule::EverythingLost;
				self.lose_exploration();
				self.trim_losses();
			}
			_ => {}
		}
	}

	/// Moves everything explored to the latest loss. Nothing held is left that
	/// an earlier missed sale or death could have cleared.
	fn lose_exploration(&mut self) {
		self.bodies = 0;
		self.ship_loss = ShipLoss {
			discovery_scans: std::mem::take(&mut self.discovery_scans),
			missed_clearing: std::mem::take(&mut self.missed_clearing),
		};
		if let Some(loss) = self.losses.back_mut() {
			loss.systems = std::mem::take(&mut self.systems);
			// This death is certain now, so its own mark says nothing.
			for system in loss.systems.values_mut() {
				if system.possibly_lost.as_ref() == Some(&loss.death.evidence) {
					system.possibly_lost = None;
				}
			}
		}
	}

	fn mark_possibly_lost(&mut self) {
		if let Some(loss) = self.losses.back() {
			let systems = self.systems.values_mut().map(|s| &mut s.possibly_lost);
			let scans = self.discovery_scans.values_mut();
			for mark in systems.chain(scans.map(|s| &mut s.possibly_lost)) {
				mark.get_or_insert_with(|| loss.death.evidence.clone());
			}
		}
	}

	fn trim_losses(&mut self) {
		while self.losses.len() > 1
			&& (self.losses.len() > self.limits.losses
				|| self.losses.iter().map(Loss::items).sum::<usize>() > self.limits.lost_items)
		{
			self.losses.pop_front();
			self.omissions.losses += 1;
		}
	}

	/// The latest death and what it is taken to have cost. `None` if there was none since
	/// the last commander reset.
	#[must_use]
	pub fn last_death(&self) -> Option<&Death> {
		self.losses.back().map(|loss| &loss.death)
	}

	/// How many systems have a discovery scan and nothing else that is held. They are in
	/// no list or total, because the commander could not sell them.
	#[must_use]
	pub fn discovery_scan_only_systems(&self) -> u64 {
		count(self.discovery_scans.len())
	}

	/// The total of the held systems.
	#[must_use]
	pub fn exploration(&self) -> ExplorationTotals {
		held::exploration_totals(&self.systems)
	}

	/// The total of the held organisms.
	#[must_use]
	pub fn exobiology(&self) -> ExobiologyTotals {
		held::exobiology_totals(&self.organisms, &self.species_values)
	}

	/// What the commander got for a species at their latest sale of it, without bonuses.
	///
	/// `species` is the game's symbol, such as `$Codex_Ent_Stratum_07_Name;`, in upper or
	/// lower case. `None` if they never sold one, or if the value could not be kept.
	#[must_use]
	pub fn species_value(&self, species: &str) -> Option<u64> {
		self.species_values.get(&species.to_lowercase()).copied()
	}

	/// The held systems, the one held longest first.
	#[must_use]
	pub fn systems(&self) -> Vec<SystemRow> {
		held::system_rows(&self.systems)
	}

	/// The held organisms, the oldest first.
	#[must_use]
	pub fn organisms(&self) -> Vec<OrganismRow> {
		held::organism_rows(&self.organisms, &self.species_values)
	}

	/// The game's time of the latest sale that was dropped to stay within
	/// [`Limits::sales`].
	///
	/// `None` if none was dropped, and also if the time of a dropped one is not known.
	/// The sales in [`Omissions::sales`] tell the two apart.
	#[must_use]
	pub fn latest_omitted_sale(&self) -> Option<DateTime<chrono::FixedOffset>> {
		self.latest_omitted_sale
	}

	/// The sales kept, the latest first.
	pub fn sales(&self) -> impl ExactSizeIterator<Item = &Sale> {
		self.sales.iter().rev()
	}

	/// The deaths kept, the latest first.
	#[must_use]
	pub fn losses(&self) -> Vec<LossRow> {
		self.losses
			.iter()
			.rev()
			.map(|loss| LossRow {
				death: loss.death.clone(),
				exploration: held::exploration_totals(&loss.systems),
				exobiology: held::exobiology_totals(&loss.organisms, &self.species_values),
			})
			.collect()
	}

	/// The systems that the kept deaths lost, those of the latest death first.
	#[must_use]
	pub fn lost_systems(&self) -> Vec<Lost<SystemRow>> {
		self.lost(|loss| held::system_rows(&loss.systems))
	}

	/// The organisms that the kept deaths lost, those of the latest death first.
	#[must_use]
	pub fn lost_organisms(&self) -> Vec<Lost<OrganismRow>> {
		self.lost(|loss| held::organism_rows(&loss.organisms, &self.species_values))
	}

	fn lost<T>(&self, rows: impl Fn(&Loss) -> Vec<T>) -> Vec<Lost<T>> {
		self.losses
			.iter()
			.rev()
			.flat_map(|loss| {
				rows(loss).into_iter().map(|row| Lost {
					lost: loss.death.evidence.clone(),
					row,
				})
			})
			.collect()
	}

	/// Whether something listed as held may be gone.
	///
	/// True if a held system is marked as possibly sold or possibly lost, or if a sale or
	/// a death may have been missed. A death that loses everything settles that, because
	/// nothing old is left. It does not look at organisms that are marked as
	/// [ambiguous](OrganismRow::body_ambiguous).
	#[must_use]
	pub fn may_overstate(&self) -> bool {
		self.missed_clearing || self.systems.values().any(System::is_uncertain)
	}

	/// What could not be used or kept.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

fn count(value: usize) -> u64 {
	u64::try_from(value).unwrap_or(u64::MAX)
}

fn address(event: &Value) -> Option<u64> {
	event["SystemAddress"].as_u64()
}

fn reported(
	base_value: Option<u64>,
	bonus: Option<u64>,
	total_earnings: Option<u64>,
) -> ReportedCredits {
	ReportedCredits {
		base_value,
		bonus,
		value: base_value
			.zip(bonus)
			.and_then(|(base, bonus)| base.checked_add(bonus)),
		total_earnings,
	}
}
