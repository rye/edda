use super::*;

fn receipt(a: Accounting) -> Result<Receipt> {
	let binding = SourceRunBinding {
		source: ImportBinding {
			artifact_sha256: "ab".repeat(32),
			contract: VERSION.into(),
			contract_fingerprint: contract_fingerprint()?,
			parser: "strict-array-object-bytes-v2".into(),
			classifier: CLASSIFIER.into(),
			transformation: SPANSH_TRANSFORMATION.into(),
			world: World::Live,
			index_scope: Scope::DumpWide,
			detail_scope: Scope::Region18,
		},
		stage_contract: import_protocol::VERSION.into(),
		stage_fingerprint: import_protocol::fingerprint()?,
		parser_sha256: parser_sha256(),
		adapter_sha256: import_protocol::adapter_fingerprint()?,
		artifact_bytes: 100,
	};
	Ok(Receipt {
		binding_hash: semantic_hash(&binding)?,
		binding,
		last_ordinal: i64::try_from(a.scanned_records).expect("bounded fixture value"),
		parser_eof: a.parser_eof,
		decompressor_eof: a.decompressor_eof,
		complete: a.completed()?,
		witnesses: (
			a.failed_deferred_records,
			a.index_failed_deferred_records,
			a.detail_failed_deferred_records,
		),
		witness_beyond_checkpoint: false,
		progress: RunProgress {
			accounting: a,
			..Default::default()
		},
	})
}
fn cases() -> Value {
	serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/query-coverage.json"
	))
	.unwrap()
}
#[test]
fn independent_coverage_statuses_and_record_counts() -> Result<()> {
	for case in cases()["cases"].as_array().unwrap() {
		let a: Accounting = serde_json::from_value(case["accounting"].clone())?;
		let r = receipt(a)?;
		assert_eq!(serde_json::to_value(r.witnesses)?, case["witnesses"]);
		for legacy in [false, true] {
			let (index, detail) = project(&r, World::Live, legacy)?.unwrap();
			assert_eq!(
				serde_json::to_value(index.status)?,
				case["expected_index_status"]
			);
			assert_eq!(
				serde_json::to_value(detail.status)?,
				case["expected_detail_status"]
			);
			assert_eq!(
				index.committed_records,
				case["expected_index_records"].as_u64().unwrap()
			);
			assert_eq!(
				detail.committed_records,
				case["expected_detail_records"].as_u64().unwrap()
			);
			assert_eq!(detail.includes_retained_legacy_islands, legacy);
			assert_eq!(index.artifact_sha256, Some("ab".repeat(32)));
			assert_eq!(detail.region_id, 18);
		}
	}
	Ok(())
}
#[test]
fn explicit_or_unambiguous_selection_only() -> Result<()> {
	let key = "ab".repeat(32);
	let other = "cd".repeat(32);
	assert_eq!(BINDING_SETTING, "edda.galaxy_coverage_binding");
	assert_eq!(select(None, &[])?, Selection::Unknown);
	assert_eq!(select(None, std::slice::from_ref(&key))?, Selection::One);
	assert_eq!(
		select(None, &[key.clone(), other.clone()])?,
		Selection::Unknown
	);
	assert_eq!(
		select(Some(&key), std::slice::from_ref(&key))?,
		Selection::One
	);
	assert!(select(Some(&key), &[]).is_err());
	assert!(select(Some(&key), std::slice::from_ref(&other)).is_err());
	assert!(select(Some(&"AB".repeat(32)), std::slice::from_ref(&key)).is_err());
	assert!(select(None, &[key.clone(), other, key]).is_err());
	Ok(())
}
#[test]
fn receipt_integrity_and_implementation_compatibility() -> Result<()> {
	let a: Accounting = serde_json::from_value(cases()["cases"][1]["accounting"].clone())?;
	for mutation in 0..7 {
		let mut r = receipt(a.clone())?;
		match mutation {
			0 => r.binding_hash = "cd".repeat(32),
			1 => r.last_ordinal += 1,
			2 => r.parser_eof = false,
			3 => r.complete = false,
			4 => r.witnesses.0 = 1,
			5 => r.witness_beyond_checkpoint = true,
			_ => r.progress.accounting.unique_detail_systems = 3,
		}
		assert!(
			project(&r, World::Live, false).is_err(),
			"mutation {mutation}"
		);
	}
	assert!(project(&receipt(a.clone())?, World::Legacy, false).is_err());
	for mutation in 0..4 {
		let mut r = receipt(a.clone())?;
		match mutation {
			0 => r.binding.parser_sha256 = "cd".repeat(32),
			1 => r.binding.adapter_sha256 = "cd".repeat(32),
			2 => r.binding.source.parser = "unsupported".into(),
			_ => r.binding.stage_contract = "unsupported".into(),
		}
		r.binding_hash = semantic_hash(&r.binding)?;
		assert!(project(&r, World::Live, false)?.is_none());
	}
	Ok(())
}

