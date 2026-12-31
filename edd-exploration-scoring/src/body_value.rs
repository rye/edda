//! Estimates how many credits a scan or a map of a body is worth.
//!
//! A commander sells exploration data to Universal Cartographics, a service in the game.
//! This module computes the price with formulas that players worked out. They are not
//! official.
//!
//! # What goes in
//!
//! The class of the body, its mass, and whether it can be terraformed come from the game.
//! So does whether somebody had discovered or mapped it before. [`BodyValueInput`] holds
//! these facts. All other numbers, such as the value of each class and the multipliers,
//! are estimates of the community. They come from the [forum thread by
//! MattG](https://forums.frontier.co.uk/threads/exploration-value-formulae.232000/) and
//! from the programs EDDI and EDMC-Pioneer.
//!
//! # The formula
//!
//! `k` is the coefficient of the class.
//!
//! - A **star** is worth `k + mass × k / 66.25`, with the mass in masses of the Sun.
//! - A **planet** has the base value `k + 0.56591828 × k × mass^0.2`, with the mass in
//!   masses of the Earth. If it can be terraformed, `k` is higher for some classes.
//! - A **scan** of a planet pays the base value, and at least 500 credits.
//! - A **map** of a planet pays the base value times a [`MappingBonus`], and at least 500
//!   credits. Another 30 percent of that are added, or 555 credits if that is more. This
//!   includes the scan. Efficient mapping pays another 25 percent of all.
//! - The **first discovery** of a planet multiplies all of this by 2.6. There is one
//!   exception, [`EstimateAssumptions::pre_odyssey_bubble_rule`].
//!
//! [`EstimateAssumptions`] tells which of these rules were used for a planet.
//!
//! | Class | `k` | Added if terraformable |
//! | --- | --- | --- |
//! | [`StarClass::Ordinary`] | 1,200 | |
//! | [`StarClass::WhiteDwarf`] | 14,057 | |
//! | [`StarClass::Neutron`], [`StarClass::BlackHole`] | 22,628 | |
//! | [`StarClass::SupermassiveBlackHole`] | 33.5678 | |
//! | [`PlanetClass::Ammonia`] | 96,932 | |
//! | [`PlanetClass::EarthLike`] | 64,831 | 116,295, always |
//! | [`PlanetClass::Water`] | 64,831 | 116,295 |
//! | [`PlanetClass::MetalRich`] | 21,790 | |
//! | [`PlanetClass::HighMetalContent`], [`PlanetClass::ClassIIGasGiant`] | 9,654 | 100,677 |
//! | [`PlanetClass::ClassIGasGiant`] | 1,656 | |
//! | [`PlanetClass::Other`] | 300 | 93,328 |
//!
//! # What it leaves out
//!
//! - For a star, the bonus for the first discovery. The estimate for an undiscovered star
//!   is too low.
//! - The credits for the discovery scan of a system, and the bonus for scanning or
//!   mapping all of its bodies.
//! - Belts and rings.
//! - Life on the body, which is sold elsewhere.

use serde_json::Value;

/// The version of the formulas and of the names that are recognized.
///
/// It is raised when the same input would give another result. A program that stores
/// estimates can compare it to find those that must be computed again.
pub const FORMULA_REVISION: i32 = 2;

/// The kinds of stars that the formula values differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarClass {
	/// Every other star, from the hottest to brown dwarfs. A scan pays little.
	Ordinary,
	/// A white dwarf, whose codes begin with `D`.
	WhiteDwarf,
	/// A neutron star, with the code `N`.
	Neutron,
	/// A black hole, with the code `H`. It is worth as much as a neutron star of the same
	/// mass.
	BlackHole,
	/// A supermassive black hole. Its coefficient is a guess of the program EDDI that nobody
	/// has confirmed.
	SupermassiveBlackHole,
}

/// The kinds of planets that the formula values differently, gas giants included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanetClass {
	/// An ammonia world. Terraforming adds nothing to its value.
	Ammonia,
	/// A world like Earth. It always counts as terraformable.
	EarthLike,
	/// A water world.
	Water,
	/// A metal rich body.
	MetalRich,
	/// A high metal content body.
	HighMetalContent,
	/// A class I gas giant.
	ClassIGasGiant,
	/// A class II gas giant.
	ClassIIGasGiant,
	/// One of the other known classes, for example rocky and icy bodies. They share the
	/// lowest value.
	Other,
}

