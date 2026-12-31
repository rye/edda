//! Held items, their estimates and the rows and totals reported for them.
use super::{BodyValueInput, count};
use crate::Evidence;
use crate::fields::decimal;
use edd_exploration_scoring::body_value::{Body as BodyKind, estimate_body_value};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Why something that is held has no estimate.
///
/// JSON has it in snake case, such as `missing_mass`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unvalued {
	/// It is a belt cluster or a ring. The formula does not cover them.
	BeltOrRing,
	/// The scan names neither a type of star nor a class of planet.
	MissingClass,
	/// The formula does not know the type of star or the class of planet, for example
	/// because an update of the game added it.
	UnrecognizedClass,
	/// The scan has no mass, or one that the formula can't use.
	MissingMass,
	/// The body was mapped, but no scan of it is held. An earlier one may have been sold,
	/// lost, or come from a navigation beacon.
	MappedWithoutScan,
	/// The commander has not sold this species since the last commander reset, or the
	/// value could not be kept.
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

/// How much exploration data there is in some systems, and what it is worth.
///
/// It is made for what is held, for what a sale cleared, and for what a death lost.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ExplorationTotals {
	/// Systems with at least one body here.
	pub systems: u64,
	/// Bodies that were scanned or mapped, with belt clusters.
	pub bodies: u64,
	/// Those of them that were mapped.
	pub mapped_bodies: u64,
	/// `body_credits` and `discovery_scan_credits` together. `None` if neither is known,
	/// which does not mean 0.
	pub estimated_credits: Option<u64>,
	/// What the scans and maps are worth. `None` if no body could be valued.
	pub body_credits: Option<u64>,
	/// What the discovery scans add: see [What it is worth](super#what-it-is-worth).
	/// `None` if no system had one.
	pub discovery_scan_credits: Option<u64>,
	/// Bodies that a discovery scan counted, but of which there is no usable scan. Each
	/// adds only the least, 500 credits, so the game can pay much more.
	pub minimum_credit_bodies: u64,
	/// How many bodies are not in `body_credits`, by reason. Empty if all are.
	pub unvalued_bodies: BTreeMap<Unvalued, u64>,
	/// Bodies whose scan did not say whether somebody had discovered or mapped them
	/// before. They are valued without that bonus.
	pub bonus_flags_unknown: u64,
	/// The part of `estimated_credits` in systems that may already be sold or lost, as
	/// the next two fields count them. `None` if there are none, or if they could not be
	/// valued.
	pub uncertain_credits: Option<u64>,
	/// Systems that a sale with an ambiguous name may have cleared.
	pub possibly_sold_systems: u64,
	/// Systems that a death may have lost.
	pub possibly_lost_systems: u64,
	/// The first record of the system that is held longest. `None` if there is no system.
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

/// How many organisms there are, and what they are worth.
///
/// It is made for what is held, for what a sale cleared, and for what a death lost.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ExobiologyTotals {
	/// Organisms with a complete sample. The same species on two bodies counts twice.
	pub organisms: u64,
	/// What they are worth without bonuses, by the commander's own sales. `None` if no
	/// value is known, which does not mean 0.
	pub estimated_credits: Option<u64>,
	/// What the game may pay in addition, if the commander was the first to log an
	/// organism: four times the value of each that the game reported as not logged. It is
	/// not in `estimated_credits`. `None` if there is none, or its value is not known.
	pub possible_first_logged_bonus: Option<u64>,
	/// How many organisms are not in `estimated_credits`, by reason.
	pub unvalued_organisms: BTreeMap<Unvalued, u64>,
	/// Organisms whose event does not say whether somebody had logged them before.
	pub logged_flag_unknown: u64,
	/// The record of the organism that is held longest. `None` if there is none.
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

/// The exploration data of one system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SystemRow {
	/// The game's address of the system. JSON has it as text.
	#[serde(serialize_with = "decimal")]
	pub system_address: u64,
	/// The name of the system. `None` if no event has given it together with the data.
	pub system_name: Option<String>,
	/// Bodies that were scanned or mapped, with belt clusters.
	pub bodies: u64,
	/// Those of them that were mapped.
	pub mapped_bodies: u64,
	/// What the data is worth, with `discovery_scan_credits`. `None` if nothing could be
	/// valued.
	pub estimated_credits: Option<u64>,
	/// What the discovery scan adds. `None` if there was none.
	pub discovery_scan_credits: Option<u64>,
	/// As in [`ExplorationTotals::minimum_credit_bodies`].
	pub minimum_credit_bodies: u64,
	/// How many bodies have no value, by reason. Empty if all have one.
	pub unvalued_bodies: BTreeMap<Unvalued, u64>,
	/// The first scan or map that is in the data. Those that were sold or lost before are
	/// not considered.
	pub first: Evidence,
	/// The latest scan or map.
	pub latest: Evidence,
	/// Whether a sale with an ambiguous name may have cleared the system.
	pub possibly_sold: bool,
	/// The first death that may have lost it. `None` if there was none. Data that came
	/// later has the mark too, because it is for the whole system.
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

/// One organism with a complete sample.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OrganismRow {
	/// The game's address of the system. JSON has it as text.
	#[serde(serialize_with = "decimal")]
	pub system_address: u64,
	/// The name of the system. It is known only if the last event before the sample that
	/// named a system, an arrival or a scan, was about this one.
	pub system_name: Option<String>,
	/// The game's number of the body in its system. JSON has it as text.
	#[serde(serialize_with = "decimal")]
	pub body_id: u64,
	/// The game's symbol for the genus. `None` if the event had none that is usable.
	pub genus: Option<String>,
	/// The game's symbol for the species, such as `$Codex_Ent_Stratum_07_Name;`.
	pub species: String,
	/// The name of the species in the language of the game. `None` if the event had none.
	pub species_name: Option<String>,
	/// The game's symbol for the variant, which includes the color. `None` if the event
	/// had none.
	pub variant: Option<String>,
	/// What it is worth without bonuses: see
	/// [`UnsoldData::species_value`](super::UnsoldData::species_value).
	pub estimated_credits: Option<u64>,
	/// Why there is no estimate. `None` if there is one.
	pub unvalued: Option<Unvalued>,
	/// As in [`ExobiologyTotals::possible_first_logged_bonus`].
	pub possible_first_logged_bonus: Option<u64>,
	/// `WasLogged`: whether somebody had logged it before, as the game said. `None` if it
	/// didn't.
	pub was_logged: Option<bool>,
	/// The `ScanOrganic` that completed the sample.
	pub evidence: Evidence,
	/// Whether a sale took the same species, and it is not known from which body. This
	/// one may be the one that was sold, and the one that was taken off the list may
	/// still be held.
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
