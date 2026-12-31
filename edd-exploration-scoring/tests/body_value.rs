//! The estimated credits for scanning and mapping a body.

use edd_exploration_scoring::body_value::{BodyValueInput, MappingBonus, estimate_body_value};
use serde_json::json;

#[test]
fn stars_use_solar_mass_and_have_no_mapping_estimates() {
	for (journal, spansh, expected) in [
		("G", "G (White-Yellow) Star", 1_218),
		("M_RedSuperGiant", "M (Red super giant) Star", 1_218),
		("AeBe", "Herbig Ae/Be Star", 1_218),
		("CHd", "CHd Star", 1_218),
		("DA", "White Dwarf (DA) Star", 14_269),
		("DCV", "White Dwarf (DCV) Star", 14_269),
		("N", "Neutron Star", 22_970),
		("H", "Black Hole", 22_970),
		("SuperMassiveBlackHole", "Supermassive Black Hole", 34),
	] {
		let scan = json!({"event": "Scan", "StarType": journal, "StellarMass": 1,
			"WasDiscovered": false, "WasMapped": false});
		let body = json!({"type": "Star", "subType": spansh, "solarMasses": 1});
		for input in [
			BodyValueInput::from_journal_scan(&scan),
			BodyValueInput::from_spansh(&body),
		] {
			let estimate = estimate_body_value(input.unwrap()).unwrap();
			assert_eq!(estimate.scan_credits, expected, "{journal}");
			assert_eq!(estimate.mapped_credits, None);
			assert_eq!(estimate.efficient_mapped_credits, None);
			assert!(!estimate.assumptions.first_discovery_bonus);
		}
	}
}

#[test]
fn planet_coefficients_and_terraform_addends() {
	for (journal, spansh, ordinary, terraformed) in [
		("Ammonia world", "Ammonia world", 151_788, 151_788),
		("Earthlike body", "Earth-like world", 283_629, 283_629),
		("Water world", "Water world", 101_520, 283_629),
		("Metal rich body", "Metal-rich body", 34_121, 34_121),
		(
			"High metal content body",
			"High metal content world",
			15_117,
			172_769,
		),
		(
			"Sudarsky class I gas giant",
			"Class I gas giant",
			2_593,
			2_593,
		),
		(
			"Sudarsky class II gas giant",
			"Class II gas giant",
			15_117,
			172_769,
		),
		("Rocky ice body", "Rocky Ice world", 500, 146_614),
		("Icy body", "Icy body", 500, 146_614),
		("Rocky body", "Rocky body", 500, 146_614),
		(
			"Sudarsky class III gas giant",
			"Class III gas giant",
			500,
			146_614,
		),
		(
			"Sudarsky class IV gas giant",
			"Class IV gas giant",
			500,
			146_614,
		),
		(
			"Sudarsky class V gas giant",
			"Class V gas giant",
			500,
			146_614,
		),
		(
			"Gas giant with water based life",
			"Gas giant with water-based life",
			500,
			146_614,
		),
		(
			"Gas giant with ammonia based life",
			"Gas giant with ammonia-based life",
			500,
			146_614,
		),
		(
			"Helium rich gas giant",
			"Helium-rich gas giant",
			500,
			146_614,
		),
		("Helium gas giant", "Helium gas giant", 500, 146_614),
		("Water giant", "Water giant", 500, 146_614),
		(
			"Water giant with life",
			"Water giant with life",
			500,
			146_614,
		),
	] {
		for (state, expected) in [
			("", ordinary),
			("Terraformable", terraformed),
			("Terraformed", terraformed),
		] {
			let scan = json!({"event": "Scan", "PlanetClass": journal, "MassEM": 1,
				"TerraformState": state, "WasDiscovered": true, "WasMapped": true});
			let body = json!({"type": "Planet", "subType": spansh, "earthMasses": 1,
				"terraformingState": state});
			for input in [
				BodyValueInput::from_journal_scan(&scan),
				BodyValueInput::from_spansh(&body),
			] {
				let estimate = estimate_body_value(input.unwrap()).unwrap();
				assert_eq!(estimate.scan_credits, expected, "{journal}, {state}");
				assert_eq!(
					estimate.assumptions.full_terraform_bonus,
					journal == "Earthlike body" || expected > ordinary,
					"{journal}, {state}"
				);
			}
		}
	}
}

#[test]
fn earth_like_matches_terraformable_water_at_equal_mass() {
	let estimate = |subtype, state| {
		let body = json!({"type": "Planet", "subType": subtype, "earthMasses": 1,
			"terraformingState": state});
		estimate_body_value(BodyValueInput::from_spansh(&body).unwrap()).unwrap()
	};
	let ordinary_water = estimate("Water world", "Not terraformable");
	let terraformable_water = estimate("Water world", "Terraformable");
	assert!(terraformable_water.scan_credits > ordinary_water.scan_credits);
	assert!(terraformable_water.mapped_credits.unwrap() > ordinary_water.mapped_credits.unwrap());
	assert!(
		terraformable_water.efficient_mapped_credits.unwrap()
			> ordinary_water.efficient_mapped_credits.unwrap()
	);
	for state in ["Not terraformable", "Terraformable", "Terraformed"] {
		assert_eq!(estimate("Earth-like world", state), terraformable_water);
	}
}