/// The star or planet to value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Body {
	/// A star.
	Star {
		/// What kind of star it is.
		class: StarClass,
		/// The mass in masses of the Sun, as the game gives it in `StellarMass`.
		solar_masses: f64,
	},
	/// A planet or a moon.
	Planet {
		/// What kind of planet it is.
		class: PlanetClass,
		/// The mass in masses of the Earth, as the game gives it in `MassEM`.
		earth_masses: f64,
		/// Whether the game says that the body can be terraformed, or already is.
		///
		/// It adds to the value of a water world, a high metal content body, a class II
		/// gas giant and of [`PlanetClass::Other`]. For the other classes it changes
		/// nothing.
		terraformable: bool,
	},
}

/// What the formula needs to know about a body.
///
/// Fill it in by hand, or with [`from_journal_scan`](Self::from_journal_scan) or
/// [`from_spansh`](Self::from_spansh).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyValueInput {
	/// The body with its mass.
	pub body: Body,
	/// Whether somebody had already discovered the body before this commander.
	///
	/// `None` means that it is not known. The estimate then assumes that somebody had.
	pub was_discovered: Option<bool>,
	/// Whether somebody had already mapped the body before this commander.
	///
	/// `None` means that it is not known. The estimate then assumes that somebody had. For
	/// a body that is not discovered, this leaves out the bonus for the first discovery
	/// too: see [`EstimateAssumptions::pre_odyssey_bubble_rule`].
	pub was_mapped: Option<bool>,
}

/// Which multiplier the estimate for a mapped body uses.
///
/// It stands for the bonus of being the first. It follows from the flags of the
/// [`BodyValueInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingBonus {
	/// Somebody had already mapped the body, or it is not known: about 3.33.
	PreviouslyMapped,
	/// The commander is the first to map it, but not known to be the first to discover
	/// it: about 8.10.
	FirstMappedOnly,
	/// The commander is the first to discover and to map it: about 3.70.
	///
	/// The bonus for the discovery, a factor of 2.6, is multiplied on top of it.
	FirstDiscoveredAndMapped,
}

/// Which rules went into an estimate, so that a program can explain the number.
///
/// For a star, everything is false or `None`, even if the input did not say whether it
/// had been discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "Multiple formula assumptions can apply to the same estimate"
)]
pub struct EstimateAssumptions {
	/// The body counts as terraformable, and the estimate has the full addition for its
	/// class.
	///
	/// The input tells only whether a body can be terraformed, and not how well. So the
	/// estimate always has the whole addition.
	pub full_terraform_bonus: bool,
	/// The estimates include the factor of 2.6 for the first discovery.
	pub first_discovery_bonus: bool,
	/// The multiplier of both estimates for a mapped body.
	///
	/// `None` means that the body is a star, which can't be mapped.
	pub mapping_bonus: Option<MappingBonus>,
	/// The estimates for a mapped body include the bonus that came with the Odyssey
	/// expansion.
	///
	/// It is 30 percent of the value of the map, or 555 credits if that is more, before
	/// the factors for efficiency and the first discovery.
	pub odyssey_mapping_bonus: bool,
	/// The body counts as one that was known before the Odyssey expansion.
	///
	/// The rule is used if [`was_discovered`](BodyValueInput::was_discovered) is
	/// `Some(false)`, but [`was_mapped`](BodyValueInput::was_mapped) is `Some(true)` or
	/// `None`. The program EDDI takes a mapped body that nobody discovered as a sign of the
	/// *Bubble*, the inhabited space around Earth. The estimate then has neither the bonus
	/// for the first discovery nor the Odyssey bonus.
	pub pre_odyssey_bubble_rule: bool,
	/// The input did not say whether the body had been discovered, so the bonus for the
	/// first discovery is not included.
	pub assumed_previously_discovered: bool,
	/// The input did not say whether the body had been mapped, so the bonuses for the first
	/// mapping and the first discovery are not included.
	pub assumed_previously_mapped: bool,
}

