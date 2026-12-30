//! Synthetic fixtures: never commit private commander journal payloads.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use edd_commander_state::{
	Checkpoint, Disposition, EXPANDED_PARSER_VERSION, MATERIAL_NEUTRAL_PARSER_VERSION,
	MATERIAL_SPEND_PARSER_VERSION,
	MaterialCategory::{Encoded, Manufactured, Raw},
	MaterialEventKind,
};
use edd_journal_archive::StoredRecord;
use serde_json::{Value, json};

fn state(version: u32) -> Checkpoint {
	let mut p = Checkpoint::new(version);
	apply(
		&mut p,
		json!({"event":"Materials", "Raw":[{"Name":"iron","Count":20}],
        "Manufactured":[{"Name":"chemicalprocessors","Count":8}],
        "Encoded":[{"Name":"legacyfirmware","Count":5}]}),
	);
	p
}
fn apply(p: &mut Checkpoint, mut value: Value) -> Disposition {
	let sequence = p.processed_through() + 1;
	value["timestamp"] = json!("2026-01-01T00:00:00Z");
	let stored: StoredRecord = serde_json::from_value(json!({"record":{
        "sequence":sequence,"file_id":"synthetic","byte_offset":sequence*100,
        "raw_line":format!("{value}\n"),"event_id":"0".repeat(64)},"received_at_unix":100+sequence})).unwrap();
	p.advance(Some(&value), &stored)
}
#[test]
fn consumption_and_rewards_update_counts_and_category_provenance() {
	let mut p = state(EXPANDED_PARSER_VERSION);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"EngineerCraft","Ingredients":[
        {"Name":"LEGACYFIRMWARE","Count":2},{"Name":"chemicalprocessors","Count":3}]})
		),
		Disposition::InventoryConsumption
	);
	apply(
		&mut p,
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":10}]}),
	);
	apply(
		&mut p,
		json!({"event":"MissionCompleted","MaterialsReward":[
        {"Name":"polonium","Category":"Raw","Count":4}]}),
	);
	assert_eq!(p.materials().count(Raw, "iron"), Some(10));
	assert_eq!(p.materials().count(Raw, "polonium"), Some(4));
	assert_eq!(
		p.materials().count(Manufactured, "chemicalprocessors"),
		Some(5)
	);
	assert_eq!(p.materials().count(Encoded, "legacyfirmware"), Some(3));
	assert!(p.materials().completeness().values().all(|v| *v));
	assert_eq!(
		p.materials().evidence(Raw).unwrap().event_kind,
		MaterialEventKind::MissionCompleted
	);
	assert_eq!(
		p.materials().evidence(Encoded).unwrap().event_kind,
		MaterialEventKind::EngineerCraft
	);
	assert_eq!(p.materials().evidence(Encoded).unwrap().sequence, 2);
	let before = p.materials().clone();
	apply(&mut p, json!({"event":"MissionCompleted"}));
	assert_eq!(p.materials(), &before);
}
#[test]
fn neutral_events_preserve_counts_completeness_and_observation_times() {
	let mut p = state(3);
	let before = serde_json::to_value(&p).unwrap();
	for event in [
		"FSSSignalDiscovered",
		"Music",
		"ShipTargeted",
		"ReceiveText",
		"ShipLocker",
		"Backpack",
		"Cargo",
		"MiningRefined",
		"Loadout",
		"MaterialDiscovered",
		"EngineerProgress",
		"ProspectedAsteroid",
		"DataScanned",
		"Died",
	] {
		assert_eq!(
			apply(&mut p, json!({"event":event})),
			Disposition::IgnoredKnownEvent
		);
	}
	let after = serde_json::to_value(&p).unwrap();
	for field in [
		"material_inventory",
		"inventory_complete",
		"inventory_evidence",
		"inventory_observed_at",
	] {
		assert_eq!(before[field], after[field], "{field}");
	}
	assert_eq!(p.progress().unknown_events(), 0);
	apply(&mut p, json!({"event":"FutureMaterialMechanic"}));
	assert_eq!(p.progress().unknown_events(), 1);
	assert!(p.materials().completeness().values().all(|v| !*v));
}
#[test]
fn parser_four_preserves_inventory_after_data_sales_and_other_neutral_events() {
	for event in [
		json!({"event":"ClearImpound","ShipID":7}),
		json!({"event":"RefuelPartial","Cost":53,"Amount":1.5}),
		json!({"event":"Screenshot","Filename":"synthetic.bmp","Width":800,"Height":600}),
		json!({"event":"SellExplorationData","Systems":["Synthetic"],"TotalEarnings":900}),
		json!({"event":"SellOrganicData","MarketID":1,"BioData":[{"Value":300,"Bonus":0}]}),
		json!({"event":"CarrierJumpCancelled","CarrierID":1}),
		json!({"event":"CarrierJumpRequest","CarrierID":1,"SystemName":"Synthetic","SystemID":2}),
		json!({"event":"Continued","Part":2}),
		json!({"event":"CrewFire","Name":"Synthetic","CrewID":1}),
		json!({"event":"CrewHire","Name":"Synthetic","CrewID":1,"Cost":10}),
		json!({"event":"DockingCancelled","MarketID":1}),
		json!({"event":"DockingTimeout","MarketID":1}),
		json!({"event":"Interdicted","Submitted":true,"IsPlayer":false}),
		json!({"event":"MassModuleStore","MarketID":1,"Items":[{"Slot":"Slot01","Name":"synthetic"}]}),
		json!({"event":"ModuleSellRemote","StorageSlot":1,"SellItem":"synthetic","SellPrice":10}),
		json!({"event":"RepairDrone","HullRepaired":1.0}),
		json!({"event":"SRVDestroyed","ID":1,"SRVType":"synthetic"}),
		json!({"event":"SellShipOnRebuy","ShipType":"synthetic","SellShipId":1,"ShipPrice":10}),
		json!({"event":"ShipyardBuy","MarketID":1,"ShipType":"synthetic","ShipPrice":10}),
		json!({"event":"ShipyardNew","ShipType":"synthetic","NewShipID":2}),
		json!({"event":"WingAdd","Name":"Synthetic"}),
		json!({"event":"WingInvite","Name":"Synthetic"}),
		json!({"event":"WingJoin","Others":["Synthetic"]}),
		json!({"event":"WingLeave"}),
	] {
		let mut legacy = state(EXPANDED_PARSER_VERSION);
		assert_eq!(
			apply(&mut legacy, event.clone()),
			Disposition::UnsupportedEvent
		);
		assert_eq!(legacy.progress().unknown_events(), 1);
		assert!(legacy.materials().completeness().values().all(|v| !*v));

		let mut current = state(MATERIAL_NEUTRAL_PARSER_VERSION);
		let mut expected = serde_json::to_value(&current).unwrap();
		expected["processed_through"] = json!(2);
		assert_eq!(apply(&mut current, event), Disposition::IgnoredKnownEvent);
		assert!(current.materials().completeness().values().all(|v| *v));
		assert_eq!(serde_json::to_value(&current).unwrap(), expected);
	}
}

