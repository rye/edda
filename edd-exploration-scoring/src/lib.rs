//! Tells how good a reason there is to look at a body, and what it may be worth.
//!
//! A commander who explores Elite Dangerous scans many bodies and can visit few of them.
//! This crate has two separate answers. Neither opens a connection or reads a file.
//!
//! - **A score from 0 to 100** says how good a reason there is to act now. [`assess`]
//!   judges a body in three categories: mapping it, sampling its life, and gathering
//!   materials. The rules are chosen by this project. A score is not a number of credits
//!   and not a probability.
//! - **An estimate in credits** says what a scan or a map of the body would sell for. It
//!   uses formulas that players worked out, and is in the module [`body_value`]. All of
//!   Eddington uses these: `edd-commander-state` for what the commander has not sold, and
//!   `edd-galaxy-store` for the value of the bodies in the galaxy.
//!
//! The scores do not use the estimates. To have both from the journal, give each `Scan`
//! event to [`ScoringState`] and to [`body_value::BodyValueInput::from_journal_scan`]. A
//! [`BodyEvidence`] is not enough for an estimate of a star, because it lacks the mass.
//!
//! # From one body
//!
//! Fill in a [`BodyEvidence`] with what is known, and leave the rest at `None`.
//!
//! ```
//! use edd_exploration_scoring::{Action, BodyEvidence, Tier, assess};
//!
//! let evidence = BodyEvidence {
//!     planet_class: Some("Water world".into()),
//!     terraform_state: Some(String::new()),
//!     landable: Some(false),
//!     ..BodyEvidence::default()
//! };
//! let assessment = assess(&evidence);
//! assert_eq!(assessment.cartography.score, Some(80));
//! assert_eq!(assessment.cartography.action, Action::Map);
//!
//! // Nothing is known about materials, which is not the same as a low score.
//! assert_eq!(assessment.materials.score, None);
//! assert_eq!(assessment.materials.tier, Tier::Unknown);
//! ```
//!
//! # From the journal
//!
//! [`ScoringState`] reads the events of a commander's journal, remembers what is known
//! about the bodies of the current system, and says when something is worth an [`Alert`].
//! The crate `edd-exploration` has simpler suggestions from the same events, and its page
//! compares the crates that read them.
//!
//! # What gives which score
//!
//! For [`Category::Cartography`], the class of the body decides:
//!
//! | Class in the journal | Score | If terraformable |
//! | --- | --- | --- |
//! | `Earthlike body` | 95 | 95 |
//! | `Water world` | 80 | 100 |
//! | `Ammonia world` | 80 | 80 |
//! | `High metal content body` | 25 | 85 |
//! | `Rocky body` | 5 | 75 |
//! | `Sudarsky class II gas giant` | 25 | 25 |
//! | `Metal rich body` | 20 | 20 |
//! | `Rocky ice body`, `Icy body` | 5 | 5 |
//! | Any other planet, and stars | 10 | 10 |
//!
//! Five points are added, up to 100, if the scan said that nobody had mapped the body. The
//! action is [`Action::Map`] for every planet that this commander has not mapped.
//!
//! For [`Category::Biology`], it is the number of signals: 30 points for one, 10 more for
//! each further one, and 80 for six or more. It is 95 if the commander has begun, but not
//! finished, one of the few species that this crate knows to pay well. It is 0 if a ship
//! can't land, if there are no signals, or if as many species are sampled as there are
//! signals. If it is not known whether a ship can land, the score stays, but no action is
//! suggested.
//!
//! For [`Category::Materials`], it is the largest share of polonium, yttrium, technetium,
//! ruthenium, tellurium or antimony: 40 points from 1 percent, 20 below that, and 5 if the
//! body has none of them. A material that the caller asked for gives 75 if a scan says that a
//! ship can land. The action needs such a scan too, and one of these materials.
//!
//! # Codes
//!
//! These are the codes in [`CategoryScore::reasons`] and [`CategoryScore::unknowns`]. A
//! `U` marks those for something unknown.
//!
//! | Code | Meaning |
//! | --- | --- |
//! | `OBSERVED_WORLD_CLASS` | The class of the planet is known |
//! | `TERRAFORMABLE` | The body can be terraformed |
//! | `FIRST_MAPPING_CANDIDATE_NOT_GUARANTEED` | Nobody had mapped it when it was scanned |
//! | `FIRST_DISCOVERY_CANDIDATE_NOT_GUARANTEED` | Nobody had discovered it when it was scanned |
//! | `MAPPED_BY_COMMANDER` | This commander has mapped it |
//! | `TERRAFORM_STATE_UNKNOWN` U | Whether it can be terraformed |
//! | `MASS_UNKNOWN` U | The mass, which is always missing for a star |
//! | `BIOLOGICAL_SIGNALS` | It has at least one |
//! | `GENERA_IDENTIFIED_NOT_SPECIES` | Mapping showed the genera, but these do not tell the species |
//! | `IDENTIFIED_HIGH_VALUE_SPECIES` | A begun species is known to pay well |
//! | `NO_FOOTFALL_REPORTED_BONUS_UNCONFIRMED` | The scan said that nobody had walked there, which can't be trusted in an inhabited system |
//! | `NOT_LANDABLE` | A ship can't land |
//! | `ALL_REPORTED_SPECIES_SAMPLED` | As many species are sampled as there are signals |
//! | `FIRST_LOGGED_BONUS_NOT_ESTABLISHED` U | Whether a bonus for the first sample is paid. It is always there |
//! | `SPECIES_VALUE_UNKNOWN` U | What the species pay |
//! | `LANDABILITY_UNKNOWN` U | Whether a ship can land |
//! | `RARE_ENGINEERING_MATERIAL_PRESENT` | It has one of the six materials above |
//! | `MINING_LOCATIONS_VALUE_UNKNOWN` | It has places for mining, but not known how good ones |
//! | `REQUESTED_MATERIAL_OBSERVED` | It has the material that the caller asked for |
//! | `HARVEST_YIELD_AND_CARGO_PROFIT_UNKNOWN` U | What gathering brings. It is always there |
//! | `MATERIAL_COMPOSITION_UNKNOWN` U | Which materials it has |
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
/// The version of the rules behind [`assess`]. An [`Assessment`] carries it.
pub const RULE_VERSION: u32 = 1;

