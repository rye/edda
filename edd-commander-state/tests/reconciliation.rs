//! Comparing the counted materials with a list that the game wrote.

#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use edd_commander_state::{Checkpoint, MaterialCategory::Raw, ReconciliationStatus as Status};
use edd_journal_archive::StoredRecord;
use serde_json::{Value, json};
fn advance(checkpoint: &mut Checkpoint, event: &Value) {
	let sequence = checkpoint.processed_through() + 1;
	let stored: StoredRecord = serde_json::from_value(json!({
		"record":{"sequence":sequence,"file_id":"synthetic","byte_offset":sequence * 100,
			"event_id":"0".repeat(64),"raw_line":format!("{event}\n")},
		"received_at_unix":100,
	}))
	.unwrap();
	checkpoint.advance(Some(event), &stored);
}
fn state() -> Checkpoint {
	let mut checkpoint = Checkpoint::new(3);
	advance(
		&mut checkpoint,
		&json!({"event":"Materials","Raw":[{"Name":"iron","Count":10},{"Name":"polonium","Count":0}]}),
	);
	checkpoint
}
#[test]
fn reconciliation_compares_complete_categories_without_changing_any() {
	let p = state();
	let before = serde_json::to_vec(&p).unwrap();
	let report = p
		.materials()
		.reconcile(&json!({"event":"Materials","Raw":[{"Name":"IRON","Count":10}],"Encoded":[]}));
	assert_eq!(report.len(), 2);
	assert_eq!(report[0].status, Status::Match);
	assert_eq!(report[1].status, Status::Unverifiable);
	let report = p
		.materials()
		.reconcile(&json!({"event":"Materials","Raw":[{"Name":"polonium","Count":3}]}));
	assert_eq!(report[0].status, Status::Mismatch);
	let changes = &report[0].differences;
	assert_eq!(
		(
			changes[0].name.as_str(),
			changes[0].calculated,
			changes[0].reported
		),
		("iron", 10, 0)
	);
	assert_eq!(
		(
			changes[1].name.as_str(),
			changes[1].calculated,
			changes[1].reported
		),
		("polonium", 0, 3)
	);
	assert_eq!(serde_json::to_vec(&p).unwrap(), before);
}
#[test]
fn missing_incomplete_and_invalid_snapshots_are_never_verified() {
	let mut p = state();
	for raw in [
		json!(null),
		json!(-1),
		json!([{"Name":"iron","Count":-1}]),
		json!([{"Name":"iron","Count":1},{"Name":"IRON","Count":2}]),
		json!([{"Name":"","Count":0}]),
		json!([{"Name":"x".repeat(257),"Count":0}]),
		json!(vec![json!({"Name":"iron","Count":0}); 1025]),
	] {
		assert_eq!(
			p.materials()
				.reconcile(&json!({"event":"Materials","Raw":raw}))[0]
				.status,
			Status::InvalidSnapshot
		);
	}
	assert!(
		p.materials()
			.reconcile(&json!({"event":"Music","Raw":[]}))
			.is_empty()
	);
	assert!(
		p.materials()
			.reconcile(&json!({"event":"Materials"}))
			.is_empty()
	);
	advance(&mut p, &json!({"event":"SyntheticFutureEvent"}));
	assert_eq!(p.materials().is_complete(Raw), Some(false));
	let report = p
		.materials()
		.reconcile(&json!({"event":"Materials","Raw":[{"Name":"iron","Count":10}]}));
	assert_eq!(report[0].status, Status::Unverifiable);
	assert!(report[0].differences.is_empty());
}
