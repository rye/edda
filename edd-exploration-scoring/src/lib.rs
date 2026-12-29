//! Deterministic investigation priorities from journal evidence, without I/O.
//! Scores are product heuristics, not credit estimates or probabilities.
//! The separate [`body_value`] module provides community-formula credit estimates.
//!
//! Supply observed facts; an unspecified fact remains unknown rather than
//! becoming negative evidence. This synthetic body is known to be landable.
//!
//! ```
//! use edd_exploration_scoring::{BodyEvidence, assess};
//!
//! let evidence = BodyEvidence {
//!     landable: Some(true),
//!     ..BodyEvidence::default()
//! };
//! let assessment = assess(&evidence);
//! println!("{assessment:?}");
//! ```
pub mod body_value;
mod state;
use serde::{Deserialize, Serialize};
pub use state::{Observation, ScoringState};
use std::collections::BTreeMap;

#[expect(
	clippy::cast_precision_loss,
	reason = "Speech formats approximate millions of credits to one decimal place"
)]
fn millions_of_credits(value: u64) -> f64 {
	value as f64 / 1_000_000.0
}
pub const RULE_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BodyEvidence {
	pub name: Option<String>,
	pub planet_class: Option<String>,
	pub star_type: Option<String>,
	pub terraform_state: Option<String>,
	pub landable: Option<bool>,
	pub was_discovered: Option<bool>,
	pub was_mapped: Option<bool>,
	pub was_footfalled: Option<bool>,
	pub mapped_by_commander: bool,
	pub mass_earth: Option<f64>,
	pub atmosphere_type: Option<String>,
	pub temperature_k: Option<f64>,
	pub gravity_ms2: Option<f64>,
	/// Fractions from 0 to 1 of `Ice`, `Rock` and `Metal`.
	pub composition: Option<BTreeMap<String, f64>>,
	/// Percentages from 0 to 100 by lowercase material name.
	pub materials: Option<BTreeMap<String, f64>>,
	pub biological_signals: Option<u64>,
	pub mining_locations: Option<u64>,
	pub genera: Vec<String>,
	/// Canonical species tokens observed by `ScanOrganic`; values mean Analyse complete.
	pub species: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
	Cartography,
	Biology,
	Materials,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
	Unknown,
	Low,
	Moderate,
	High,
	Exceptional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
	Map,
	Sample,
	FinishSampling,
	GatherMaterials,
	None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryScore {
	pub category: Category,
	/// From 0 to 100; a higher score is a better reason to act. None means
	/// insufficient evidence, not zero value.
	pub score: Option<u8>,
	pub tier: Tier,
	pub action: Action,
	pub reasons: Vec<String>,
	pub unknowns: Vec<String>,
	/// Conservative sum for identified, unfinished species in the small value catalog.
	/// Excludes unknown species, first-logged and other bonuses. Not earned credits.
	pub known_species_base_credits: Option<u64>,
	pub target_material: Option<String>,
}

impl CategoryScore {
	fn new(
		category: Category,
		score: Option<u8>,
		action: Action,
		reasons: Vec<String>,
		unknowns: Vec<String>,
	) -> Self {
		let tier = match score {
			None => Tier::Unknown,
			Some(0..=29) => Tier::Low,
			Some(30..=69) => Tier::Moderate,
			Some(70..=89) => Tier::High,
			Some(_) => Tier::Exceptional,
		};
		Self {
			category,
			score,
			tier,
			action,
			reasons,
			unknowns,
			known_species_base_credits: None,
			target_material: None,
		}
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assessment {
	pub rule_version: u32,
	/// The highest score of the categories that suggest an action, from 0 to 100.
	/// None if no category suggests one.
	pub priority: Option<u8>,
	pub cartography: CategoryScore,
	pub biology: CategoryScore,
	pub materials: CategoryScore,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alert {
	pub category: Category,
	/// From 70 to 100. Alerts are sorted with the highest score first.
	pub score: u8,
	pub action: Action,
	pub text: String,
}

impl Assessment {
	/// Only actionable high-priority findings interrupt routine narration.
	#[must_use]
	pub fn alerts(&self, evidence: &BodyEvidence) -> Vec<Alert> {
		let mut alerts = Vec::new();
		if let Some(score) = self.cartography.score.filter(|score| *score >= 70)
			&& self.cartography.action == Action::Map
		{
			let reason = if terraformable(evidence) {
				"Terraformable body"
			} else {
				"Valuable world class"
			};
			alerts.push(Alert {
				category: Category::Cartography,
				score,
				action: Action::Map,
				text: format!("Alert: Cartography priority. {reason}. Suggest DSS scan."),
			});
		}
		if let Some(score) = self.biology.score.filter(|score| *score >= 70)
			&& self.biology.action != Action::None
		{
			let details = if let Some(value) = self.biology.known_species_base_credits {
				format!(
					"Identified samples: at least {:.1} million base credits. ",
					millions_of_credits(value)
				)
			} else {
				format!(
					"{} biological signals; species value unknown. ",
					evidence
						.biological_signals
						.map_or_else(|| "Reported".into(), |v| v.to_string())
				)
			};
			let action = match self.biology.action {
				Action::Map => "Suggest DSS scan.",
				Action::FinishSampling => "Finish genetic sampling.",
				_ => "Suggest surface sampling.",
			};
			alerts.push(Alert {
				category: Category::Biology,
				score,
				action: self.biology.action,
				text: format!("Alert: Biology priority. {details}{action}"),
			});
		}
		alerts.sort_by_key(|alert| std::cmp::Reverse(alert.score));
		if let Some(target) = &self.materials.target_material
			&& self.materials.action == Action::GatherMaterials
		{
			alerts.push(Alert {
				category: Category::Materials,
				score: 75,
				action: Action::GatherMaterials,
				text: format!(
					"Alert: {target} present in surface materials. Gathering yield unknown."
				),
			});
			alerts.sort_by_key(|alert| std::cmp::Reverse(alert.score));
		}
		alerts
	}
}

fn terraformable(e: &BodyEvidence) -> bool {
	e.terraform_state.as_deref() == Some("Terraformable")
}

/// Evaluate observed properties without predicting species from genus or habitat.
#[must_use]
pub fn assess(e: &BodyEvidence) -> Assessment {
	let cartography = assess_cartography(e);
	let biology = assess_biology(e);
	let materials = assess_materials(e);
	let priority = [
		cartography
			.score
			.filter(|_| cartography.action != Action::None),
		biology.score.filter(|_| biology.action != Action::None),
		materials.score.filter(|_| materials.action != Action::None),
	]
	.into_iter()
	.flatten()
	.max();
	Assessment {
		rule_version: RULE_VERSION,
		priority,
		cartography,
		biology,
		materials,
	}
}

fn assess_cartography(e: &BodyEvidence) -> CategoryScore {
	let mut reasons = Vec::new();
	let mut unknowns = Vec::new();
	let mut value = match e.planet_class.as_deref() {
		Some("Earthlike body") => Some(95),
		Some("Water world") if terraformable(e) => Some(100),
		Some("Water world" | "Ammonia world") => Some(80),
		Some("High metal content body") if terraformable(e) => Some(85),
		Some("Rocky body") if terraformable(e) => Some(75),
		Some("High metal content body" | "Sudarsky class II gas giant") => Some(25),
		Some("Metal rich body") => Some(20),
		Some("Rocky body" | "Rocky ice body" | "Icy body") => Some(5),
		Some(_) => Some(10),
		None if e.star_type.is_some() => Some(10),
		None => None,
	};
	if e.planet_class.is_some() {
		reasons.push("OBSERVED_WORLD_CLASS".into());
	}
	if terraformable(e) {
		reasons.push("TERRAFORMABLE".into());
	}
	if e.terraform_state.is_none() {
		unknowns.push("TERRAFORM_STATE_UNKNOWN".into());
	}
	if e.mass_earth.is_none() {
		unknowns.push("MASS_UNKNOWN".into());
	}
	if e.was_mapped == Some(false) {
		reasons.push("FIRST_MAPPING_CANDIDATE_NOT_GUARANTEED".into());
		value = value.map(|score: u8| score.saturating_add(5).min(100));
	}
	if e.was_discovered == Some(false) {
		reasons.push("FIRST_DISCOVERY_CANDIDATE_NOT_GUARANTEED".into());
	}
	let mapping_done = e.mapped_by_commander;
	let map_action = if !mapping_done && e.planet_class.is_some() {
		Action::Map
	} else {
		Action::None
	};
	if mapping_done {
		reasons.push("MAPPED_BY_COMMANDER".into());
	}
	CategoryScore::new(Category::Cartography, value, map_action, reasons, unknowns)
}

fn assess_biology(e: &BodyEvidence) -> CategoryScore {
	let mut reasons = Vec::new();
	let mut unknowns = vec!["FIRST_LOGGED_BONUS_NOT_ESTABLISHED".into()];
	let count = e.biological_signals;
	let mut bio = count.map(|count| {
		if count == 0 {
			0
		} else {
			20 + 10 * count.min(6) as u8
		}
	});
	if count.is_some_and(|count| count > 0) {
		reasons.push("BIOLOGICAL_SIGNALS".into());
	}
	if !e.genera.is_empty() {
		reasons.push("GENERA_IDENTIFIED_NOT_SPECIES".into());
	}
	let mut known_value = 0;
	let mut unfinished = false;
	let mut unknown_species = false;
	for (species, complete) in &e.species {
		if *complete {
			continue;
		}
		unfinished = true;
		match species_value(species) {
			Some(value) => known_value += value,
			None => unknown_species = true,
		}
	}
	if e.species.is_empty() || unknown_species {
		unknowns.push("SPECIES_VALUE_UNKNOWN".into());
	}
	if known_value >= 10_000_000 {
		bio = Some(95);
		reasons.push("IDENTIFIED_HIGH_VALUE_SPECIES".into());
	}
	if e.was_footfalled == Some(false) {
		reasons.push("NO_FOOTFALL_REPORTED_BONUS_UNCONFIRMED".into());
	}
	let all_sampled = count.is_some_and(|count| {
		count > 0 && e.species.values().filter(|complete| **complete).count() as u64 >= count
	});
	let mut action = if unfinished {
		Action::FinishSampling
	} else if count.is_some_and(|count| count > 0) {
		if e.mapped_by_commander || !e.genera.is_empty() {
			Action::Sample
		} else {
			Action::Map
		}
	} else {
		Action::None
	};
	match e.landable {
		Some(false) => {
			bio = Some(0);
			action = Action::None;
			reasons.push("NOT_LANDABLE".into());
		}
		None => {
			action = Action::None;
			unknowns.push("LANDABILITY_UNKNOWN".into());
		}
		_ => (),
	}
	if all_sampled {
		bio = Some(0);
		action = Action::None;
		reasons.push("ALL_REPORTED_SPECIES_SAMPLED".into());
	}
	let mut biology = CategoryScore::new(Category::Biology, bio, action, reasons, unknowns);
	biology.known_species_base_credits = (known_value > 0).then_some(known_value);

	biology
}

fn assess_materials(e: &BodyEvidence) -> CategoryScore {
	let mut reasons = Vec::new();
	let mut unknowns = vec!["HARVEST_YIELD_AND_CARGO_PROFIT_UNKNOWN".into()];
	let materials_score = e.materials.as_ref().map(|materials| {
		let rare = [
			"polonium",
			"yttrium",
			"technetium",
			"ruthenium",
			"tellurium",
			"antimony",
		];
		let best = rare
			.iter()
			.filter_map(|name| materials.get(*name))
			.copied()
			.fold(0.0, f64::max);
		if best > 0.0 {
			reasons.push("RARE_ENGINEERING_MATERIAL_PRESENT".into());
		}
		if best >= 1.0 {
			40
		} else if best > 0.0 {
			20
		} else {
			5
		}
	});
	if e.materials.is_none() {
		unknowns.push("MATERIAL_COMPOSITION_UNKNOWN".into());
	}
	if e.mining_locations.is_some_and(|count| count > 0) {
		reasons.push("MINING_LOCATIONS_VALUE_UNKNOWN".into());
	}
	CategoryScore::new(
		Category::Materials,
		materials_score,
		if e.landable == Some(true) && materials_score.is_some_and(|v| v >= 20) {
			Action::GatherMaterials
		} else {
			Action::None
		},
		reasons,
		unknowns,
	)
}

/// Deliberately small confirmed-species catalog. No habitat/genus inference.
fn species_value(token: &str) -> Option<u64> {
	match token {
		"$Codex_Ent_Stratum_07_Name;" | "$Codex_Ent_Fonticulus_01_Name;" => Some(19_010_800),
		"$Codex_Ent_Fonticulus_05_Name;" => Some(20_000_000),
		_ => None,
	}
}

/// An explicit material objective can promote an observed deposit, never a count
/// of mining locations without a matching material observation.
pub fn assess_with_target(e: &BodyEvidence, target: Option<&str>) -> Assessment {
	let mut result = assess(e);
	let target = target
		.map(str::trim)
		.filter(|s| {
			!s.is_empty()
				&& s.len() <= 64
				&& s.bytes().all(|c| c.is_ascii_alphabetic() || c == b'_')
		})
		.map(str::to_ascii_lowercase);
	if let Some(target) = target
		&& e.landable == Some(true)
		&& e.materials
			.as_ref()
			.and_then(|materials| materials.get(&target))
			.is_some_and(|v| v.is_finite() && *v > 0.0 && *v <= 100.0)
	{
		result.materials.score = Some(75);
		result.materials.tier = Tier::High;
		result.materials.action = Action::GatherMaterials;
		result.materials.target_material = Some(target);
		result
			.materials
			.reasons
			.push("REQUESTED_MATERIAL_OBSERVED".into());
		result.priority = Some(result.priority.unwrap_or(0).max(75));
	}
	result
}