#[test]
fn parser_four_does_not_assume_microresource_trades_or_material_spending_are_neutral() {
	for event in [
		"BuyMicroResources",
		"SellMicroResources",
		"TradeMicroResources",
		"TechnologyBroker",
		"EngineerContribution",
		"ScientificResearch",
	] {
		let mut p = state(MATERIAL_NEUTRAL_PARSER_VERSION);
		assert_eq!(
			apply(
				&mut p,
				json!({"event":event,"MicroResources":[{"Category":"Raw","Name":"iron","Count":2}]})
			),
			Disposition::UnsupportedEvent
		);
		assert!(p.materials().completeness().values().all(|v| !*v));
	}
}

#[test]
fn legacy_versions_keep_their_original_unsupported_semantics() {
	for version in [1, 2] {
		for event in ["Music", "EngineerCraft", "Synthesis", "MissionCompleted"] {
			let mut p = state(version);
			assert_eq!(
				apply(&mut p, json!({"event":event})),
				Disposition::UnsupportedEvent
			);
			assert_eq!(p.progress().unknown_events(), 1);
			assert!(p.materials().completeness().values().all(|v| !*v));
		}
	}
}
#[test]
fn malformed_or_unresolved_transactions_never_partially_apply() {
	for transaction in [
		json!({"event":"EngineerCraft"}),
		json!({"event":"Synthesis","Materials":false}),
		json!({"event":"MissionCompleted","MaterialsReward":null}),
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":1},{"Name":"future","Count":2}]}),
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":1},{"Name":"iron","Count":2}]}),
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":-1}]}),
		json!({"event":"MissionCompleted","MaterialsReward":[{"Name":"iron","Category":"Other","Count":1}]}),
	] {
		let mut p = state(3);
		let before = p.materials().counts().clone();
		assert_eq!(
			apply(&mut p, transaction),
			Disposition::InvalidInventoryTransaction
		);
		assert_eq!(p.materials().counts(), &before);
		assert!(p.materials().completeness().values().all(|v| !*v));
		assert_eq!(p.progress().unknown_events(), 0);
	}
	let mut p = state(3);
	apply(
		&mut p,
		json!({"event":"MaterialCollected","Category":"Encoded","Name":"iron","Count":2}),
	);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":1}]})
		),
		Disposition::InvalidInventoryTransaction
	);
}
#[test]
fn out_of_range_consumption_is_scoped_and_deltas_cannot_establish_completeness() {
	let mut p = state(3);
	apply(
		&mut p,
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":21}]}),
	);
	assert_eq!(p.materials().count(Raw, "iron"), Some(20));
	assert_eq!(p.materials().is_complete(Raw), Some(false));
	assert_eq!(p.materials().is_complete(Encoded), Some(true));
	assert!(
		p.progress()
			.warnings()
			.iter()
			.any(|w| w == "INVENTORY_DELTA_OUT_OF_RANGE")
	);
	let mut p = Checkpoint::new(3);
	apply(
		&mut p,
		json!({"event":"MissionCompleted","MaterialsReward":[{"Name":"iron","Category":"Raw","Count":1}]}),
	);
	assert_eq!(p.materials().is_complete(Raw), Some(false));
}

