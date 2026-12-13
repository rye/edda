use super::*;

#[test]
fn full_raw_witness_matches_directory_and_all_supported_fact_scopes() -> Result<()> {
	fn check(value: &Value, sha: &str, artifact: &str) -> usize {
		match value {
			Value::Object(object) => {
				let mut found = 0;
				if object.contains_key("record_digest_scope") {
					assert_eq!(object["record_digest_scope"], "raw_record_bytes");
					assert_eq!(object["record_sha256"], sha);
					assert_eq!(object["artifact_sha256"], artifact);
					found += 1;
				}
				found
					+ object
						.values()
						.map(|v| check(v, sha, artifact))
						.sum::<usize>()
			}
			Value::Array(values) => values.iter().map(|v| check(v, sha, artifact)).sum(),
			_ => 0,
		}
	}
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/semantic-roundtrip.json"
	))?;
	let raw = &fixture["inputs"][0];
	let sha = "a".repeat(64);
	let artifact = "b".repeat(64);
	let full = spansh_record_with_raw_digest(raw, World::Live, Some(&artifact), &sha)?;
	let narrow = spansh_directory_with_raw_digest(raw, World::Live, Some(&artifact), &sha)?;
	assert_eq!(
		serde_json::to_value((&full.directory, &full.directory_evidence))?,
		serde_json::to_value(narrow)?
	);
	assert!(check(&serde_json::to_value(&full)?, &sha, &artifact) > 20);
	assert_ne!(
		full.commerce,
		[] as [edda_galaxy_contract::CommerceObservation; 0]
	);
	assert!(spansh_record_with_raw_digest(raw, World::Live, None, "not-a-digest").is_err());
	Ok(())
}
#[test]
fn directory_matches_full_adapter_without_requiring_details() -> Result<()> {
	let mut raw = json!({"id64":18_446_744_073_709_551_615_u64,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01 00:00:00","bodies":[]});
	let full = spansh_record(&raw, World::Live, Some(&"a".repeat(64)))?;
	let narrow = spansh_directory(&raw, World::Live, Some(&"a".repeat(64)))?;
	assert_eq!(
		serde_json::to_value(&narrow.0)?,
		serde_json::to_value(&full.directory)?
	);
	assert_eq!(
		serde_json::to_value(&narrow.1)?,
		serde_json::to_value(&full.directory_evidence)?
	);
	raw["bodies"] = json!([{"bodyId":"invalid", "market":"unmapped"}]);
	assert!(spansh_record(&raw, World::Live, None).is_err());
	assert!(spansh_directory(&raw, World::Live, None).is_ok());
	Ok(())
}
#[test]
fn directory_preserves_precision_clocks_world_and_strict_identity() -> Result<()> {
	let raw: Value = serde_json::from_str(
		r#"{"id64":"18446744073709551615","name":"Synthetic","coords":{"x":0.123456789012345678901,"y":0,"z":0},"timestamps":{"name":"2026-11-01T00:00:00Z","coords":null}}"#,
	)?;
	let (entry, evidence) = spansh_directory(&raw, World::Legacy, None)?;
	assert_eq!(entry.key.world, World::Legacy);
	assert!(evidence.source_coordinates.is_some());
	assert!(evidence.name.observed_at.is_some());
	assert!(evidence.position.observed_at.is_none());
	for (field, bad) in [
		("id64", json!("01")),
		("name", json!("")),
		("coords", json!({"x":0,"y":0,"z":0,"extra":1})),
		("date", json!("bad")),
	] {
		let mut bad_raw = raw.clone();
		bad_raw[field] = bad;
		if field == "date" {
			bad_raw.as_object_mut().unwrap().remove("timestamps");
		}
		assert!(
			spansh_directory(&bad_raw, World::Live, None).is_err(),
			"{field}"
		);
	}
	Ok(())
}

#[test]
fn parser_witness_projection_matches_values_clocks_but_preserves_digest_scope() -> Result<()> {
	let raw: Value = serde_json::from_str(
		r#"{"id64":"18446744073709551615","name":"Synthetic","coords":{"x":0.123456789012345678901,"y":0,"z":0},"timestamps":{"name":"2026-11-01T00:00:00Z","coords":null},"bodies":[{"invalid":true}]}"#,
	)?;
	let (semantic_entry, semantic) = spansh_directory(&raw, World::Live, None)?;
	let (raw_entry, original) =
		spansh_directory_with_raw_digest(&raw, World::Live, None, &"a".repeat(64))?;
	assert_eq!(
		serde_json::to_value(semantic_entry)?,
		serde_json::to_value(raw_entry)?
	);
	for (a, b) in [
		(&semantic.name, &original.name),
		(&semantic.position, &original.position),
	] {
		assert_eq!(a.observed_at, b.observed_at);
		assert_eq!(
			a.support.first().unwrap().record_digest_scope,
			RecordDigestScope::CanonicalSourceJson
		);
		assert_eq!(
			b.support.first().unwrap().record_digest_scope,
			RecordDigestScope::RawRecordBytes
		);
		assert_eq!(b.support.first().unwrap().record_sha256, "a".repeat(64));
		assert_eq!(
			a.support.first().unwrap().original_timestamp,
			b.support.first().unwrap().original_timestamp
		);
	}
	assert_eq!(
		semantic.source_coordinates.as_ref().unwrap().value,
		original.source_coordinates.as_ref().unwrap().value
	);
	assert_eq!(
		original
			.source_coordinates
			.unwrap()
			.support
			.first()
			.unwrap()
			.record_digest_scope,
		RecordDigestScope::RawRecordBytes
	);
	assert!(spansh_directory_with_raw_digest(&raw, World::Live, None, "projected-header").is_err());
	Ok(())
}
