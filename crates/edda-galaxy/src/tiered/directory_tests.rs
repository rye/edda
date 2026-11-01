use super::*;
#[test]
fn directory_matches_full_adapter_without_requiring_details() -> Result<()> {
	let mut raw = json!({"id64":18446744073709551615u64,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01 00:00:00","bodies":[]});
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