#[test]
fn mapping_and_discovery_scenarios() {
	use MappingBonus::{FirstDiscoveredAndMapped, FirstMappedOnly, PreviouslyMapped};
	for (discovered, mapped, bonus, bubble, scan, dss, efficient) in [
		(
			Some(true),
			Some(true),
			PreviouslyMapped,
			false,
			101_520,
			439_920,
			549_900,
		),
		(
			Some(true),
			Some(false),
			FirstMappedOnly,
			false,
			101_520,
			1_068_425,
			1_335_532,
		),
		(
			Some(false),
			Some(false),
			FirstDiscoveredAndMapped,
			false,
			263_952,
			1_269_480,
			1_586_850,
		),
		(
			Some(false),
			Some(true),
			PreviouslyMapped,
			true,
			101_520,
			338_400,
			423_000,
		),
		(
			None,
			None,
			PreviouslyMapped,
			false,
			101_520,
			439_920,
			549_900,
		),
		(
			Some(false),
			None,
			PreviouslyMapped,
			true,
			101_520,
			338_400,
			423_000,
		),
		(
			None,
			Some(false),
			FirstMappedOnly,
			false,
			101_520,
			1_068_425,
			1_335_532,
		),
	] {
		let entry = json!({"event": "Scan", "PlanetClass": "Water world", "MassEM": 1,
			"WasDiscovered": discovered, "WasMapped": mapped});
		let input = BodyValueInput::from_journal_scan(&entry).unwrap();
		let estimate = estimate_body_value(input).unwrap();
		assert_eq!(
			(
				estimate.scan_credits,
				estimate.mapped_credits,
				estimate.efficient_mapped_credits
			),
			(scan, Some(dss), Some(efficient))
		);
		assert_eq!(estimate.assumptions.mapping_bonus, Some(bonus));
		assert_eq!(estimate.assumptions.pre_odyssey_bubble_rule, bubble);
		assert_eq!(estimate.assumptions.odyssey_mapping_bonus, !bubble);
		assert_eq!(
			estimate.assumptions.first_discovery_bonus,
			bonus == FirstDiscoveredAndMapped
		);
		assert_eq!(
			estimate.assumptions.assumed_previously_discovered,
			discovered.is_none()
		);
		assert_eq!(
			estimate.assumptions.assumed_previously_mapped,
			mapped.is_none()
		);
	}
}

#[test]
fn cheap_planet_uses_scan_floor_and_minimum_odyssey_bonus() {
	let body = json!({"type": "Planet", "subType": "Icy body", "earthMasses": 0.01});
	let estimate = estimate_body_value(BodyValueInput::from_spansh(&body).unwrap()).unwrap();
	assert_eq!(estimate.scan_credits, 500);
	assert_eq!(estimate.mapped_credits, Some(1_780));
	assert_eq!(estimate.efficient_mapped_credits, Some(2_225));
}

#[test]
fn incomplete_or_invalid_bodies_are_unknown() {
	for record in [
		json!({"event": "Scan", "StellarMass": 1}),
		json!({"event": "Scan", "StarType": "N", "MassEM": 1}),
		json!({"event": "Scan", "PlanetClass": "", "MassEM": 1}),
		json!({"event": "Scan", "PlanetClass": "Rocky body", "StellarMass": 1}),
		json!({"event": "ScanBaryCentre", "PlanetClass": "Rocky body", "MassEM": 1}),
		json!({"event": "Scan", "PlanetClass": "Rocky body", "MassEM": -1}),
	] {
		assert!(
			BodyValueInput::from_journal_scan(&record)
				.and_then(estimate_body_value)
				.is_none()
		);
	}
	for record in [
		json!({"type": "Barycentre", "subType": "Rocky body", "earthMasses": 1}),
		json!({"type": "Star", "subType": "Unknown Star", "solarMasses": 1}),
		json!({"type": "Planet", "subType": "Icy body"}),
		json!({"type": "Planet", "subType": "Icy body", "earthMasses": 0}),
	] {
		assert!(
			BodyValueInput::from_spansh(&record)
				.and_then(estimate_body_value)
				.is_none()
		);
	}
}

#[test]
fn published_scan_estimates() {
	// Displayed masses and estimates from HIP 111442 8 and 9:
	// https://www.edsm.net/en/system/bodies/id/206334/name/HIP%2B111442
	for (mass, expected) in [(2.0745, 15_976), (1.4617, 15_548)] {
		let body = json!({"type": "Planet", "subType": "High metal content world",
			"earthMasses": mass, "terraformingState": "Not terraformable"});
		let estimate = estimate_body_value(BodyValueInput::from_spansh(&body).unwrap()).unwrap();
		assert_eq!(estimate.scan_credits, expected);
	}
}
