//! Which bodies are worth a visit, and when an alert is raised or withdrawn.

use edd_exploration_scoring::{Action, BodyEvidence, Category, ScoringState, Tier, assess};
use serde_json::{Value, json};

fn scan() -> Value {
	json!({"event":"Scan", "SystemAddress":42, "BodyID":15, "BodyName":"Synthetic A 5 a", "timestamp":"2026-10-31T01:00:00Z", "PlanetClass":"Rocky body", "TerraformState":"", "Landable":true, "WasMapped":true, "WasDiscovered":true, "WasFootfalled":false, "MassEM":0.009_926, "AtmosphereType":"Ammonia", "SurfaceTemperature":169.944_046, "SurfaceGravity":1.803_567, "Composition":{"Ice":0,"Rock":0.860_616,"Metal":0.139_384}, "Materials":[{"Name":"yttrium","Percent":1.149_013}]})
}
fn signals(count: u64) -> Value {
	json!({"event":"FSSBodySignals", "SystemAddress":42, "BodyID":15, "timestamp":"2026-10-31T01:00:01Z", "Signals":[{"Type":"$SAA_SignalType_Biological;","Count":count},{"Type":"$PlanetaryMiningLocation_Name;","Count":9}]})
}

#[test]
fn rocky_ammonia_moon_is_biology_priority_not_a_cartographic_jackpot() {
	for reverse in [false, true] {
		let mut state = ScoringState::default();
		let events = if reverse {
			[signals(6), scan()]
		} else {
			[scan(), signals(6)]
		};
		state.observe(&events[0]);
		let observation = state.observe(&events[1]).unwrap();
		assert_eq!(observation.assessment.cartography.score, Some(5));
		assert_eq!(observation.assessment.biology.score, Some(80));
		assert_eq!(observation.assessment.materials.score, Some(40));
		assert_eq!(observation.assessment.priority, Some(80));
		assert_eq!(observation.assessment.biology.tier, Tier::High);
		assert!(
			observation
				.assessment
				.biology
				.known_species_base_credits
				.is_none()
		);
		assert_eq!(observation.alerts.len(), 1);
		assert_eq!(observation.alerts[0].category, Category::Biology);
		assert_eq!(observation.alerts[0].action, Action::Map);
		assert_eq!(observation.required_times.len(), 2);
		assert!(!observation.alerts[0].text.contains("payout"));
	}
}

#[test]
fn valuable_classes_and_terraformability_drive_cartography_not_composition() {
	for class in ["Earthlike body", "Water world", "Ammonia world"] {
		let e = BodyEvidence {
			planet_class: Some(class.into()),
			..Default::default()
		};
		assert!(assess(&e).cartography.score.unwrap() >= 70);
		assert_eq!(assess(&e).alerts(&e)[0].category, Category::Cartography);
	}
	let mut e = BodyEvidence {
		planet_class: Some("High metal content body".into()),
		..Default::default()
	};
	assert!(assess(&e).alerts(&e).is_empty());
	e.terraform_state = Some("Terraformable".into());
	assert_eq!(assess(&e).cartography.score, Some(85));
	e.was_mapped = Some(false);
	assert_eq!(assess(&e).cartography.score, Some(90));
	e.composition = Some([("Metal".into(), 1.0)].into());
	e.materials = Some([("polonium".into(), 2.0)].into());
	e.mining_locations = Some(10000);
	assert_eq!(assess(&e).cartography.score, Some(90));
	e.mapped_by_commander = true;
	assert_eq!(assess(&e).cartography.action, Action::None);
	assert!(assess(&e).alerts(&e).is_empty());
}

#[test]
fn unknowns_are_not_zero_and_unlandable_biology_never_requests_a_landing() {
	let mut e = BodyEvidence::default();
	assert_eq!(assess(&e).biology.score, None);
	assert_eq!(assess(&e).cartography.tier, Tier::Unknown);
	assert_eq!(assess(&e).priority, None);
	e.biological_signals = Some(u64::MAX);
	assert!(assess(&e).alerts(&e).is_empty());
	e.landable = Some(false);
	assert_eq!(assess(&e).biology.action, Action::None);
	assert_eq!(assess(&e).biology.score, Some(0));
	e.landable = Some(true);
	e.biological_signals = Some(0);
	assert!(assess(&e).alerts(&e).is_empty());
}

#[test]
fn genus_never_confirms_a_species_or_its_price_and_footfall_is_not_a_multiplier() {
	let mut e = BodyEvidence {
		landable: Some(true),
		biological_signals: Some(6),
		genera: vec!["$Codex_Ent_Stratum_Genus_Name;".into()],
		..Default::default()
	};
	let before = assess(&e);
	assert_eq!(before.biology.known_species_base_credits, None);
	e.was_footfalled = Some(false);
	assert_eq!(assess(&e).biology.score, before.biology.score);
	e.species
		.insert("$Codex_Ent_Stratum_07_Name;".into(), false);
	assert_eq!(
		assess(&e).biology.known_species_base_credits,
		Some(19_010_800)
	);
	assert_eq!(assess(&e).biology.action, Action::FinishSampling);
	assert!(assess(&e).alerts(&e)[0].text.contains("19.0 million base"));
	e.species.insert("$Codex_Ent_Stratum_07_Name;".into(), true);
	e.biological_signals = Some(1);
	assert_eq!(assess(&e).biology.action, Action::None);
	assert!(assess(&e).alerts(&e).is_empty());
}