#[test]
fn unknown_is_not_a_measured_zero_or_an_inferred_scope() -> Result<()> {
	assert!(pin(None)?.is_none());
	assert!(pin(Some(""))?.is_none());
	for legacy in [false, true] {
		let (index, detail) = unknown(legacy);
		assert_eq!(index.status, CoverageStatus::Unknown);
		assert!(index.unique_systems.is_none() && index.artifact_sha256.is_none());
		assert_eq!(detail.status, CoverageStatus::Unknown);
		assert!(detail.unique_systems.is_none());
		assert_eq!(detail.region_id, 18);
		assert_eq!(detail.includes_retained_legacy_islands, legacy);
	}
	Ok(())
}

#[test]
fn combined_source_outcomes_cannot_be_missing_excess_or_misattributed() -> Result<()> {
	let complete: Accounting = serde_json::from_value(cases()["cases"][1]["accounting"].clone())?;
	let mut cases = Vec::new();
	let mut a = complete.clone();
	a.failed_deferred_records = 1;
	a.index_failed_deferred_records = 1;
	cases.push(("excess index", a));
	let mut a = complete.clone();
	a.index_committed_records = 1;
	a.unique_index_systems = 1;
	cases.push(("missing index", a));
	let mut a = complete.clone();
	a.failed_deferred_records = 1;
	a.detail_failed_deferred_records = 1;
	cases.push(("excess details", a));
	let mut a = complete.clone();
	a.details_committed_records = 0;
	a.unique_detail_systems = 0;
	cases.push(("missing details", a));
	let mut a = complete.clone();
	a.selected_records = 2;
	a.outside_records = 0;
	a.index_committed_records = 1;
	a.unique_index_systems = 1;
	a.failed_deferred_records = 2;
	a.index_failed_deferred_records = 1;
	a.detail_failed_deferred_records = 1;
	cases.push(("unselected-only failure without unselected record", a));
	let mut a = complete.clone();
	a.scanned_records = 3;
	a.selected_records = 2;
	a.outside_records = 0;
	a.invalid_unlocated_records = 1;
	a.details_committed_records = 0;
	a.unique_detail_systems = 0;
	a.failed_deferred_records = 2;
	a.index_failed_deferred_records = 1;
	a.detail_failed_deferred_records = 2;
	cases.push(("unlocated refusal attributed to selected record", a));
	let mut a = complete;
	a.selected_records = 2;
	a.outside_records = 0;
	a.index_committed_records = 0;
	a.unique_index_systems = 0;
	a.details_committed_records = 0;
	a.unique_detail_systems = 0;
	a.failed_deferred_records = 2;
	a.index_failed_deferred_records = 2;
	a.detail_failed_deferred_records = 2;
	a.duplicate_records = 2;
	cases.push(("no first known identity before duplicate", a));
	let mut accepted = Vec::new();
	for (name, a) in cases {
		a.validate()?; // These are valid generic staged accounting, not full runs.
		let r = receipt(a)?; // Matching EOF/complete columns and witness counts.
		if project(&r, World::Live, false).is_ok() {
			accepted.push(name);
		}
	}
	println!("infeasible combined outcomes accepted: {accepted:?}");
	ensure!(
		accepted.is_empty(),
		"infeasible source outcome accounting reached coverage projection"
	);
	Ok(())
}

#[test]
fn unsupported_software_is_not_interpreted_as_combined_source_accounting() -> Result<()> {
	let a = Accounting {
		scanned_records: 1,
		selected_records: 1,
		index_committed_records: 1,
		unique_index_systems: 1,
		..Default::default()
	};
	let mut r = receipt(a)?;
	r.binding.stage_contract = "older-staged-protocol".into();
	r.binding_hash = semantic_hash(&r.binding)?;
	assert!(!compatible(&r.binding));
	assert!(project(&r, World::Live, false)?.is_none());
	Ok(())
}

#[test]
fn pinned_fingerprints_match_recorded_revisions() -> anyhow::Result<()> {
	assert_eq!(
		parser_sha256(),
		"b0bbce8795f1a890afd30cef1e9fa003144f1ce76c9c6950fc51b2cf91f29e75"
	);
	assert_eq!(
		import_protocol::fingerprint()?,
		"794ed2fce1ae507d255f2bd23af79d71715a15baf5ed0249f2b9b758e030bba1"
	);
	assert_eq!(
		import_protocol::adapter_fingerprint()?,
		"e9d3c6569d6bf64f565e24b310c7809797f4bb39573be92016615f9db42154b5"
	);
	Ok(())
}
