//! Community-formula estimates for individual Universal Cartographics scans.

use serde_json::Value;

/// Bump when formula results or source mappings change.
pub const FORMULA_REVISION: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarClass {
	Ordinary,
	WhiteDwarf,
	Neutron,
	BlackHole,
	SupermassiveBlackHole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanetClass {
	Ammonia,
	EarthLike,
	Water,
	MetalRich,
	HighMetalContent,
	ClassIGasGiant,
	ClassIIGasGiant,
	/// Recognized low-value classes sharing the default coefficient.
	Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Body {
	Star {
		class: StarClass,
		solar_masses: f64,
	},
	Planet {
		class: PlanetClass,
		earth_masses: f64,
		terraformable: bool,
	},
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyValueInput {
	pub body: Body,
	/// Flags describe prior discovery and mapping by any commander.
	pub was_discovered: Option<bool>,
	pub was_mapped: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingBonus {
	PreviouslyMapped,
	FirstMappedOnly,
	FirstDiscoveredAndMapped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "Multiple formula assumptions can apply to the same estimate"
)]
pub struct EstimateAssumptions {
	/// The estimate includes the full terraforming component for this class.
	pub full_terraform_bonus: bool,
	pub first_discovery_bonus: bool,
	/// Applies to both mapped estimates.
	pub mapping_bonus: Option<MappingBonus>,
	pub odyssey_mapping_bonus: bool,
	pub pre_odyssey_bubble_rule: bool,
	pub assumed_previously_discovered: bool,
	pub assumed_previously_mapped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyValueEstimate {
	pub scan_credits: u64,
	pub mapped_credits: Option<u64>,
	/// Includes the 1.25 efficiency multiplier. Stars have no mapping estimates.
	pub efficient_mapped_credits: Option<u64>,
	pub assumptions: EstimateAssumptions,
}

/// Estimates total per-body credits for each observation scenario.
/// Returns unknown for invalid mass or a result outside the credit range.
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
	/// Maps a Spansh dump body. Discovery and mapping history are unknown.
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

	/// Maps a raw journal Scan, preserving absent discovery and mapping flags.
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