/// What one body is worth in credits, by the formulas of the community.
///
/// The three numbers are totals for different ways to explore the body. They replace each
/// other and are not to be added up. They are estimates, and no promise of what the game
/// pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyValueEstimate {
	/// The value of the body if it is only scanned and not mapped.
	pub scan_credits: u64,
	/// The value of the body if it is scanned and mapped, without the bonus for
	/// efficiency.
	///
	/// `None` means that the body is a star, which can't be mapped.
	pub mapped_credits: Option<u64>,
	/// The value of the body if it is scanned and mapped efficiently.
	///
	/// The game calls it efficient if the commander used no more probes than its target
	/// for the body. The bonus is 25 percent. `None` means that the body is a star.
	pub efficient_mapped_credits: Option<u64>,
	/// Which rules went into the numbers.
	pub assumptions: EstimateAssumptions,
}

/// Estimates what a body is worth to a commander who scans or maps it.
///
/// The result is `None` if the mass is not a finite number above zero, or if the value is
/// too large for a `u64`. The [module](self) explains the formula and what it leaves out.
///
/// ```
/// use edd_exploration_scoring::body_value::{
///     Body, BodyValueInput, PlanetClass, estimate_body_value,
/// };
///
/// let water_world = BodyValueInput {
///     body: Body::Planet {
///         class: PlanetClass::Water,
///         earth_masses: 1.0,
///         terraformable: false,
///     },
///     was_discovered: Some(false),
///     was_mapped: Some(false),
/// };
/// let first = estimate_body_value(water_world).expect("the mass is valid");
/// assert_eq!(first.scan_credits, 263_952);
/// assert_eq!(first.mapped_credits, Some(1_269_480));
/// assert_eq!(first.efficient_mapped_credits, Some(1_586_850));
///
/// // Without the flags, the estimate has no bonus for being the first, and says so.
/// let unknown = BodyValueInput { was_discovered: None, was_mapped: None, ..water_world };
/// let cautious = estimate_body_value(unknown).expect("the mass is valid");
/// assert_eq!(cautious.scan_credits, 101_520);
/// assert!(cautious.assumptions.assumed_previously_discovered);
/// ```
#[must_use]
pub fn estimate_body_value(input: BodyValueInput) -> Option<BodyValueEstimate> {
	// Formula: MattG's community research and EDDI's implementation.
	// https://forums.frontier.co.uk/threads/exploration-value-formulae.232000/
	// https://github.com/EDCD/EDDI/blob/develop/DataDefinitions/Body.cs
	let mut assumptions = EstimateAssumptions {
		full_terraform_bonus: false,
		first_discovery_bonus: false,
		mapping_bonus: None,
		odyssey_mapping_bonus: false,
		pre_odyssey_bubble_rule: false,
		assumed_previously_discovered: false,
		assumed_previously_mapped: false,
	};
	match input.body {
		Body::Star {
			class,
			solar_masses,
		} => {
			let k = match class {
				StarClass::Ordinary => 1_200.0,
				StarClass::WhiteDwarf => 14_057.0,
				StarClass::BlackHole | StarClass::Neutron => 22_628.0,
				StarClass::SupermassiveBlackHole => 33.5678,
			};
			let mass = positive_mass(solar_masses)?;
			Some(BodyValueEstimate {
				scan_credits: credits(k + mass * k / 66.25)?,
				mapped_credits: None,
				efficient_mapped_credits: None,
				assumptions,
			})
		}
		Body::Planet {
			class,
			earth_masses,
			terraformable,
		} => {
			let mass = positive_mass(earth_masses)?;
			// Planet coefficients follow MattG's table as implemented in EDMC-Pioneer.
			// https://github.com/Silarn/EDMC-Pioneer/blob/main/src/pioneer/body_calc.py
			let (base_k, terraform_k) = match class {
				PlanetClass::EarthLike | PlanetClass::Water => (64_831.0, 116_295.0),
				PlanetClass::HighMetalContent | PlanetClass::ClassIIGasGiant => {
					(9_654.0, 100_677.0)
				}
				PlanetClass::Ammonia => (96_932.0, 0.0),
				PlanetClass::MetalRich => (21_790.0, 0.0),
				PlanetClass::ClassIGasGiant => (1_656.0, 0.0),
				PlanetClass::Other => (300.0, 93_328.0),
			};
			let full_terraform_bonus =
				terraform_k > 0.0 && (terraformable || class == PlanetClass::EarthLike);
			let k = if full_terraform_bonus {
				base_k + terraform_k
			} else {
				base_k
			};
			let base = k + k * 0.565_918_28 * mass.powf(0.2);
			let first_discovered = input.was_discovered == Some(false);
			let first_mapped = input.was_mapped == Some(false);
			let (mapping, multiplier) = match (first_discovered, first_mapped) {
				(true, true) => (MappingBonus::FirstDiscoveredAndMapped, 3.699_622_554),
				(false, true) => (MappingBonus::FirstMappedOnly, 8.0956),
				(_, false) => (MappingBonus::PreviouslyMapped, 3.333_333_333_3),
			};
			// EDDI uses this combination of flags as a proxy for the pre-Odyssey Bubble.
			let bubble = first_discovered && !first_mapped;
			let discovery_multiplier = if first_discovered && !bubble {
				2.6
			} else {
				1.0
			};
			let mapped = (base * multiplier).max(500.0);
			let mapped = if bubble {
				mapped
			} else {
				mapped + (0.3 * mapped).max(555.0)
			};
			assumptions.full_terraform_bonus = full_terraform_bonus;
			assumptions.first_discovery_bonus = first_discovered && !bubble;
			assumptions.mapping_bonus = Some(mapping);
			assumptions.odyssey_mapping_bonus = !bubble;
			assumptions.pre_odyssey_bubble_rule = bubble;
			assumptions.assumed_previously_discovered = input.was_discovered.is_none();
			assumptions.assumed_previously_mapped = input.was_mapped.is_none();
			Some(BodyValueEstimate {
				scan_credits: credits(base.max(500.0) * discovery_multiplier)?,
				mapped_credits: Some(credits(mapped * discovery_multiplier)?),
				efficient_mapped_credits: Some(credits(mapped * 1.25 * discovery_multiplier)?),
				assumptions,
			})
		}
	}
}