/// What is known about one body.
///
/// `None` means that a fact is not known, which is not the same as a "no". An assessment
/// names the important facts that are missing. [`ScoringState`] fills this in from the
/// journal. The text is as the game writes it there, for example `Water world`.
///
/// Not every fact changes a score. The name, atmosphere, temperature, gravity and
/// composition are only kept for the caller. The mass, the mining places,
/// [`was_discovered`](Self::was_discovered) and [`was_footfalled`](Self::was_footfalled)
/// only add a reason or an unknown.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BodyEvidence {
	/// The name of the body.
	pub name: Option<String>,
	/// The class of a planet, for example `Water world`. The scores know only the
	/// journal's spelling.
	pub planet_class: Option<String>,
	/// The class of a star, for example `G`.
	pub star_type: Option<String>,
	/// Whether the body can be terraformed, in the game's words.
	///
	/// Only `Terraformable` raises a score. The journal has an empty text for a body that
	/// can't be terraformed.
	pub terraform_state: Option<String>,
	/// Whether a ship can land.
	pub landable: Option<bool>,
	/// Whether somebody had already discovered the body, when it was scanned.
	pub was_discovered: Option<bool>,
	/// Whether somebody had already mapped the body, when it was scanned.
	pub was_mapped: Option<bool>,
	/// Whether somebody had already walked on the body, when it was scanned.
	///
	/// In an inhabited system `Some(false)` can't be trusted, and this crate does not know
	/// whether a system is inhabited.
	pub was_footfalled: Option<bool>,
	/// Whether this commander is known to have mapped the body. False can also mean that
	/// nothing is known.
	pub mapped_by_commander: bool,
	/// The mass, in masses of the Earth. A star has none.
	pub mass_earth: Option<f64>,
	/// The kind of atmosphere, for example `CarbonDioxide`.
	pub atmosphere_type: Option<String>,
	/// The temperature of the surface, in kelvins.
	pub temperature_k: Option<f64>,
	/// The gravity at the surface, in meters per second squared.
	pub gravity_ms2: Option<f64>,
	/// What the body is made of: the fractions of `Ice`, `Rock` and `Metal`, from 0 to 1.
	pub composition: Option<BTreeMap<String, f64>>,
	/// The materials on the surface, by lowercase name, in percent from 0 to 100.
	pub materials: Option<BTreeMap<String, f64>>,
	/// How many biological signals the game reported. The rules take each one as one
	/// species.
	pub biological_signals: Option<u64>,
	/// How many places for mining on the surface the game reported.
	pub mining_locations: Option<u64>,
	/// The genera of life that mapping the body showed, as the game's codes.
	pub genera: Vec<String>,
	/// The species that this commander has begun to sample, as the game's codes.
	///
	/// The value is true once the last sample is taken and the game has reported the
	/// species as analyzed.
	pub species: BTreeMap<String, bool>,
}

