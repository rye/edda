//! Synthetic records expose independent category observation/receipt times.
use anyhow::Result;
use edd_commander_state::MaterialCategory::{Encoded, Manufactured, Raw};
use edd_commander_state::{Checkpoint, CheckpointBounds, MaterialCategory, StoredRecord};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn apply(p: &mut Checkpoint, sequence: u64, received: u64, value: &Value) -> Result<()> {
	let stored: StoredRecord = serde_json::from_value(json!({
		"record": {"sequence":sequence,"file_id":"synthetic-private-inventory",
			"byte_offset":sequence * 100,"event_id":"0".repeat(64),
			"raw_line":format!("{value}\n")},
		"received_at_unix":received,
	}))?;
	p.advance(Some(value), &stored);
	Ok(())
}

#[test]
fn category_times_do_not_let_a_fresh_encoded_delta_redate_an_old_raw_snapshot() -> Result<()> {
	let mut p = Checkpoint::new(1);
	apply(
		&mut p,
		1,
		200,
		&json!({"event":"Materials","timestamp":"2000-01-01T00:00:00Z",
        "Raw":[{"Name":"polonium","Count":7}],"Encoded":[]}),
	)?;
	apply(
		&mut p,
		2,
		300,
		&json!({"event":"MaterialCollected","timestamp":"2026-10-25T00:00:00Z",
        "Category":"Encoded","Name":"dataminedwake","Count":1}),
	)?;
	assert_eq!(p.materials().count(Raw, "polonium"), Some(7));
	assert_eq!(p.materials().is_complete(Raw), Some(true));
	// The existing global time is the latest event, not Raw freshness.
	assert_eq!(p.materials().observed_at(), Some("2026-10-25T00:00:00Z"));
	let encoded = serde_json::to_value(&p)?;
	assert_eq!(encoded["inventory_evidence"]["version"], 1);
	assert_eq!(
		encoded["inventory_evidence"]["categories"]["Raw"]["observed_at"], "2000-01-01T00:00:00Z",
		"private inventory must retain source time per independently updated category"
	);
	assert_eq!(
		encoded["inventory_evidence"]["categories"]["Raw"]["received_at_unix"],
		200
	);
	assert_eq!(
		encoded["inventory_evidence"]["categories"]["Encoded"]["received_at_unix"],
		300
	);
	Ok(())
}

#[test]
fn missing_invalid_and_regressing_source_times_never_become_receipt_time() -> Result<()> {
	let mut p = Checkpoint::new(1);
	apply(&mut p, 1, 100, &json!({"event":"Materials","Raw":[]}))?;
	apply(
		&mut p,
		2,
		200,
		&json!({"event":"MaterialCollected","Category":"Raw","Name":"iron","Count":2,
        "timestamp":"2026-10-25T00:00:00Z"}),
	)?;
	apply(
		&mut p,
		3,
		300,
		&json!({"event":"MaterialCollected","Category":"Raw","Name":"iron","Count":1,
        "timestamp":"1990-01-01T00:00:00Z"}),
	)?;
	let raw = p.materials().evidence(Raw).unwrap();
	assert_eq!(raw.observed_at.as_deref(), Some("1990-01-01T00:00:00Z"));
	assert_eq!(raw.received_at_unix, 300);
	assert_eq!(raw.sequence, 3);
	assert_eq!(p.materials().count(Raw, "iron"), Some(3));
	apply(
		&mut p,
		4,
		400,
		&json!({"event":"Materials","Encoded":[],"timestamp":"not a source time"}),
	)?;
	let encoded = p.materials().evidence(Encoded).unwrap();
	assert!(encoded.observed_at.is_none());
	assert_eq!(encoded.received_at_unix, 400);
	apply(&mut p, 5, 500, &json!({"event":"Materials","Encoded":[]}))?;
	assert!(
		p.materials()
			.evidence(Encoded)
			.unwrap()
			.observed_at
			.is_none()
	);
	Ok(())
}

