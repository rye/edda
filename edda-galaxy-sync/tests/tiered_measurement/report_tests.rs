use super::*;
use std::io::Write;
fn verified() -> Result<Value> {
	let owned = tempfile::tempdir()?;
	let source = owned.path().join("synthetic.gz");
	let dest = owned.path().join("report.json");
	let raw = json!((1..=4).map(synthetic_header).collect::<Vec<_>>());
	let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	gz.write_all(&serde_json::to_vec(&raw)?)?;
	let bytes = gz.finish()?;
	std::fs::write(&source, &bytes)?;
	preflight::run(&preflight::Args {
		source,
		report: dest.clone(),
		expected_length: bytes.len() as u64,
		expected_sha256: format!("{:x}", Sha256::digest(&bytes)),
		report_bound: 1024 * 1024,
		record_bound: 4096,
		sample_policy: preflight::SamplePolicy::HashRanked,
		max_samples: 4,
		sample_byte_bound: 128 * 1024,
		index_max_samples: 4,
		index_sample_byte_bound: 128 * 1024,
		progress_seconds: 30,
		progress_records: 1_000_000,
	})?;
	Ok(serde_json::from_slice(&std::fs::read(dest)?)?)
}
#[test]
fn report_accepts_verified_claims_without_opening_source_paths() -> Result<()> {
	let mut value = verified()?;
	value["source"] = json!("/nonexistent/never-open-source-or-artifact");
	value["whole_sampling"]["extra_payload"] = json!("must not escape to aggregate");
	let bytes = serde_json::to_vec(&value)?;
	let samples = report::validate(&bytes)?;
	ensure!(
		samples.headers.len() == 4 && samples.whole.len() == 4,
		"sample consumption"
	);
	ensure!(
		!serde_json::to_string(&samples.summary)?.contains("must not escape"),
		"unsanitized aggregate"
	);
	let temp = tempfile::tempdir()?;
	let path = temp.path().join("existing-report.json");
	std::fs::write(&path, bytes)?;
	report::load(&path)?;
	Ok(())
}
#[test]
fn report_rejects_partial_tampered_and_incompatible_evidence() -> Result<()> {
	let base = verified()?;
	let mut cases = Vec::new();
	for field in [
		"integrity_verified",
		"parser_eof",
		"gzip_eof",
		"compressed_eof",
		"identity_verified",
	] {
		let mut v = base.clone();
		v[field] = json!(false);
		cases.push(v);
	}
	for field in [
		"report_version",
		"contract",
		"contract_fingerprint",
		"classifier",
		"parser",
		"transformation",
		"compressed_sha256_of_read_bytes",
	] {
		let mut v = base.clone();
		v[field] = json!("mismatch");
		cases.push(v);
	}
	for (pointer, bad) in [
		("/samples/0/raw_record_utf8", json!("tampered")),
		("/samples/0/record/original_object_bytes", json!(1)),
		(
			"/samples/0/record/original_object_sha256",
			json!("0".repeat(64)),
		),
		("/samples/0/record/ordinal", json!(0)),
		("/samples/0/record/ordinal", json!(99999)),
		("/index_samples/0/source_header/name", json!(null)),
		(
			"/index_samples/0/record/original_object_sha256",
			json!("bad"),
		),
		("/final_path_identity/inode", json!(0)),
		("/counts/selected", json!(0)),
		("/counts/index_projection_eligible", json!(0)),
		("/max_samples", json!(129)),
		("/index_max_samples", json!(10001)),
		("/report_bound", json!(16 * 1024 * 1024 + 1)),
		("/sample_byte_bound", json!(u64::MAX)),
		("/record_bound", json!(1)),
		("/whole_sampling/retained_encoded_row_bytes", json!(0)),
	] {
		let mut v = base.clone();
		*v.pointer_mut(pointer).context("fixture pointer")? = bad;
		cases.push(v);
	}
	for pointer in [
		"/whole_sampling/candidates",
		"/whole_sampling/excluded_rank_original_record_bytes",
		"/counts/original_object_bytes",
		"/counts/selected_original_object_bytes",
	] {
		let mut v = base.clone();
		*v.pointer_mut(pointer).context("fixture byte statistic")? = json!(u64::MAX);
		cases.push(v);
	}
	let mut v = base.clone();
	v["index_samples"][0]["source_header"]["name"] = json!("valid but tampered name");
	cases.push(v);
	let mut v = base.clone();
	v["index_samples"][0]["source_header"]["bodies"] = json!([]);
	cases.push(v);
	let mut v = base.clone();
	v["samples"].as_array_mut().unwrap().swap(0, 1);
	cases.push(v);
	for v in cases {
		ensure!(
			report::validate(&serde_json::to_vec(&v)?).is_err(),
			"tampered report accepted"
		);
	}
	ensure!(report::validate(b"{}").is_err(), "empty report accepted");
	ensure!(
		report::validate(br#"{"integrity_verified":true,"integrity_verified":false}"#).is_err(),
		"duplicate keys accepted"
	);
	Ok(())
}
#[test]
fn report_rejects_oversized_files_before_decode() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let path = owned.path().join("oversized-report.json");
	std::fs::File::create(&path)?.set_len(report::MAX_REPORT as u64 + 1)?;
	ensure!(report::load(&path).is_err(), "oversized report accepted");
	Ok(())
}

#[test]
fn headers_only_preserves_admission_without_decoding_whole_values() -> Result<()> {
	let value = verified()?;
	let bytes = serde_json::to_vec(&value)?;
	let whole = report::validate(&bytes)?;
	assert_eq!(whole.whole.len(), 4);
	let headers = report::validate_headers_only(&bytes, 10000)?;
	assert_eq!(headers.whole, [] as [serde_json::Value; 0]);
	assert_eq!(headers.headers.len(), 4);
	assert_eq!(headers.artifact_sha256, whole.artifact_sha256);
	assert!(
		headers.summary["correspondence_scope"]
			.as_str()
			.unwrap()
			.contains("not re-established")
	);
	assert_eq!(report::validate_headers_only(&bytes, 2)?.headers.len(), 2);
	for n in [0, 10001] {
		assert!(report::validate_headers_only(&bytes, n).is_err());
	}
	for pointer in [
		"/counts/selected",
		"/index_sampling/retained",
		"/whole_sampling/retained_encoded_row_bytes",
	] {
		let mut bad = value.clone();
		*bad.pointer_mut(pointer).unwrap() = json!(u64::MAX);
		assert!(report::validate_headers_only(&serde_json::to_vec(&bad)?, 10000).is_err());
	}
	let mut mismatch = value.clone();
	let digest = mismatch["index_samples"][0]["record"]["original_object_sha256"]
		.as_str()
		.unwrap();
	let mut changed = digest.as_bytes().to_vec();
	changed[63] = if changed[63] == b'0' { b'1' } else { b'0' };
	mismatch["index_samples"][0]["record"]["original_object_sha256"] =
		json!(String::from_utf8(changed)?);
	let error = report::validate_headers_only(&serde_json::to_vec(&mismatch)?, 10000)
		.err()
		.context("mismatched shared witness accepted")?;
	assert!(
		error
			.to_string()
			.contains("conflicting shared record witness")
	);
	Ok(())
}
