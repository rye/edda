use anyhow::{Result, ensure};
use edda_commander_state::*;
use sha2::{Digest, Sha256};
fn bounds() -> CheckpointBounds {
    CheckpointBounds {
        max_bytes: 1048576,
        max_material_items_per_category: 512,
        max_material_name_bytes: 128,
        max_exploration_systems: 128,
        max_exploration_bodies_per_system: 128,
        max_warning_codes: 64,
    }
}
#[test]
fn checkpoint_roundtrip_preserves_unsigned_counts_and_escaped_nul_and_rejects_corruption()
-> Result<()> {
    let mut state = Projection {
        parser_version: PARSER_VERSION,
        processed_through: 1,
        ..Default::default()
    };
    state.material_inventory.insert(
        "Raw".into(),
        [("opaque\u{0}key".into(), u64::MAX)].into_iter().collect(),
    );
    state.inventory_complete.insert("Raw".into(), true);
    let bytes = encode_checkpoint(&state, &bounds())?;
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let decoded = decode_checkpoint(&bytes, &hash, &bounds())?;
    ensure!(decoded.material_inventory["Raw"]["opaque\u{0}key"] == u64::MAX);
    let mut corrupt = bytes.clone();
    corrupt[0] ^= 1;
    ensure!(decode_checkpoint(&corrupt, &hash, &bounds()).is_err());
    let mut impossible = state;
    impossible.unknown_events = 2;
    ensure!(encode_checkpoint(&impossible, &bounds()).is_err());
    Ok(())
}
#[test]
fn encoder_stops_at_its_byte_envelope_before_building_a_larger_json_buffer() -> Result<()> {
    let mut state = Projection {
        parser_version: PARSER_VERSION,
        processed_through: 1,
        ..Default::default()
    };
    state.material_inventory.insert(
        "Raw".into(),
        (0..64)
            .map(|n| (format!("{}_{n}", "x".repeat(120)), n))
            .collect(),
    );
    let mut cap = bounds();
    cap.max_bytes = 1024;
    let error = encode_checkpoint(&state, &cap)
        .err()
        .ok_or_else(|| anyhow::anyhow!("capped encoder accepted over-budget state"))?;
    ensure!(error.to_string().contains("capacity"));
    ensure!(
        state.material_inventory["Raw"].len() == 64,
        "encoding refusal changed normalized input state"
    );
    ensure!(decode_checkpoint(&vec![b'x'; 1025], &"0".repeat(64), &cap).is_err());
    Ok(())
}