fn positive_mass(mass: f64) -> Option<f64> {
	(mass.is_finite() && mass > 0.0).then_some(mass)
}

#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "Rounded and range-checked before conversion"
)]
fn credits(value: f64) -> Option<u64> {
	let rounded = value.round_ties_even();
	(0.0..18_446_744_073_709_551_616.0)
		.contains(&rounded)
		.then_some(rounded as u64)
}

impl BodyValueInput {
	/// Reads a body from a galaxy dump of the website Spansh.
	///
	/// `body` is one entry of the `bodies` list of a system. The dump does not say
	/// whether a body had been discovered or mapped, so both flags are `None`.
	///
	/// The result is `None` if the type or the subtype is missing or not known, for
	/// example for a barycenter, or if there is no mass. The mass itself is checked by
	/// [`estimate_body_value`].
	#[must_use]
	pub fn from_spansh(body: &Value) -> Option<Self> {
		let subtype = body.get("subType")?.as_str()?;
		let body_type = match body.get("type")?.as_str()? {
			"Star" => Body::Star {
				class: spansh_star_class(subtype)?,
				solar_masses: body.get("solarMasses")?.as_f64()?,
			},
			"Planet" => Body::Planet {
				class: planet_class(subtype)?,
				earth_masses: body.get("earthMasses")?.as_f64()?,
				terraformable: terraformable(body.get("terraformingState").and_then(Value::as_str)),
			},
			_ => return None,
		};
		Some(Self {
			body: body_type,
			was_discovered: None,
			was_mapped: None,
		})
	}

	/// Reads a body from a `Scan` event of a commander's journal.
	///
	/// The flags `WasDiscovered` and `WasMapped` are copied, and stay `None` if they are
	/// missing.
	///
	/// The result is `None` if it is another event, if the class of the star or planet is
	/// missing or not known, for example for a belt cluster, or if there is no mass. The
	/// mass itself is checked by [`estimate_body_value`].
	#[must_use]
	pub fn from_journal_scan(scan: &Value) -> Option<Self> {
		if scan.get("event")?.as_str()? != "Scan" {
			return None;
		}
		let body = if let Some(star_type) = scan.get("StarType").and_then(Value::as_str) {
			Body::Star {
				class: star_class(star_type)?,
				solar_masses: scan.get("StellarMass")?.as_f64()?,
			}
		} else {
			Body::Planet {
				class: planet_class(scan.get("PlanetClass")?.as_str()?)?,
				earth_masses: scan.get("MassEM")?.as_f64()?,
				terraformable: terraformable(scan.get("TerraformState").and_then(Value::as_str)),
			}
		};
		Some(Self {
			body,
			was_discovered: scan.get("WasDiscovered").and_then(Value::as_bool),
			was_mapped: scan.get("WasMapped").and_then(Value::as_bool),
		})
	}
}

