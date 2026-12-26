//! Exploration and exobiology data that the commander holds and has not sold.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! Scans and completed samples are held until a sale lists them or a death
//! loses them. Names that could mean two systems never clear anything, and an
//! uncertain loss stays held and marked.
mod held;
#[cfg(test)]
mod tests;

use chrono::DateTime;
use edd_exploration_scoring::body_value::BodyValueInput;
use held::{Body, Organism, System};
pub use held::{ExobiologyTotals, ExplorationTotals, OrganismRow, SystemRow, Unvalued};
use serde::{Serialize, Serializer};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	pub unsold_bodies: usize,
	pub unsold_organisms: usize,
	/// Discovery scans of systems that have no held scan.
	pub discovery_scans: usize,
	pub system_names: usize,
	pub species_values: usize,
	pub sales: usize,
	/// Systems kept in the details of one sale. Every listed system is cleared.
	pub systems_per_sale: usize,
	pub losses: usize,
	/// Bodies and organisms kept for all losses together.
	pub lost_items: usize,
}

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

/// The journal record that a fact comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Evidence {
	#[serde(serialize_with = "decimal")]
	pub sequence: u64,
	/// The game's time. Missing or invalid times stay unknown.
	pub observed_at: Option<String>,
}

/// What became of one system named in a sale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SaleMatch {
	Cleared,
	/// The name belongs to several systems in the journal. Nothing was cleared.
	Ambiguous,
	/// The system is known, but nothing unsold was held for it.
	NothingHeld,
	/// No retained event maps the name to a system address.
	UnknownName,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SoldSystem {
	pub system_name: String,
	#[serde(serialize_with = "optional_decimal")]
	pub system_address: Option<u64>,
	#[serde(rename = "match")]
	pub outcome: SaleMatch,
	pub bodies_held: u64,
	/// Only `MultiSellExplorationData` reports a body count.
	pub bodies_reported: Option<u64>,
	/// Includes `discovery_scan_credits`.
	pub estimated_credits: Option<u64>,
	pub discovery_scan_credits: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReportedCredits {
	pub base_value: Option<u64>,
	pub bonus: Option<u64>,
	/// `base_value + bonus`, the value that estimates are compared with.
	pub value: Option<u64>,
	/// What the commander received, which can be less than `value`.
	pub total_earnings: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExplorationSale {
	pub systems_listed: u64,
	pub systems_cleared: u64,
	pub systems_ambiguous: u64,
	pub systems_nothing_held: u64,
	pub systems_unknown_name: u64,
	pub bodies_reported: Option<u64>,
	/// What was held for the cleared systems just before the sale.
	pub held: ExplorationTotals,
	pub systems: Vec<SoldSystem>,
	pub systems_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExobiologySale {
	pub organisms_listed: u64,
	pub organisms_cleared: u64,
	pub organisms_nothing_held: u64,
	/// What was held for the cleared organisms, valued from earlier sales only.
	pub held: ExobiologyTotals,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SaleDetail {
	Exploration(ExplorationSale),
	Exobiology(ExobiologySale),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sale {
	pub evidence: Evidence,
	pub reported: ReportedCredits,
	pub estimated_credits: Option<u64>,
	/// Reported `value` minus the estimate, when both are known.
	pub reported_minus_estimated: Option<i64>,
	#[serde(flatten)]
	pub detail: SaleDetail,
}

/// What the commander was in, as far as the journal says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Vehicle {
	Ship,
	Srv,
	OnFoot,
	/// No evidence yet, or aboard a taxi or another commander's ship.
	#[default]
	Unknown,
}

/// What a death was taken to cost. Player reports, not an official rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathRule {
	/// The ship was lost with all data.
	EverythingLost,
	/// On foot, in an SRV or unclear. Samples are lost. Exploration data stays
	/// held and is marked as possibly lost.
	ExplorationPossiblyLost,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Death {
	/// The `Died` record.
	pub evidence: Evidence,
	pub vehicle: Vehicle,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LossRow {
	#[serde(flatten)]
	pub death: Death,
	pub exploration: ExplorationTotals,
	pub exobiology: ExobiologyTotals,
}

/// A lost system or organism, with the death that lost it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Lost<T> {
	pub lost: Evidence,
	#[serde(flatten)]
	pub row: T,
}

/// Facts that a bound or a malformed event kept out. All zero means that the
/// journal prefix was reduced in full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	pub unsold_bodies: u64,
	pub unsold_organisms: u64,
	pub discovery_scans: u64,
	pub system_names: u64,
	pub species_values: u64,
	pub sales: u64,
	pub losses: u64,
	pub invalid_events: u64,
	/// Sales that were too malformed to use. They cleared nothing.
	pub invalid_sales: u64,
	/// Journal lines that could not be read as an event.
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

	/// Applies one journal event. Other kinds change nothing.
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
			"Location" | "FSDJump" | "CarrierJump" | "Embark" | "Disembark" | "LaunchSRV"
			| "DockSRV" | "SRVDestroyed" | "Liftoff" | "JoinACrew" => {
				self.vehicle = vehicle_after(self.vehicle, kind, event);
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
				self.die(evidence(event, sequence));
				Some(())
			}
			"Resurrect" => {
				if after_death {
					self.resurrect(event["Option"].as_str());
				}
				Some(())
			}
			// Another commander starts with nothing. This is no sale or loss.
			"ClearSavedGame" | "NewCommander" => {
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

	/// Counts a journal line that holds no readable event. It may have been a
	/// sale or a death.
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
		if let Some(body) = self.body(address, body_id, evidence(event, sequence)) {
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
		let efficient = event["ProbesUsed"]
			.as_u64()
			.zip(event["EfficiencyTarget"].as_u64())
			.is_some_and(|(used, target)| used <= target);
		if let Some(body) = self.body(address, body_id, evidence(event, sequence)) {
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
			evidence: evidence(event, sequence),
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
			evidence(event, sequence),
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
			evidence(event, sequence),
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
		let ship_lost = matches!(option, "rebuy" | "free");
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

	/// The latest death and the rule applied to it.
	#[must_use]
	pub fn last_death(&self) -> Option<&Death> {
		self.losses.back().map(|loss| &loss.death)
	}

	/// Systems with a discovery scan and no held scan. They add no value.
	#[must_use]
	pub fn discovery_scan_only_systems(&self) -> u64 {
		count(self.discovery_scans.len())
	}

	#[must_use]
	pub fn exploration(&self) -> ExplorationTotals {
		held::exploration_totals(&self.systems)
	}

	#[must_use]
	pub fn exobiology(&self) -> ExobiologyTotals {
		held::exobiology_totals(&self.organisms, &self.species_values)
	}

	/// Unsold systems, the one held longest first.
	#[must_use]
	pub fn systems(&self) -> Vec<SystemRow> {
		held::system_rows(&self.systems)
	}

	/// Unsold completed samples, oldest first.
	#[must_use]
	pub fn organisms(&self) -> Vec<OrganismRow> {
		held::organism_rows(&self.organisms, &self.species_values)
	}

	/// Latest game time of the sales evicted by the bound. None if no sales
	/// were evicted or any evicted sale had an unknown time.
	#[must_use]
	pub fn latest_omitted_sale(&self) -> Option<DateTime<chrono::FixedOffset>> {
		self.latest_omitted_sale
	}

	/// Retained sales, newest first.
	pub fn sales(&self) -> impl ExactSizeIterator<Item = &Sale> {
		self.sales.iter().rev()
	}

	/// Retained deaths, newest first.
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

	/// Lost systems, the latest death first.
	#[must_use]
	pub fn lost_systems(&self) -> Vec<Lost<SystemRow>> {
		self.lost(|loss| held::system_rows(&loss.systems))
	}

	/// Lost completed samples, the latest death first.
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

	/// Whether something listed as held may already be gone: a sale or death
	/// may have been missed, or a held system is marked.
	#[must_use]
	pub fn may_overstate(&self) -> bool {
		self.missed_clearing || self.systems.values().any(System::is_uncertain)
	}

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

pub(crate) fn vehicle_after(before: Vehicle, kind: &str, event: &Value) -> Vehicle {
	let flag = |key: &str| event[key].as_bool();
	let elsewhere = flag("Taxi") == Some(true) || flag("Multicrew") == Some(true);
	match kind {
		"Disembark" => Vehicle::OnFoot,
		_ if flag("OnFoot") == Some(true) => Vehicle::OnFoot,
		_ if elsewhere => Vehicle::Unknown,
		"Embark" if flag("SRV") == Some(true) => Vehicle::Srv,
		"Liftoff" if flag("PlayerControlled") != Some(true) => before,
		"Embark" | "FSDJump" | "Liftoff" => Vehicle::Ship,
		"Location" if flag("InSRV") == Some(true) => Vehicle::Srv,
		// The game leaves out the flags that are false, except for these two.
		"Location" if flag("Taxi").or(flag("Multicrew")).is_some() => Vehicle::Ship,
		// After losing an SRV, the commander is back in the ship or about to die.
		"Location" | "SRVDestroyed" | "JoinACrew" => Vehicle::Unknown,
		"LaunchSRV" if flag("PlayerControlled") != Some(false) => Vehicle::Srv,
		"DockSRV" if before != Vehicle::OnFoot => Vehicle::Ship,
		_ => before,
	}
}

pub(crate) fn label(event: &Value, key: &str) -> Option<String> {
	event[key]
		.as_str()
		.filter(|text| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control))
		.map(str::to_owned)
}

pub(crate) fn evidence(event: &Value, sequence: u64) -> Evidence {
	Evidence {
		sequence,
		observed_at: event["timestamp"]
			.as_str()
			.filter(|time| time.len() <= 64 && DateTime::parse_from_rfc3339(time).is_ok())
			.map(str::to_owned),
	}
}

/// Whole credits, also when written as `0.0`.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "checked to be a whole number in the exact f64 range"
)]
pub(crate) fn credits(value: &Value) -> Option<u64> {
	value.as_u64().or_else(|| {
		value
			.as_f64()
			.filter(|n| (0.0..9_007_199_254_740_992.0).contains(n) && n.fract() == 0.0)
			.map(|n| n as u64)
	})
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

#[expect(
	clippy::trivially_copy_pass_by_ref,
	reason = "serde passes serialize_with fields by reference"
)]
pub(crate) fn decimal<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
	serializer.collect_str(value)
}

#[expect(
	clippy::ref_option,
	reason = "serde passes serialize_with fields by reference"
)]
pub(crate) fn optional_decimal<S: Serializer>(
	value: &Option<u64>,
	serializer: S,
) -> Result<S::Ok, S::Error> {
	match value {
		Some(value) => serializer.collect_str(value),
		None => serializer.serialize_none(),
	}
}
