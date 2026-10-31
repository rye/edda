use anyhow::Result;
use edda_commander_state::{CheckpointBounds, Projection, decode_checkpoint, encode_checkpoint};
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
    let mut projection = Projection {
        parser_version: 1,
        processed_through: 1,
        ..Default::default()
    };
    projection
        .material_inventory
        .insert("Raw".into(), [("a".into(), 3)].into_iter().collect());
    projection.inventory_complete.insert("Raw".into(), true);
    let legacy = br#"{"parser_version":1,"processed_through":1,"confirmed_location":null,"material_inventory":{"Raw":{"a":3}},"inventory_complete":{"Raw":true},"inventory_observed_at":null,"unknown_events":0,"malformed_events":0,"warnings":[],"exploration":{"systems":{}},"body_context":{"system":null,"bodies":{},"current_body":null,"last_scanned_body":null,"truncated":false}}"#;
    let encoded = encode_checkpoint(&projection, &bounds)?;
    assert_eq!(encoded, legacy);
    let legacy_hash = format!("{:x}", Sha256::digest(legacy));
    let restored = decode_checkpoint(legacy, &legacy_hash, &bounds)?;
    assert_eq!(encode_checkpoint(&restored, &bounds)?, encoded);
    let mut extended: serde_json::Value = serde_json::from_slice(legacy)?;
    extended["future_checkpoint_field"] = serde_json::json!(true);
    let extended = serde_json::to_vec(&extended)?;
    let extended_hash = format!("{:x}", Sha256::digest(&extended));
    assert!(decode_checkpoint(&extended, &extended_hash, &bounds).is_err());
    Ok(())
}
