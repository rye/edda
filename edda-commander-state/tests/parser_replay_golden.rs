//! Synthetic fixtures: never commit private commander journal payloads.
//!
//! Pins the checkpoint hash that each released parser produces for one fixed
//! journal stream. A changed hash means an existing generation would replay to
//! different state; add a new parser version instead of changing these values.
use edda_commander_state::{CheckpointBounds, Projection, StoredRecord, encode_checkpoint};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn stream() -> Vec<Value> {
	let mut events = vec![
		json!({"event":"Fileheader","part":1}),
		json!({"event":"Materials","Raw":[{"Name":"iron","Count":20}],
			"Manufactured":[{"Name":"chemicalprocessors","Count":8}],
			"Encoded":[{"Name":"legacyfirmware","Count":5}]}),
		json!({"event":"Location","StarSystem":"Synthetic","SystemAddress":42,"StarPos":[1.0,2.0,3.0]}),
		json!({"event":"Music","MusicTrack":"Exploration"}),
		json!({"event":"MultiSellExplorationData","TotalEarnings":10}),
		json!({"event":"EngineerCraft","Ingredients":[{"Name":"iron","Count":2}]}),
		json!({"event":"MaterialCollected","Category":"Raw","Name":"iron","Count":3}),
		json!({"event":"MissionCompleted","MaterialsReward":[{"Name":"legacyfirmware","Category":"Encoded","Count":1}]}),
		json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":1}]}),
	];
	// Kinds that later parsers classify differently must keep their original
	// interpretation here.
	for event in [
		"ClearImpound",
		"Continued",
		"DockingCancelled",
		"Interdicted",
		"RefuelPartial",
		"Screenshot",
		"SellExplorationData",
		"SellOrganicData",
		"ShipyardBuy",
		"WingJoin",
		"BuyMicroResources",
		"SellMicroResources",
		"SyntheticFutureEvent",
	] {
		events.push(json!({ "event": event }));
	}
	events.push(
		json!({"event":"Materials","Raw":[{"Name":"iron","Count":7}],"Manufactured":[],"Encoded":[]}),
	);
	events.push(json!({"event":"Screenshot","Filename":"synthetic.bmp"}));
	events
}

fn replay(parser_version: u32) -> String {
	let mut projection = Projection {
		parser_version,
		..Default::default()
	};
	for (index, mut value) in stream().into_iter().enumerate() {
		let sequence = u64::try_from(index).unwrap() + 1;
		value["timestamp"] = json!(format!("2026-01-01T00:00:{:02}Z", sequence % 60));
		let stored: StoredRecord = serde_json::from_value(json!({"record":{
			"sequence":sequence,"file_id":"synthetic","byte_offset":sequence*100,
			"raw_line":format!("{value}\n"),"event_id":"0".repeat(64)},"received_at_unix":100+sequence}))
		.unwrap();
		projection.apply_parsed(&value, &stored);
		projection.processed_through = sequence;
	}
	let bytes = encode_checkpoint(
		&projection,
		&CheckpointBounds {
			max_bytes: 1_048_576,
			max_material_items_per_category: 128,
			max_material_name_bytes: 256,
			max_exploration_systems: 32,
			max_exploration_bodies_per_system: 32,
			max_warning_codes: 32,
		},
	)
	.unwrap();
	format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn released_parsers_replay_to_pinned_checkpoint_hashes() {
	for (parser, expected) in [
		(
			1,
			"61d77191aa2a973d3d51af01c65c78c586a9745a8aac5a67d041bf73ca3df201",
		),
		(
			2,
			"04ad0754763d759c7c687156968ee27d517fd2be909b19f24d38c8b0c4bd20bd",
		),
		(
			3,
			"0b94327646a3a17d90b0ed084e3b79a158023340fffdfa4b0499311eb0524b68",
		),
		(
			4,
			"6da7517085cbf675a19001dc244b1172800665ceba7693cecce77a49f8489615",
		),
	] {
		assert_eq!(replay(parser), expected, "parser {parser} replay changed");
	}
}
