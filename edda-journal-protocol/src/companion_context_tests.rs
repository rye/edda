use super::*;
use sha2::{Digest, Sha256};
fn fixture() -> CompanionUploadV2 {
	let fixture: serde_json::Value =
		serde_json::from_str(include_str!("../tests/fixtures/market-context-v2.json")).unwrap();
	assert_eq!(fixture["expected"]["normalized_authority"], false);
	serde_json::from_value(fixture["wire"].clone()).unwrap()
}

#[test]
fn preserves_v1_raw_bytes_capture_and_unsigned_identity() {
	let upload = fixture();
	assert!(upload.valid());
	let bytes = serde_json::to_vec(&upload).unwrap();
	let decoded: CompanionUpload = serde_json::from_slice(&bytes).unwrap();
	assert!(decoded.valid());
	assert_eq!(decoded.snapshot(), &upload.snapshot);
	let old = serde_json::to_vec(&upload.snapshot).unwrap();
	let old_wire: CompanionUpload = serde_json::from_slice(&old).unwrap();
	assert!(matches!(old_wire, CompanionUpload::V1(_)));
	assert_eq!(old, serde_json::to_vec(&old_wire).unwrap());
}
#[test]
fn attachment_is_bound_to_exact_snapshot_and_capture_fence() {
	for mut upload in (0..8).map(|_| fixture()).enumerate() {
		let proof = upload.1.observation_context.as_mut().unwrap();
		match upload.0 {
			0 => proof.snapshot_sha256 = "c".repeat(64),
			1 => proof.market_id = "0001".into(),
			2 => proof.original_timestamp = "2026-11-01T19:13:25Z".into(),
			3 => proof.captured_through = 3,
			4 => proof.fileheader.sequence = 4,
			5 => proof.mapping_revision = 0,
			6 => proof.stream_id.clear(),
			_ => proof.market_event.event_id = "B".repeat(64),
		}
		assert!(!upload.1.valid(), "case {}", upload.0);
	}
}
#[test]
fn strict_wrapper_and_context_reject_unknown_or_duplicate_fields() {
	let mut value = serde_json::to_value(fixture()).unwrap();
	value["world"] = serde_json::json!("live");
	assert!(serde_json::from_value::<CompanionUpload>(value).is_err());
	let mut value = serde_json::to_value(fixture()).unwrap();
	value["observation_context"]["system_address"] = serde_json::json!("1");
	assert!(serde_json::from_value::<CompanionUpload>(value).is_err());
	let text = serde_json::to_string(&fixture()).unwrap().replacen(
		"\"mapping_revision\":1",
		"\"mapping_revision\":1,\"mapping_revision\":1",
		1,
	);
	assert!(serde_json::from_str::<CompanionUpload>(&text).is_err());
}
#[test]
fn absent_context_is_transport_capture_not_a_world_or_location() {
	let mut upload = fixture();
	upload.observation_context = None;
	assert!(upload.valid());
	upload.snapshot.name = "Cargo.json".into();
	assert!(!upload.valid());
	assert!(
		upload.snapshot.valid(),
		"existing non-market v1 remains valid"
	);
}
#[test]
fn references_match_exact_records_without_claiming_enrollment() {
	let raw = "{\"event\":\"Market\"}\r\n";
	let mut record = JournalRecord {
		sequence: 4,
		file_id: "synthetic-file".into(),
		byte_offset: 10,
		raw_line: raw.into(),
		event_id: super::super::event_id("synthetic-file", 10, raw),
	};
	let reference = JournalReference {
		sequence: 4,
		event_id: record.event_id.clone(),
	};
	assert!(reference.matches(&record));
	record.raw_line = "{\"event\":\"Market\"}\n".into();
	assert!(!reference.matches(&record));
}

#[test]
fn unknown_mapping_can_be_captured_but_has_no_supported_proof() {
	let mut upload = fixture();
	upload
		.observation_context
		.as_mut()
		.unwrap()
		.mapping_revision = 2;
	assert!(upload.valid());
	assert!(
		!upload
			.observation_context
			.as_ref()
			.unwrap()
			.mapping_supported()
	);
	let mut upload = fixture();
	upload.snapshot.content =
		upload
			.snapshot
			.content
			.replacen("\"MarketID\":", "\"MarketID\":1,\"MarketID\":", 1);
	upload.snapshot.sha256 = format!("{:x}", Sha256::digest(upload.snapshot.content.as_bytes()));
	upload.observation_context.as_mut().unwrap().snapshot_sha256 = upload.snapshot.sha256.clone();
	assert!(
		upload.snapshot.valid(),
		"legacy raw-capture rules are unchanged"
	);
	assert!(
		!upload.valid(),
		"duplicate observation identity cannot support a proof"
	);
}

#[test]
fn oversized_source_fails_before_identity_decoding() {
	let mut upload = fixture();
	upload.snapshot.content = " ".repeat(super::super::MAX_RECORD_BYTES + 1);
	assert!(
		!upload
			.observation_context
			.as_ref()
			.unwrap()
			.valid_for(&upload.snapshot)
	);
}

#[test]
fn preserves_existing_unsigned_journal_sequence_domain() {
	let mut upload = fixture();
	let context = upload.observation_context.as_mut().unwrap();
	context.market_event.sequence = u64::MAX;
	context.captured_through = u64::MAX;
	assert!(upload.valid());
	assert_eq!(
		serde_json::from_slice::<CompanionUploadV2>(&serde_json::to_vec(&upload).unwrap()).unwrap(),
		upload
	);
}

#[test]
fn oversized_metadata_never_reaches_identity_decoding() {
	let mut upload = fixture();
	upload.observation_context.as_mut().unwrap().stream_id =
		"x".repeat(MAX_MARKET_CONTEXT_BYTES + 1);
	let mut results = Vec::new();
	for wrapper in [false, true] {
		IDENTITY_DECODES.with(|count| count.set(0));
		let accepted = if wrapper {
			upload.valid()
		} else {
			upload
				.observation_context
				.as_ref()
				.unwrap()
				.valid_for(&upload.snapshot)
		};
		assert!(!accepted);
		let decodes = IDENTITY_DECODES.with(std::cell::Cell::get);
		results.push((wrapper, decodes));
	}
	println!("metadata admission decoder counts: {results:?}");
	assert!(
		results.iter().all(|(_, count)| *count == 0),
		"oversized metadata reached identity decoding"
	);
	IDENTITY_DECODES.with(|count| count.set(0));
	assert!(fixture().valid());
	assert_eq!(
		IDENTITY_DECODES.with(std::cell::Cell::get),
		1,
		"positive control must decode identity"
	);
}