/// A reason to look at a body. Each has a score of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
	/// Scanning and mapping the body, to sell the data.
	Cartography,
	/// Sampling the life on the body.
	Biology,
	/// Gathering raw materials on the surface.
	Materials,
}

/// A score as a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
	/// There is no score, because too little is known.
	Unknown,
	/// A score from 0 to 29.
	Low,
	/// A score from 30 to 69.
	Moderate,
	/// A score from 70 to 89.
	High,
	/// A score of 90 or more.
	Exceptional,
}

/// What the commander could do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
	/// Map the body with probes. The game calls this a detailed surface scan.
	Map,
	/// Land and look for life to sample.
	Sample,
	/// Take the missing samples of a species that is already begun.
	FinishSampling,
	/// Land and gather raw materials.
	GatherMaterials,
	/// Nothing: it is done, not possible, not worth it, or too little is known.
	None,
}

/// How good a reason one [`Category`] is to look at a body.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryScore {
	/// What the score is about.
	pub category: Category,
	/// The score, from 0 to 100. A higher one is a better reason to act.
	///
	/// `None` means that too little is known, which is not the same as a score of 0.
	pub score: Option<u8>,
	/// The score as a word.
	pub tier: Tier,
	/// What the commander could do.
	///
	/// The score can be high even if this is [`Action::None`], for example when the body
	/// is already mapped.
	pub action: Action,
	/// What speaks for or against the body, as [codes](crate#codes) for a program.
	pub reasons: Vec<String>,
	/// What is not known, as [codes](crate#codes) for a program.
	pub unknowns: Vec<String>,
	/// What the species that are begun but not finished pay at least, in credits.
	///
	/// It adds up the base prices, without any bonus. This crate has the price of only
	/// three species: Stratum Tectonicas, Fonticulua Segmentatus and Fonticulua Fluctus.
	/// `None` means that none of these is begun and unfinished. It is always `None` outside
	/// of [`Category::Biology`].
	pub known_species_base_credits: Option<u64>,
	/// The material that the caller asked for, in lowercase, if the body has it.
	///
	/// Only [`assess_with_target`] sets it, and only for [`Category::Materials`].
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

/// How good a reason there is to look at a body, in each category.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assessment {
	/// The [`RULE_VERSION`] that made it.
	pub rule_version: u32,
	/// The highest score of the categories that suggest an action, from 0 to 100.
	///
	/// `None` means that no category with a score suggests one.
	pub priority: Option<u8>,
	/// Whether to map the body, by its class. The [crate page](crate#what-gives-which-score)
	/// has the points for this and the other two.
	///
	/// Look at [`action`](CategoryScore::action) too: the score stays high when the body is
	/// mapped.
	pub cartography: CategoryScore,
	/// Whether to look for life, by the number of biological signals.
	pub biology: CategoryScore,
	/// Whether to gather materials, by the rare ones that a scan found.
	///
	/// Without a wish of the caller the score is at most 40. How much can be gathered is
	/// not known.
	pub materials: CategoryScore,
}

/// A finding that is important enough to interrupt the commander, with a text to read
/// aloud.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alert {
	/// What it is about.
	pub category: Category,
	/// The score, from 70 to 100.
	pub score: u8,
	/// What the commander could do.
	pub action: Action,
	/// The finding in English, to be read aloud. It does not name the body.
	pub text: String,
}

impl Assessment {
	/// The findings that are important enough to interrupt the commander.
	///
	/// These are the categories with a score of at least 70 that suggest an action. The
	/// list is sorted with the highest score first, and has at most one entry for each
	/// category. `evidence` must be what the assessment was made from, because the texts
	/// use it.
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

/// Judges a body by what is known about it.
///
/// It guesses nothing: the number of signals or a genus does not tell the species. The
/// important facts that are missing are listed in [`CategoryScore::unknowns`].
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

/// Judges a body like [`assess`], for a commander who is looking for a material.
///
/// If a ship can land and a scan found the material `target`, [`Assessment::materials`]
/// gets a score of 75, enough for an [`Alert`]. How much of it there is does not matter.
///
/// `target` is the name of the material in the game's code, for example `polonium`. Case
/// and spaces around it do not matter. A name that is empty, longer than 64 bytes, or has
/// something other than the letters A to Z and underscores is ignored. `None` is the same
/// as [`assess`].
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