#[test]
fn expanded_checkpoint_retains_new_evidence_and_inherits_corrected_validation() {
	use edd_commander_state::CheckpointBounds;
	use sha2::{Digest, Sha256};
	let mut p = state(3);
	apply(
		&mut p,
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":1}]}),
	);
	let bounds = CheckpointBounds {
		max_bytes: 65536,
		max_material_items_per_category: 128,
		max_material_name_bytes: 256,
		max_exploration_systems: 32,
		max_exploration_bodies_per_system: 32,
		max_warning_codes: 32,
	};
	let bytes = p.encode(&bounds).unwrap();
	let decoded =
		Checkpoint::decode(&bytes, &format!("{:x}", Sha256::digest(&bytes)), &bounds).unwrap();
	assert_eq!(
		serde_json::to_value(&p).unwrap(),
		serde_json::to_value(decoded).unwrap()
	);
	apply(&mut p, json!({"event":"Materials","Raw":false}));
	assert_eq!(p.materials().is_complete(Raw), Some(false));
	assert_eq!(p.materials().is_complete(Encoded), Some(true));
	apply(
		&mut p,
		json!({"event":"MissionCompleted","MaterialsReward":[{"Name":"legacyfirmware","Category":"Encoded","Count":u64::MAX}]}),
	);
	assert_eq!(p.materials().is_complete(Encoded), Some(false));
	assert_eq!(p.materials().count(Encoded, "legacyfirmware"), Some(5));
}

