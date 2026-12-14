//! Exploration and exobiology data that the commander holds and has not sold.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
//! Scans and completed samples are held until a sale lists them or a death
//! loses them. Names that could mean two systems never clear anything.
mod held;
#[cfg(test)]
mod tests;

use chrono::DateTime;
use edda_exploration_scoring::body_value::BodyValueInput;
use held::{Body, Organism, System};
pub use held::{ExobiologyTotals, ExplorationTotals, OrganismRow, SystemRow, Unvalued};
use serde::{Serialize, Serializer};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	pub unsold_bodies: usize,
	pub unsold_organisms: usize,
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
	pub estimated_credits: Option<u64>,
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

#[derive(Clone, Debug, PartialEq)]
struct Loss {
	evidence: Evidence,
	systems: BTreeMap<u64, System>,
	organisms: Vec<Organism>,
}

impl Loss {
	fn items(&self) -> usize {
		self.organisms.len() + self.systems.values().map(|s| s.bodies.len()).sum::<usize>()
	}
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LossRow {
	/// The `Died` record.
	pub evidence: Evidence,
	pub exploration: ExplorationTotals,
	pub exobiology: ExobiologyTotals,
}

/// A lost system or organism, with the death that lost it.
#[derive(Clone, Debug, PartialEq, Serialize)]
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
	pub system_names: u64,
	pub species_values: u64,
	pub sales: u64,
	pub losses: u64,
	pub invalid_events: u64,
}

impl Omissions {
	/// Whether a bound left facts out.
	#[must_use]
	pub fn truncated(self) -> bool {
		self != Self {
			invalid_events: self.invalid_events,
			..Self::default()
		}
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
	names: HashMap<String, Named>,
	current: Option<(u64, String)>,
	species_values: BTreeMap<String, u64>,
	sales: VecDeque<Sale>,
	losses: VecDeque<Loss>,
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
			names: HashMap::new(),
			current: None,
			species_values: BTreeMap::new(),
			sales: VecDeque::new(),
			losses: VecDeque::new(),
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			return;
		};
		if matches!(kind, "Location" | "FSDJump" | "CarrierJump" | "Scan") {
			self.learn_name(event);
		}
		let applied = match kind {
			"Scan" => self.scan(event, sequence),
			"SAAScanComplete" => self.mapped(event, sequence),
			"ScanOrganic" => self.sampled(event, sequence),
			"SellExplorationData" | "MultiSellExplorationData" => {
				self.sell_exploration(event, kind, sequence)
			}
			"SellOrganicData" => self.sell_organisms(event, sequence),
			"Died" => {
				self.lose_everything(evidence(event, sequence));
				Some(())
			}
			_ => Some(()),
		};
		if applied.is_none() {
			self.omissions.invalid_events += 1;
		}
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
		let system = self
			.systems
			.entry(address)
			.or_insert_with(|| System::new(evidence.clone()));
		system.latest = evidence;
		if name.is_some() {
			system.name = name;
		}
		Some(system.bodies.entry(body_id).or_default())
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
			body.scanned(value);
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
				rows.push(SoldSystem {
					system_name: name.chars().take(256).collect(),
					system_address: address,
					outcome,
					bodies_held: system.map_or(0, |system: &System| count(system.bodies.len())),
					bodies_reported,
					estimated_credits: system.and_then(System::estimated_credits),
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
				listed
					.iter()
					.map(|(_, _, row)| credits(&row["Value"]))
					.sum(),
				listed
					.iter()
					.map(|(_, _, row)| credits(&row["Bonus"]))
					.sum(),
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
			self.sales.pop_front();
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

	fn lose_everything(&mut self, evidence: Evidence) {
		self.bodies = 0;
		self.losses.push_back(Loss {
			evidence,
			systems: std::mem::take(&mut self.systems),
			organisms: std::mem::take(&mut self.organisms),
		});
		while self.losses.len() > 1
			&& (self.losses.len() > self.limits.losses
				|| self.losses.iter().map(Loss::items).sum::<usize>() > self.limits.lost_items)
		{
			self.losses.pop_front();
			self.omissions.losses += 1;
		}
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
				evidence: loss.evidence.clone(),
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
					lost: loss.evidence.clone(),
					row,
				})
			})
			.collect()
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

fn label(event: &Value, key: &str) -> Option<String> {
	event[key]
		.as_str()
		.filter(|text| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control))
		.map(str::to_owned)
}

fn evidence(event: &Value, sequence: u64) -> Evidence {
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
fn credits(value: &Value) -> Option<u64> {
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
fn optional_decimal<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
	match value {
		Some(value) => serializer.collect_str(value),
		None => serializer.serialize_none(),
	}
}