#[test]
fn partial_snapshot_trade_and_unknown_events_preserve_category_scope() -> Result<()> {
	let mut p = Checkpoint::new(1);
	apply(
		&mut p,
		1,
		100,
		&json!({"event":"Materials","Raw":[{"Name":"iron","Count":7}],"Encoded":[]}),
	)?;
	apply(
		&mut p,
		2,
		200,
		&json!({"event":"Materials","Raw":null,"Manufactured":[]}),
	)?;
	assert_eq!(p.materials().evidence(Raw).unwrap().sequence, 1);
	assert_eq!(p.materials().count(Raw, "iron"), Some(7));
	apply(
		&mut p,
		3,
		300,
		&json!({"event":"MaterialTrade",
        "Paid":{"Category":"Raw","Material":"iron","Quantity":2},
        "Received":{"Category":"Encoded","Material":"dataminedwake","Quantity":1}}),
	)?;
	for category in [Raw, Encoded] {
		assert_eq!(p.materials().evidence(category).unwrap().sequence, 3);
	}
	assert_eq!(p.materials().evidence(Manufactured).unwrap().sequence, 2);
	let evidence =
		|p: &Checkpoint| MaterialCategory::ALL.map(|c| p.materials().evidence(c).cloned());
	let before = evidence(&p);
	apply(
		&mut p,
		4,
		400,
		&json!({"event":"UnknownInventoryAffectingKind"}),
	)?;
	assert!(
		p.materials()
			.completeness()
			.values()
			.all(|complete| !complete)
	);
	assert_eq!(evidence(&p), before);
	Ok(())
}

#[test]
fn checkpoint_evidence_is_versioned_bounded_and_tied_to_its_applied_prefix() -> Result<()> {
	let bounds = CheckpointBounds {
		max_bytes: 8192,
		max_material_items_per_category: 8,
		max_material_name_bytes: 32,
		max_exploration_systems: 8,
		max_exploration_bodies_per_system: 8,
		max_warning_codes: 8,
	};
	let mut p = Checkpoint::new(1);
	apply(
		&mut p,
		1,
		u64::MAX,
		&json!({"event":"Materials","Raw":[],"timestamp":"2000-01-01T00:00:00Z"}),
	)?;
	let bytes = p.encode(&bounds)?;
	let restored = Checkpoint::decode(&bytes, &format!("{:x}", Sha256::digest(&bytes)), &bounds)?;
	assert_eq!(restored.encode(&bounds)?, bytes);
	for mutate in [
		("version", json!(2)),
		("sequence", json!(0)),
		("sequence", json!(2)),
		("observed_at", json!("not a source time")),
		("observed_at", json!("x".repeat(129))),
		("event_kind", json!("UnboundedFutureEvent")),
	] {
		let mut invalid = serde_json::to_value(&p)?;
		let target = if mutate.0 == "version" {
			&mut invalid["inventory_evidence"]
		} else {
			&mut invalid["inventory_evidence"]["categories"]["Raw"]
		};
		target[mutate.0] = mutate.1;
		let bytes = serde_json::to_vec(&invalid)?;
		assert!(
			Checkpoint::decode(&bytes, &format!("{:x}", Sha256::digest(&bytes)), &bounds).is_err()
		);
	}
	let original = serde_json::to_value(&p)?;
	for bad_category in ["Unknown", "Encoded"] {
		let mut invalid = original.clone();
		invalid["inventory_evidence"]["categories"][bad_category] =
			original["inventory_evidence"]["categories"]["Raw"].clone();
		let bytes = serde_json::to_vec(&invalid)?;
		assert!(
			Checkpoint::decode(&bytes, &format!("{:x}", Sha256::digest(&bytes)), &bounds).is_err()
		);
	}
	let mut invalid = original;
	invalid["inventory_evidence"]["categories"] = json!({});
	let bytes = serde_json::to_vec(&invalid)?;
	assert!(Checkpoint::decode(&bytes, &format!("{:x}", Sha256::digest(&bytes)), &bounds).is_err());
	Ok(())
}