/// Field layouts from the EDCD journal documentation, with synthetic values.
fn contribution(kind: &str, quantity: &Value) -> Value {
	let mut event = json!({"event":"EngineerContribution","Engineer":"Synthetic",
		"EngineerID":300_000,"Type":kind,"Quantity":quantity,"TotalQuantity":10});
	match kind {
		"Materials" => event["Material"] = json!("iron"),
		"Commodity" => event["Commodity"] = json!("legacyfirmware"),
		"Bond" | "Bounty" => event["Faction"] = json!("Synthetic"),
		_ => {}
	}
	event
}

#[test]
fn parser_five_applies_material_spending_and_keeps_inventory_complete() {
	let mut p = state(MATERIAL_SPEND_PARSER_VERSION);
	assert_eq!(
		apply(&mut p, contribution("Materials", &json!(3))),
		Disposition::InventoryConsumption
	);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"ScientificResearch","MarketID":7,"Name":"legacyfirmware",
				"Category":"Encoded","Count":2})
		),
		Disposition::InventoryConsumption
	);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"TechnologyBroker","BrokerType":"Human","MarketID":7,
				"ItemsUnlocked":[{"Name":"synthetic_module"}],
				"Commodities":[{"Name":"iron","Count":6}],
				"Materials":[{"Name":"iron","Count":4,"Category":"Raw"},
					{"Name":"chemicalprocessors","Count":5,"Category":"Manufactured"}]})
		),
		Disposition::InventoryConsumption
	);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"BuyMicroResources","TotalCount":3,"Price":30,"MarketID":7,
				"MicroResources":[{"Name":"healthpack","Category":"Consumable","Count":2},
					{"Name":"circuitboard","Category":"Component","Count":1}]})
		),
		Disposition::IgnoredKnownEvent
	);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"BuyMicroResources","Name":"healthpack","Category":"Consumable",
				"Count":4,"Price":2000,"MarketID":7})
		),
		Disposition::IgnoredKnownEvent
	);
	assert_eq!(
		apply(
			&mut p,
			json!({"event":"CrimeBountyPayoff","WasGlobalPayoff":0,"MaxTierPaidOff":1,
				"Jurisdictions":[{"Type":"Faction","Name":"Synthetic","FactionID":1,
					"CrimeTier":1,"Bounty":0,"Fine":10}]})
		),
		Disposition::IgnoredKnownEvent
	);
	assert_eq!(p.materials().count(Raw, "iron"), Some(13));
	assert_eq!(
		p.materials().count(Manufactured, "chemicalprocessors"),
		Some(3)
	);
	assert_eq!(p.materials().count(Encoded, "legacyfirmware"), Some(3));
	assert!(p.materials().completeness().values().all(|v| *v));
	assert_eq!(p.progress().unknown_events(), 0);
	assert_eq!(p.progress().warnings(), Vec::<String>::new());
	assert_eq!(
		p.materials().evidence(Raw).unwrap().event_kind,
		MaterialEventKind::TechnologyBroker
	);
	assert_eq!(
		p.materials().evidence(Encoded).unwrap().event_kind,
		MaterialEventKind::ScientificResearch
	);
	let mut p = state(MATERIAL_SPEND_PARSER_VERSION);
	apply(&mut p, contribution("Materials", &json!(1)));
	assert_eq!(
		p.materials().evidence(Raw).unwrap().event_kind,
		MaterialEventKind::EngineerContribution
	);
}