#[test]
fn acknowledgements_deduplicate_and_mapping_changes_the_action_then_retracts_old_key() {
	let mut state = ScoringState::default();
	state.observe(&scan());
	let first = state.observe(&signals(6)).unwrap();
	assert!(state.eligible_keys().contains(&first.eligibility_key));
	state.acknowledge(15, &first.alerts);
	assert!(state.observe(&signals(6)).unwrap().alerts.is_empty());
	let next = state.observe(&json!({"event":"SAAScanComplete","SystemAddress":42,"BodyID":15,"timestamp":"2026-10-31T01:00:02Z"})).unwrap();
	assert!(!state.eligible_keys().contains(&first.eligibility_key));
	assert_eq!(next.alerts[0].action, Action::Sample);
	state.acknowledge(15, &next.alerts);
	let repeat = state.observe(&scan()).unwrap();
	assert!(repeat.alerts.is_empty());
	assert_eq!(repeat.assessment.cartography.action, Action::None);
	state.observe(&json!({"event":"FSDJump","SystemAddress":43}));
	assert_eq!(state.eligible_keys(), [] as [String; 0]);
	assert!(state.evidence(15).is_none());
}

#[test]
fn malformed_and_duplicate_fields_do_not_create_confident_value() {
	let mut state = ScoringState::default();
	let mut event = scan();
	event["Materials"] = json!([{"Name":"polonium","Percent":101}]);
	event["Composition"]["Metal"] = json!(-1);
	event["Landable"] = json!("true");
	state.observe(&event);
	let observation = state.observe(&signals(6)).unwrap();
	assert!(observation.alerts.is_empty());
	assert_eq!(observation.assessment.materials.score, None);
	assert!(state.evidence(15).unwrap().composition.is_none());
	let mut event = signals(6);
	event["Signals"] = json!([{"Type":"$SAA_SignalType_Biological;","Count":6},{"Type":"$SAA_SignalType_Biological;","Count":6}]);
	assert_eq!(
		state.observe(&event).unwrap().assessment.biology.score,
		None
	);
}

#[test]
fn unrelated_signals_do_not_refresh_the_biology_evidence_time() {
	let mut state = ScoringState::default();
	state.observe(&scan());
	state.observe(&signals(6));
	let observation = state.observe(&json!({"event":"SAASignalsFound","SystemAddress":42,"BodyID":15,"timestamp":"2026-11-01T01:00:00Z","Signals":[{"Type":"$PlanetaryMiningLocation_Name;","Count":20}]})).unwrap();
	assert_eq!(
		observation.required_times[1].as_deref(),
		Some("2026-10-31T01:00:01Z")
	);
}

#[test]
fn organic_analysis_is_monotonic_and_does_not_reopen_completed_samples() {
	let mut state = ScoringState::default();
	state.observe(&scan());
	state.observe(&signals(1));
	let mut event = json!({"event":"ScanOrganic","SystemAddress":42,"Body":15,"Species":"$Codex_Ent_Fonticulus_05_Name;","ScanType":"Log","timestamp":"2026-10-31T01:00:02Z"});
	let observation = state.observe(&event).unwrap();
	assert_eq!(
		observation.assessment.biology.known_species_base_credits,
		Some(20_000_000)
	);
	event["ScanType"] = json!("Analyse");
	assert_eq!(
		state.observe(&event).unwrap().assessment.biology.action,
		Action::None
	);
	event["ScanType"] = json!("Log");
	assert_eq!(
		state.observe(&event).unwrap().assessment.biology.action,
		Action::None
	);
}

#[test]
fn material_objectives_require_observed_material_not_just_mining_locations() {
	let mut state = ScoringState::default();
	state.set_material_target(Some("yttrium"));
	let found = state.observe(&scan()).unwrap();
	assert_eq!(found.assessment.materials.score, Some(75));
	assert_eq!(found.alerts[0].category, Category::Materials);
	assert!(found.alerts[0].text.contains("yttrium"));
	state.set_material_target(Some("platinum"));
	let not_found = state.observe(&signals(0)).unwrap();
	assert!(not_found.alerts.is_empty());
	assert_ne!(not_found.assessment.materials.tier, Tier::High);
	assert!(not_found.assessment.materials.target_material.is_none());
}

#[test]
fn returning_to_a_previous_action_does_not_repeat_the_same_biology_alert() {
	let mut state = ScoringState::default();
	state.observe(&scan());
	state.observe(&signals(6));
	let mapped = state
		.observe(&json!({"event":"SAAScanComplete","SystemAddress":42,"BodyID":15}))
		.unwrap();
	state.acknowledge(15, &mapped.alerts);
	let mut event = json!({"event":"ScanOrganic","SystemAddress":42,"Body":15,"Species":"$Codex_Ent_Stratum_07_Name;","ScanType":"Log"});
	let identified = state.observe(&event).unwrap();
	state.acknowledge(15, &identified.alerts);
	event["ScanType"] = json!("Analyse");
	assert!(state.observe(&event).unwrap().alerts.is_empty());
}

#[test]
fn body_storage_is_bounded_and_system_scoped() {
	let mut state = ScoringState::default();
	for id in 0..129 {
		let mut event = scan();
		event["BodyID"] = json!(id);
		assert_eq!(state.observe(&event).is_some(), id < 128);
	}
	state.clear();
	assert!(state.observe(&scan()).is_some());
}
