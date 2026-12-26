//! Synthetic fixtures: never commit private commander journal payloads.
//!
//! Pins the checkpoint hash that each released parser produces for one fixed
//! journal stream. A changed hash means an existing generation would replay to
//! different state; add a new parser version instead of changing these values.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use edd_commander_state::{CheckpointBounds, Projection, StoredRecord, encode_checkpoint};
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

/// The kinds that parser 5 recognizes, after one snapshot and without a later
/// one, so the final completeness depends on how each parser reads them.
fn spend_stream() -> Vec<Value> {
	vec![
		json!({"event":"Materials","Raw":[{"Name":"iron","Count":20},{"Name":"vanadium","Count":40}],
			"Manufactured":[{"Name":"chemicalprocessors","Count":8}],
			"Encoded":[{"Name":"legacyfirmware","Count":5}]}),
		json!({"event":"EngineerContribution","Engineer":"Synthetic","EngineerID":1,
			"Type":"Materials","Material":"iron","Quantity":2,"TotalQuantity":2}),
		json!({"event":"EngineerContribution","Engineer":"Synthetic","EngineerID":1,
			"Type":"Commodity","Commodity":"gold","Quantity":3,"TotalQuantity":5}),
		json!({"event":"EngineerContribution","Engineer":"Synthetic","EngineerID":1,
			"Type":"Credits","Quantity":1000,"TotalQuantity":1000}),
		json!({"event":"ScientificResearch","MarketID":7,"Name":"legacyfirmware",
			"Category":"Encoded","Count":1}),
		json!({"event":"TechnologyBroker","BrokerType":"Human","MarketID":7,
			"ItemsUnlocked":[{"Name":"synthetic_module"}],
			"Commodities":[{"Name":"gold","Count":6}],
			"Materials":[{"Name":"vanadium","Count":30,"Category":"Raw"},
				{"Name":"chemicalprocessors","Count":2,"Category":"Manufactured"}]}),
		json!({"event":"BuyMicroResources","TotalCount":2,"Price":10,"MarketID":7,
			"MicroResources":[{"Name":"healthpack","Category":"Consumable","Count":2}]}),
		json!({"event":"CrimeBountyPayoff","WasGlobalPayoff":0,"MaxTierPaidOff":1,
			"Jurisdictions":[{"Type":"Faction","Name":"Synthetic","FactionID":1,"CrimeTier":1,"Bounty":0,"Fine":10}]}),
	]
}

fn replay(parser_version: u32) -> String {
	replay_stream(parser_version, stream())
}

fn replay_stream(parser_version: u32, events: Vec<Value>) -> String {
	let mut projection = Projection {
		parser_version,
		..Default::default()
	};
	for (index, mut value) in events.into_iter().enumerate() {
		let sequence = u64::try_from(index).unwrap() + 1;
		value["timestamp"] = json!(format!("2026-01-01T00:00:{:02}Z", sequence % 60));
		let stored: StoredRecord = serde_json::from_value(json!({"record":{
			"sequence":sequence,"file_id":"synthetic","byte_offset":sequence*100,
			"raw_line":format!("{value}\n"),"event_id":"0".repeat(64)},"received_at_unix":100+sequence}))
		.unwrap();
		projection.advance(Some(&value), &stored);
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

#[test]
fn material_spending_replays_to_pinned_checkpoint_hashes() {
	for (parser, expected) in [
		(
			1,
			"2c68e562da6a3b6e94cd75c052549430412255911e2733fcabafa5e7f88ecab5",
		),
		(
			2,
			"8f6397808393c9fb605b97b5d6027f6d16da040d1586653814e78e71ddb07974",
		),
		(
			3,
			"1eb1284396fb7d11a1a53e79aa91cc5809eb6f8b94326c43e969b10ed106c699",
		),
		(
			4,
			"7fa119a9596042f1d667e655625270250d79818c5d727d7b4371dfbd05798e0d",
		),
		(
			5,
			"03dc4b644d9bdfd61b3667772355d8eef1ac19ae9bcb32c63446b6d58047d65b",
		),
	] {
		assert_eq!(
			replay_stream(parser, spend_stream()),
			expected,
			"parser {parser} replay changed"
		);
	}
}