#[test]
fn contributions_of_credits_or_commodities_change_no_material() {
	for kind in ["Commodity", "Credits", "Bond", "Bounty"] {
		let mut p = state(MATERIAL_SPEND_PARSER_VERSION);
		let mut expected = serde_json::to_value(&p).unwrap();
		expected["processed_through"] = json!(2);
		assert_eq!(
			apply(&mut p, contribution(kind, &json!(5))),
			Disposition::IgnoredKnownEvent,
			"{kind}"
		);
		assert_eq!(serde_json::to_value(&p).unwrap(), expected, "{kind}");
	}
	// Broker commodities are cargo, even when a name matches a material.
	let mut p = state(MATERIAL_SPEND_PARSER_VERSION);
	apply(
		&mut p,
		json!({"event":"TechnologyBroker","BrokerType":"Guardian","MarketID":7,
			"ItemsUnlocked":[{"Name":"synthetic_module"}],
			"Commodities":[{"Name":"iron","Count":6}],"Materials":[]}),
	);
	assert_eq!(p.materials().count(Raw, "iron"), Some(20));
	assert!(p.materials().completeness().values().all(|v| *v));
}

#[test]
fn parser_five_malformed_spending_marks_inventory_incomplete_without_partial_changes() {
	for transaction in [
		contribution("Materials", &json!(-1)),
		contribution("Materials", &json!("3")),
		contribution("Materials", &Value::Null),
		json!({"event":"EngineerContribution","Type":"Materials","Quantity":2}),
		json!({"event":"EngineerContribution","Material":"iron","Quantity":2}),
		json!({"event":"EngineerContribution","Type":"Unknown","Material":"iron","Quantity":2}),
		json!({"event":"EngineerContribution","Type":"Material","Material":"iron","Quantity":2}),
		json!({"event":"EngineerContribution","Type":7,"Material":"iron","Quantity":2}),
		json!({"event":"EngineerContribution","Type":"Materials","Material":"unseen","Quantity":2}),
		json!({"event":"ScientificResearch","Name":"iron","Category":"Raw","Count":1.5}),
		json!({"event":"ScientificResearch","Name":"iron","Category":"Raw"}),
		json!({"event":"ScientificResearch","Name":"iron","Category":"Other","Count":1}),
		json!({"event":"TechnologyBroker","Materials":[{"Name":"iron","Count":1,"Category":"Raw"},
			{"Name":"chemicalprocessors","Count":-2,"Category":"Manufactured"}]}),
		json!({"event":"TechnologyBroker","Commodities":[]}),
		json!({"event":"BuyMicroResources","MicroResources":[
			{"Name":"healthpack","Category":"Consumable","Count":1},
			{"Name":"iron","Category":"Raw","Count":1}]}),
		json!({"event":"BuyMicroResources","Name":"healthpack","Count":1}),
		json!({"event":"BuyMicroResources","MicroResources":[]}),
	] {
		let mut p = state(MATERIAL_SPEND_PARSER_VERSION);
		let before = p.materials().counts().clone();
		assert_eq!(
			apply(&mut p, transaction.clone()),
			Disposition::InvalidInventoryTransaction,
			"{transaction}"
		);
		assert_eq!(p.materials().counts(), &before, "{transaction}");
		assert!(
			p.materials().completeness().values().all(|v| !*v),
			"{transaction}"
		);
		assert_eq!(p.progress().unknown_events(), 0, "{transaction}");
	}
}

#[test]
fn earlier_parsers_keep_material_spending_unsupported() {
	for version in [
		1,
		2,
		EXPANDED_PARSER_VERSION,
		MATERIAL_NEUTRAL_PARSER_VERSION,
	] {
		for event in [
			contribution("Materials", &json!(3)),
			contribution("Credits", &json!(3)),
			json!({"event":"ScientificResearch","Name":"iron","Category":"Raw","Count":1}),
			json!({"event":"TechnologyBroker","Materials":[]}),
			json!({"event":"BuyMicroResources","Name":"healthpack","Category":"Consumable","Count":1}),
			json!({"event":"CrimeBountyPayoff","WasGlobalPayoff":0}),
		] {
			let mut p = state(version);
			assert_eq!(
				apply(&mut p, event),
				Disposition::UnsupportedEvent,
				"{version}"
			);
			assert_eq!(p.progress().unknown_events(), 1);
			assert_eq!(p.materials().count(Raw, "iron"), Some(20));
			assert!(p.materials().completeness().values().all(|v| !*v));
		}
	}
}
