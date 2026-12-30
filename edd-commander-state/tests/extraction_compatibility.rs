//! A state that an older version saved has the same bytes and hash today.

use anyhow::Result;
use edd_commander_state::MaterialCategory::Raw;
use edd_commander_state::{Checkpoint, CheckpointBounds};
use sha2::{Digest, Sha256};

#[test]
fn legacy_checkpoint_wire_order_and_hash_are_preserved_by_the_pure_state_crate() -> Result<()> {
	let bounds = CheckpointBounds {
		max_bytes: 1024,
		max_material_items_per_category: 8,
		max_material_name_bytes: 16,
		max_exploration_systems: 8,
		max_exploration_bodies_per_system: 8,
		max_warning_codes: 8,
	};
	let legacy = br#"{"parser_version":1,"processed_through":1,"confirmed_location":null,"material_inventory":{"Raw":{"a":3}},"inventory_complete":{"Raw":true},"inventory_observed_at":null,"unknown_events":0,"malformed_events":0,"warnings":[],"exploration":{"systems":{}},"body_context":{"system":null,"bodies":{},"current_body":null,"last_scanned_body":null,"truncated":false}}"#;
	let legacy_hash = format!("{:x}", Sha256::digest(legacy));
	let restored = Checkpoint::decode(legacy, &legacy_hash, &bounds)?;
	assert_eq!(restored.processed_through(), 1);
	assert_eq!(restored.materials().count(Raw, "a"), Some(3));
	assert_eq!(restored.materials().is_complete(Raw), Some(true));
	assert!(restored.materials().evidence(Raw).is_none());
	assert_eq!(restored.encode(&bounds)?, legacy);
	let mut extended: serde_json::Value = serde_json::from_slice(legacy)?;
	extended["future_checkpoint_field"] = serde_json::json!(true);
	let extended = serde_json::to_vec(&extended)?;
	let extended_hash = format!("{:x}", Sha256::digest(&extended));
	Checkpoint::decode(&extended, &extended_hash, &bounds).unwrap_err();
	Ok(())
}
