//! Saving a state and reading it back, its size limit, and damaged data.

use anyhow::{Result, ensure};
use edd_commander_state::MaterialCategory::Raw;
use edd_commander_state::*;
use edd_journal_archive::StoredRecord;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
fn bounds() -> CheckpointBounds {
	CheckpointBounds {
		max_bytes: 1_048_576,
		max_material_items_per_category: 512,
		max_material_name_bytes: 128,
		max_exploration_systems: 128,
		max_exploration_bodies_per_system: 128,
		max_warning_codes: 64,
	}
}
/// One snapshot of raw materials.
fn holding(raw: &[Value]) -> Result<Checkpoint> {
	let event = json!({"event":"Materials","Raw":raw});
	let stored: StoredRecord = serde_json::from_value(json!({
		"record":{"sequence":1,"file_id":"synthetic","byte_offset":0,"event_id":"0".repeat(64),
			"raw_line":format!("{event}\n")},
		"received_at_unix":100,
	}))?;
	let mut checkpoint = Checkpoint::new(LEGACY_PARSER_VERSION);
	checkpoint.advance(Some(&event), &stored);
	Ok(checkpoint)
}
#[test]
fn checkpoint_roundtrip_preserves_unsigned_counts_and_escaped_nul_and_rejects_corruption()
-> Result<()> {
	let checkpoint = holding(&[json!({"Name":"opaque\u{0}key","Count":u64::MAX})])?;
	let bytes = checkpoint.encode(&bounds())?;
	let hash = format!("{:x}", Sha256::digest(&bytes));
	let decoded = Checkpoint::decode(&bytes, &hash, &bounds())?;
	ensure!(decoded.materials().count(Raw, "opaque\u{0}key") == Some(u64::MAX));
	let mut corrupt = bytes;
	corrupt[0] ^= 1;
	ensure!(Checkpoint::decode(&corrupt, &hash, &bounds()).is_err());
	let mut impossible = serde_json::to_value(&checkpoint)?;
	impossible["unknown_events"] = json!(2);
	let impossible: Checkpoint = serde_json::from_value(impossible)?;
	ensure!(impossible.encode(&bounds()).is_err());
	let bytes = serde_json::to_vec(&impossible)?;
	let hash = format!("{:x}", Sha256::digest(&bytes));
	ensure!(Checkpoint::decode(&bytes, &hash, &bounds()).is_err());
	Ok(())
}
#[test]
fn encoder_stops_at_its_byte_envelope_before_building_a_larger_json_buffer() -> Result<()> {
	let materials: Vec<_> = (0..64)
		.map(|n| json!({"Name":format!("{}_{n}", "x".repeat(120)),"Count":n}))
		.collect();
	let checkpoint = holding(&materials)?;
	let mut cap = bounds();
	cap.max_bytes = 1024;
	let error = checkpoint
		.encode(&cap)
		.err()
		.ok_or_else(|| anyhow::anyhow!("capped encoder accepted over-budget state"))?;
	ensure!(error.to_string().contains("capacity"));
	ensure!(
		checkpoint.materials().counts()[&Raw].len() == 64,
		"encoding refusal changed normalized input state"
	);
	ensure!(Checkpoint::decode(&vec![b'x'; 1025], &"0".repeat(64), &cap).is_err());
	Ok(())
}
