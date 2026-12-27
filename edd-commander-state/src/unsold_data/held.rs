//! Held items, their estimates and the rows and totals reported for them.
use super::{BodyValueInput, count};
use crate::Evidence;
use crate::fields::decimal;
use edd_exploration_scoring::body_value::{Body as BodyKind, estimate_body_value};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Why a held item has no estimate. It is never counted as zero credits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unvalued {
	/// Belt clusters and rings: the body value formula doesn't cover them.
	BeltOrRing,
	MissingClass,
	UnrecognizedClass,
	MissingMass,
	/// Mapped, but every scan of the body was sold, lost or from a beacon.
	MappedWithoutScan,
	/// The commander has not sold this species before.
	SpeciesNeverSold,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Map {
	#[default]
	None,
	/// Without the efficiency bonus, or the event doesn't say.
	Complete,
	Efficient,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Body {
	scan: Option<Result<BodyValueInput, Unvalued>>,
	map: Map,
	/// The star that a jump arrives at. It earns no discovery scan credit.
	arrival_star: bool,
}

/// The least that a discovery scan credits for a planet.
const MIN_DISCOVERY_CREDITS: u64 = 500;

pub(crate) fn is_arrival_star(scan: &Value) -> bool {
	scan["StarType"].is_string()
		&& scan["DistanceFromArrivalLS"]
			.as_f64()
			.is_some_and(|distance| distance <= 0.0)
}

pub(crate) fn scan_value(scan: &Value) -> Result<BodyValueInput, Unvalued> {
	if let Some(input) = BodyValueInput::from_journal_scan(scan) {
		return estimate_body_value(input)
			.map(|_| input)
			.ok_or(Unvalued::MissingMass);
	}
	let mass = if scan["StarType"].is_string() {
		"StellarMass"
	} else if scan["PlanetClass"].is_string() {
		"MassEM"
	} else {
		let belt_or_ring = scan["BodyName"]
			.as_str()
			.is_some_and(|name| name.contains(" Belt Cluster ") || name.ends_with(" Ring"));
		return Err(if belt_or_ring {
			Unvalued::BeltOrRing
		} else {
			Unvalued::MissingClass
		});
	};
	Err(if scan[mass].as_f64().is_some() {
		Unvalued::UnrecognizedClass
	} else {
		Unvalued::MissingMass
	})
}

/// Whether the probes met the target for the efficiency bonus.
pub(crate) fn is_efficient(mapping: &Value) -> bool {
	mapping["ProbesUsed"]
		.as_u64()
		.zip(mapping["EfficiencyTarget"].as_u64())
		.is_some_and(|(used, target)| used <= target)
}

impl Body {
	/// The latest scan that can be valued wins. A flag it leaves out keeps the
	/// value from an earlier scan.
	pub(crate) fn scanned(&mut self, value: Result<BodyValueInput, Unvalued>, arrival_star: bool) {
		self.arrival_star |= arrival_star;
		match (value, &self.scan) {
			(Ok(mut input), Some(Ok(earlier))) => {
				input.was_discovered = input.was_discovered.or(earlier.was_discovered);
				input.was_mapped = input.was_mapped.or(earlier.was_mapped);
				self.scan = Some(Ok(input));
			}
			(Err(_), Some(Ok(_))) => {}
			(value, _) => self.scan = Some(value),
		}
	}

	pub(crate) fn mapped(&mut self, efficient: bool) {
		let map = if efficient {
			Map::Efficient
		} else {
			Map::Complete
		};
		self.map = self.map.max(map);
	}

	fn estimate(&self) -> Result<u64, Unvalued> {
		let input = match &self.scan {
			Some(scan) => (*scan)?,
			None => return Err(Unvalued::MappedWithoutScan),
		};
		let estimate = estimate_body_value(input).ok_or(Unvalued::MissingMass)?;
		Ok(match self.map {
			Map::Efficient => estimate.efficient_mapped_credits,
			Map::Complete => estimate.mapped_credits,
			Map::None => None,
		}
		.unwrap_or(estimate.scan_credits))
	}

	/// A third of the scan value without first bonuses. Only planets have a
	/// minimum. `None` when the body can't be valued.
	fn discovery_credits(&self) -> Option<u64> {
		let mut input = self.scan?.ok()?;
		input.was_discovered = Some(true);
		input.was_mapped = Some(true);
		let third = estimate_body_value(input)?.scan_credits / 3;
		Some(match input.body {
			BodyKind::Star { .. } => third,
			BodyKind::Planet { .. } => third.max(MIN_DISCOVERY_CREDITS),
		})
	}

	fn is_mapped(&self) -> bool {
		self.map != Map::None
	}

	fn bonus_flags_unknown(&self) -> bool {
		matches!(&self.scan, Some(Ok(input))
			if input.was_discovered.is_none() || input.was_mapped.is_none())
	}
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct System {
	pub(crate) name: Option<String>,
	pub(crate) bodies: BTreeMap<u64, Body>,
	pub(crate) first: Evidence,
	pub(crate) latest: Evidence,
	/// `BodyCount` of the latest discovery scan. It leaves out belts and rings.
	pub(crate) body_count: Option<u64>,
	/// A sale listed a name that fits this system and another one.
	pub(crate) possibly_sold: bool,
	/// The first death that may have lost this system.
	pub(crate) possibly_lost: Option<Evidence>,
}

impl System {
	pub(crate) fn new(first: Evidence) -> Self {
		Self {
			name: None,
			bodies: BTreeMap::new(),
			latest: first.clone(),
			first,
			body_count: None,
			possibly_sold: false,
			possibly_lost: None,
		}
	}

	pub(crate) fn body(&mut self, id: u64) -> &mut Body {
		self.bodies.entry(id).or_default()
	}

	/// A sale or death may already have cleared it.
	pub(crate) fn is_uncertain(&self) -> bool {
		self.possibly_sold || self.possibly_lost.is_some()
	}

	pub(crate) fn value(&self) -> SystemValue {
		let mut value = SystemValue::default();
		self.add_value(&mut value);
		value
	}

	fn add_value(&self, value: &mut SystemValue) {
		for body in self.bodies.values() {
			value.bodies.add(body.estimate());
		}
		// Community research, not an official rule: after a discovery scan, the
		// sale also pays a third of every body but the arrival star.
		// https://forums.frontier.co.uk/threads/exploration-value-formulae.232000/
		let Some(body_count) = self.body_count else {
			return;
		};
		let (mut credits, mut scanned) = (0, 0);
		for body in self.bodies.values().filter(|body| !body.arrival_star) {
			if let Some(third) = body.discovery_credits() {
				credits = u64::saturating_add(credits, third);
				scanned += 1;
			}
		}
		let others = body_count.saturating_sub(1).saturating_sub(scanned);
		value.minimum_credit_bodies = value.minimum_credit_bodies.saturating_add(others);
		value.add_discovery(
			others
				.saturating_mul(MIN_DISCOVERY_CREDITS)
				.saturating_add(credits),
		);
	}
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Organism {
	pub(crate) system_address: u64,
	pub(crate) system_name: Option<String>,
	pub(crate) body_id: u64,
	pub(crate) genus: Option<String>,
	pub(crate) species: String,
	pub(crate) species_name: Option<String>,
	pub(crate) variant: Option<String>,
	pub(crate) was_logged: Option<bool>,
	pub(crate) evidence: Evidence,
	pub(crate) body_ambiguous: bool,
}

impl Organism {
	pub(crate) fn same_sample(&self, other: &Self) -> bool {
		self.system_address == other.system_address
			&& self.body_id == other.body_id
			&& self.species.eq_ignore_ascii_case(&other.species)
	}

	/// Variants must agree when both sides name one.
	pub(crate) fn matches(&self, species: &str, variant: Option<&str>) -> bool {
		self.species.eq_ignore_ascii_case(species)
			&& self
				.variant
				.as_deref()
				.zip(variant)
				.is_none_or(|(held, sold)| held.eq_ignore_ascii_case(sold))
	}

	fn value(&self, species_values: &BTreeMap<String, u64>) -> Result<u64, Unvalued> {
		species_values
			.get(&self.species.to_lowercase())
			.copied()
			.ok_or(Unvalued::SpeciesNeverSold)
	}

	/// Sales pay four times the value extra for a species logged first.
	fn possible_bonus(&self, value: Result<u64, Unvalued>) -> Option<u64> {
		value
			.ok()
			.filter(|_| self.was_logged == Some(false))
			.and_then(|value| value.checked_mul(4))
	}
}

/// Adds the estimates that exist and counts the reasons for the others.
#[derive(Default)]
struct Sum {
	credits: Option<u64>,
	unvalued: BTreeMap<Unvalued, u64>,
}

impl Sum {
	fn add(&mut self, value: Result<u64, Unvalued>) {
		match value {
			Ok(value) => self.credits = Some(self.credits.unwrap_or(0).saturating_add(value)),
			Err(reason) => *self.unvalued.entry(reason).or_default() += 1,
		}
	}
}

#[derive(Default)]
pub(crate) struct SystemValue {
	bodies: Sum,
	pub(crate) discovery_scan: Option<u64>,
	minimum_credit_bodies: u64,
}

impl SystemValue {
	fn add_discovery(&mut self, credits: u64) {
		self.discovery_scan = Some(self.discovery_scan.unwrap_or(0).saturating_add(credits));
	}

	/// How many bodies have no value. Belts and rings never have one.
	pub(crate) fn unvalued(&self) -> u64 {
		let reasons = self.bodies.unvalued.iter();
		reasons
			.filter(|(reason, _)| **reason != Unvalued::BeltOrRing)
			.map(|(_, count)| count)
			.sum()
	}

	pub(crate) fn total(&self) -> Option<u64> {
		self.bodies
			.credits
			.into_iter()
			.chain(self.discovery_scan)
			.reduce(u64::saturating_add)
	}
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ExplorationTotals {
	pub systems: u64,
	pub bodies: u64,
	pub mapped_bodies: u64,
	/// `body_credits` and `discovery_scan_credits` together. `None` when neither
	/// is known, which is not zero credits.
	pub estimated_credits: Option<u64>,
	pub body_credits: Option<u64>,
	/// What discovery scans add for every body but the arrival star.
	pub discovery_scan_credits: Option<u64>,
	/// Bodies that a discovery scan counted and no usable scan describes. Each
	/// adds only the minimum credit, so the real payout can be much higher.
	pub minimum_credit_bodies: u64,
	/// Bodies left out of the estimate, by reason.
	pub unvalued_bodies: BTreeMap<Unvalued, u64>,
	/// Valued without a first bonus because the scan omits the flags.
	pub bonus_flags_unknown: u64,
	/// The part of `estimated_credits` in systems that may already be sold or
	/// lost, as the two counts below say.
	pub uncertain_credits: Option<u64>,
	/// Systems that an ambiguous sale may already have cleared.
	pub possibly_sold_systems: u64,
	/// Systems that a death may already have lost.
	pub possibly_lost_systems: u64,
	/// The first record of the system held longest.
	pub oldest: Option<Evidence>,
}

pub(crate) fn exploration_totals(systems: &BTreeMap<u64, System>) -> ExplorationTotals {
	let mut value = SystemValue::default();
	let mut totals = ExplorationTotals {
		systems: count(systems.len()),
		..Default::default()
	};
	for system in systems.values() {
		totals.bodies += count(system.bodies.len());
		totals.possibly_sold_systems += u64::from(system.possibly_sold);
		totals.possibly_lost_systems += u64::from(system.possibly_lost.is_some());
		system.add_value(&mut value);
		if system.is_uncertain() {
			totals.uncertain_credits = totals
				.uncertain_credits
				.into_iter()
				.chain(system.value().total())
				.reduce(u64::saturating_add);
		}
		for body in system.bodies.values() {
			totals.mapped_bodies += u64::from(body.is_mapped());
			totals.bonus_flags_unknown += u64::from(body.bonus_flags_unknown());
		}
	}
	totals.estimated_credits = value.total();
	totals.body_credits = value.bodies.credits;
	totals.discovery_scan_credits = value.discovery_scan;
	totals.minimum_credit_bodies = value.minimum_credit_bodies;
	totals.unvalued_bodies = value.bodies.unvalued;
	totals.oldest = systems
		.values()
		.map(|system| &system.first)
		.min_by_key(|first| first.sequence)
		.cloned();
	totals
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ExobiologyTotals {
	pub organisms: u64,
	/// Base value from the commander's own earlier sales, without bonuses.
	pub estimated_credits: Option<u64>,
	/// Extra credits if every organism reported as not logged earns the
	/// first-logged bonus. Never part of `estimated_credits`.
	pub possible_first_logged_bonus: Option<u64>,
	pub unvalued_organisms: BTreeMap<Unvalued, u64>,
	/// Organisms whose events don't say whether they were logged before.
	pub logged_flag_unknown: u64,
	pub oldest: Option<Evidence>,
}

pub(crate) fn exobiology_totals(
	organisms: &[Organism],
	species_values: &BTreeMap<String, u64>,
) -> ExobiologyTotals {
	let mut sum = Sum::default();
	let mut bonus = None::<u64>;
	let mut logged_flag_unknown = 0;
	for organism in organisms {
		let value = organism.value(species_values);
		sum.add(value);
		if let Some(possible) = organism.possible_bonus(value) {
			bonus = Some(bonus.unwrap_or(0).saturating_add(possible));
		}
		logged_flag_unknown += u64::from(organism.was_logged.is_none());
	}
	ExobiologyTotals {
		organisms: count(organisms.len()),
		estimated_credits: sum.credits,
		possible_first_logged_bonus: bonus,
		unvalued_organisms: sum.unvalued,
		logged_flag_unknown,
		oldest: organisms
			.iter()
			.map(|organism| &organism.evidence)
			.min_by_key(|first| first.sequence)
			.cloned(),
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SystemRow {
	#[serde(serialize_with = "decimal")]
	pub system_address: u64,
	pub system_name: Option<String>,
	pub bodies: u64,
	pub mapped_bodies: u64,
	pub estimated_credits: Option<u64>,
	pub discovery_scan_credits: Option<u64>,
	pub minimum_credit_bodies: u64,
	pub unvalued_bodies: BTreeMap<Unvalued, u64>,
	pub first: Evidence,
	pub latest: Evidence,
	pub possibly_sold: bool,
	pub possibly_lost: Option<Evidence>,
}

pub(crate) fn system_rows(systems: &BTreeMap<u64, System>) -> Vec<SystemRow> {
	let mut rows: Vec<_> = systems
		.iter()
		.map(|(address, system)| {
			let value = system.value();
			SystemRow {
				system_address: *address,
				system_name: system.name.clone(),
				bodies: count(system.bodies.len()),
				mapped_bodies: count(
					system
						.bodies
						.values()
						.filter(|body| body.is_mapped())
						.count(),
				),
				estimated_credits: value.total(),
				discovery_scan_credits: value.discovery_scan,
				minimum_credit_bodies: value.minimum_credit_bodies,
				unvalued_bodies: value.bodies.unvalued,
				first: system.first.clone(),
				latest: system.latest.clone(),
				possibly_sold: system.possibly_sold,
				possibly_lost: system.possibly_lost.clone(),
			}
		})
		.collect();
	rows.sort_by_key(|row| row.first.sequence);
	rows
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OrganismRow {
	#[serde(serialize_with = "decimal")]
	pub system_address: u64,
	pub system_name: Option<String>,
	#[serde(serialize_with = "decimal")]
	pub body_id: u64,
	pub genus: Option<String>,
	pub species: String,
	pub species_name: Option<String>,
	pub variant: Option<String>,
	pub estimated_credits: Option<u64>,
	pub unvalued: Option<Unvalued>,
	pub possible_first_logged_bonus: Option<u64>,
	pub was_logged: Option<bool>,
	pub evidence: Evidence,
	/// A sale took the same species from another body or from this one.
	pub body_ambiguous: bool,
}

pub(crate) fn organism_rows(
	organisms: &[Organism],
	species_values: &BTreeMap<String, u64>,
) -> Vec<OrganismRow> {
	organisms
		.iter()
		.map(|organism| {
			let value = organism.value(species_values);
			OrganismRow {
				system_address: organism.system_address,
				system_name: organism.system_name.clone(),
				body_id: organism.body_id,
				genus: organism.genus.clone(),
				species: organism.species.clone(),
				species_name: organism.species_name.clone(),
				variant: organism.variant.clone(),
				estimated_credits: value.ok(),
				unvalued: value.err(),
				possible_first_logged_bonus: organism.possible_bonus(value),
				was_logged: organism.was_logged,
				evidence: organism.evidence.clone(),
				body_ambiguous: organism.body_ambiguous,
			}
		})
		.collect()
}