fn terraformable(state: Option<&str>) -> bool {
	state.is_some_and(|state| {
		matches!(
			state.to_ascii_lowercase().as_str(),
			"terraformable" | "terraformed" | "candidate for terraforming"
		)
	})
}

fn planet_class(name: &str) -> Option<PlanetClass> {
	Some(match name.to_ascii_lowercase().as_str() {
		"ammonia world" => PlanetClass::Ammonia,
		"earthlike body" | "earth-like world" => PlanetClass::EarthLike,
		"water world" => PlanetClass::Water,
		"metal rich body" | "metal-rich body" => PlanetClass::MetalRich,
		"high metal content body" | "high metal content world" => PlanetClass::HighMetalContent,
		"sudarsky class i gas giant" | "class i gas giant" => PlanetClass::ClassIGasGiant,
		"sudarsky class ii gas giant" | "class ii gas giant" => PlanetClass::ClassIIGasGiant,
		"rocky body"
		| "rocky ice body"
		| "rocky ice world"
		| "icy body"
		| "sudarsky class iii gas giant"
		| "class iii gas giant"
		| "sudarsky class iv gas giant"
		| "class iv gas giant"
		| "sudarsky class v gas giant"
		| "class v gas giant"
		| "gas giant with water based life"
		| "gas giant with water-based life"
		| "gas giant with ammonia based life"
		| "gas giant with ammonia-based life"
		| "helium rich gas giant"
		| "helium-rich gas giant"
		| "helium gas giant"
		| "water giant"
		| "water giant with life" => PlanetClass::Other,
		_ => return None,
	})
}

fn star_class(code: &str) -> Option<StarClass> {
	Some(match code {
		"H" => StarClass::BlackHole,
		"N" => StarClass::Neutron,
		"SuperMassiveBlackHole" => StarClass::SupermassiveBlackHole,
		"D" | "DA" | "DAB" | "DAO" | "DAZ" | "DAV" | "DB" | "DBZ" | "DBV" | "DC" | "DCV" | "DQ"
		| "DO" | "DOV" | "DX" => StarClass::WhiteDwarf,
		"O"
		| "B"
		| "A"
		| "F"
		| "G"
		| "K"
		| "M"
		| "L"
		| "T"
		| "Y"
		| "AeBe"
		| "TTS"
		| "W"
		| "WN"
		| "WNC"
		| "WC"
		| "WO"
		| "CS"
		| "C"
		| "CN"
		| "CJ"
		| "CH"
		| "CHd"
		| "MS"
		| "S"
		| "A_BlueWhiteSuperGiant"
		| "B_BlueWhiteSuperGiant"
		| "F_WhiteSuperGiant"
		| "G_WhiteSuperGiant"
		| "K_OrangeGiant"
		| "M_RedGiant"
		| "M_RedSuperGiant"
		| "RoguePlanet"
		| "Nebula"
		| "StellarRemnantNebula" => StarClass::Ordinary,
		_ => return None,
	})
}

fn spansh_star_class(subtype: &str) -> Option<StarClass> {
	match subtype {
		"Black Hole" => Some(StarClass::BlackHole),
		"Neutron Star" => Some(StarClass::Neutron),
		"Supermassive Black Hole" | "Super Massive Black Hole" => {
			Some(StarClass::SupermassiveBlackHole)
		}
		"Herbig Ae/Be Star"
		| "T Tauri Star"
		| "Wolf-Rayet Star"
		| "Wolf-Rayet N Star"
		| "Wolf-Rayet NC Star"
		| "Wolf-Rayet C Star"
		| "Wolf-Rayet O Star"
		| "MS-type Star"
		| "S-type Star"
		| "Rogue Planet"
		| "Nebula"
		| "Stellar Remnant Nebula" => Some(StarClass::Ordinary),
		_ => {
			if let Some(code) = subtype
				.strip_prefix("White Dwarf (")
				.and_then(|s| s.strip_suffix(") Star"))
			{
				return star_class(code).filter(|class| *class == StarClass::WhiteDwarf);
			}
			let label = subtype.strip_suffix(" Star")?;
			let code = match label.split_once(" (") {
				Some((code, description)) if description.ends_with(')') => code,
				_ => label,
			};
			star_class(code).filter(|class| *class == StarClass::Ordinary)
		}
	}
}
