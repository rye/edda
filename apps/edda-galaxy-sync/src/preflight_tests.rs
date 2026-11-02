use super::*;

#[test]
fn framing_rejects_non_json_whitespace_before_between_and_after_records() {
	for raw in [
		b"\x0c[]".as_slice(),
		b"[\x0c{}]",
		b"[{},\x0c{}]",
		b"[{}\x0c,{}]",
		b"[]\x0c",
		b"[]\x0b",
	] {
		let (_, result, report) = fixture(&gzip(raw), |_| {});
		assert!(result.is_err(), "accepted {raw:?}");
		assert_ne!(report["integrity_verified"], true);
		assert_eq!(report["parser_eof"], false);
	}
	let (_, result, report) = fixture(&gzip(b" \t\r\n[ \t{} ,\r{}\n]\n"), |_| {});
	result.unwrap();
	assert_eq!(report["integrity_verified"], true);
}
use flate2::{Compression, write::GzEncoder};
fn gzip(raw: &[u8]) -> Vec<u8> {
	let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
	encoder.write_all(raw).unwrap();
	encoder.finish().unwrap()
}
fn fixture(bytes: &[u8], change: impl FnOnce(&mut Args)) -> (tempfile::TempDir, Result<()>, Value) {
	fixture_with_hook(bytes, change, |_| Ok(()))
}
fn fixture_with_hook(
	bytes: &[u8],
	change: impl FnOnce(&mut Args),
	hook: impl FnOnce(&Path) -> Result<()>,
) -> (tempfile::TempDir, Result<()>, Value) {
	let dir = tempfile::tempdir().unwrap();
	let source = dir.path().join("synthetic.gz");
	std::fs::write(&source, bytes).unwrap();
	let mut args = Args {
		source,
		expected_length: bytes.len() as u64,
		expected_sha256: format!("{:x}", Sha256::digest(bytes)),
		report: dir.path().join("report.json"),
		report_bound: 128 * 1024,
		record_bound: 4096,
		sample_policy: SamplePolicy::FirstSelected,
		max_samples: 128,
		sample_byte_bound: 64 * 1024,
		index_max_samples: 0,
		index_sample_byte_bound: 0,
		progress_seconds: 30,
		progress_records: 1_000_000,
	};
	change(&mut args);
	let dest = args.report.clone();
	let result = run_with_hook(args, hook);
	let report = std::fs::read(&dest)
		.ok()
		.and_then(|b| serde_json::from_slice(&b).ok())
		.unwrap_or(Value::Null);
	(dir, result, report)
}
const OBJECT: &str =
	r#"{ "id64":1, "name":"Synthetic", "coords":{"x":0,"y":0,"z":0}, "bodies":[{"broken":true}] }"#;
#[test]
fn measured_bytes_hash_and_narrow_samples() {
	let raw = format!("[ \n{OBJECT}, {OBJECT} ]\n");
	let (dir, result, report) = fixture(&gzip(raw.as_bytes()), |_| {});
	result.unwrap();
	assert_eq!(report["counts"]["selected"], 2);
	assert_eq!(
		report["counts"]["selected_original_object_bytes"],
		OBJECT.len() * 2
	);
	assert_eq!(report["decompressed_bytes"], raw.len());
	assert_eq!(
		report["samples"][0]["record"]["original_object_sha256"],
		format!("{:x}", Sha256::digest(OBJECT.as_bytes()))
	);
	assert_eq!(report["integrity_verified"], true);
	assert!(
		report["duplicates"]
			.as_str()
			.unwrap()
			.starts_with("unverified")
	);
	let before = std::fs::read(dir.path().join("report.json")).unwrap();
	let mut args = Args::try_parse_from([
		"preflight",
		"--source",
		dir.path().join("synthetic.gz").to_str().unwrap(),
		"--expected-length",
		"1",
		"--expected-sha256",
		&"a".repeat(64),
		"--report",
		dir.path().join("report.json").to_str().unwrap(),
		"--report-bound",
		"65536",
		"--record-bound",
		"4096",
		"--sample-policy",
		"none",
		"--max-samples",
		"0",
		"--sample-byte-bound",
		"0",
	])
	.unwrap();
	args.expected_length = 0;
	assert!(run(args).is_err());
	assert_eq!(
		before,
		std::fs::read(dir.path().join("report.json")).unwrap()
	);
}
#[test]
fn corruption_eof_and_trailing_data_produce_partial_evidence() {
	let good = gzip(format!("[{OBJECT}]").as_bytes());
	let mut bad_crc = good.clone();
	let n = bad_crc.len();
	bad_crc[n - 8] ^= 1;
	let mut trailing = good.clone();
	trailing.extend_from_slice(b"junk");
	let mut member = good.clone();
	member.extend_from_slice(&gzip(b"[]"));
	for bytes in [
		bad_crc,
		good[..good.len() - 4].to_vec(),
		gzip(format!("[{OBJECT}").as_bytes()),
		gzip(format!("[{OBJECT}]x").as_bytes()),
		trailing,
		member,
	] {
		let (_, result, report) = fixture(&bytes, |_| {});
		assert!(result.is_err());
		assert_eq!(report["integrity_verified"], false);
		assert!(report["failure"].is_string());
		assert!(report["compressed_bytes_read"].is_u64());
	}
}
#[test]
fn bounds_and_partial_record_accounting() {
	let raw = format!("[{OBJECT},{OBJECT}]");
	let (_, result, report) = fixture(&gzip(raw.as_bytes()), |a| a.record_bound = 10);
	assert!(result.is_err());
	assert_eq!(report["counts"]["scanned"], 0);
	let (_, result, report) = fixture(&gzip(raw.as_bytes()), |a| a.sample_byte_bound = 1);
	result.unwrap();
	assert_eq!(report["samples"], json!([]));
	let (_, result, report) = fixture(&gzip(raw.as_bytes()), |a| {
		a.expected_sha256 = "0".repeat(64)
	});
	assert!(result.is_err());
	assert_eq!(report["parser_eof"], true);
	let (_, result, _) = fixture(&gzip(b"[]"), |a| a.report_bound = MAX_REPORT + 1);
	assert!(result.is_err());
	let many = format!("[{}]", vec![OBJECT; 256].join(","));
	let (dir, result, report) = fixture(&gzip(many.as_bytes()), |_| {});
	result.unwrap();
	assert_eq!(report["samples"].as_array().unwrap().len(), 128);
	assert!(
		std::fs::metadata(dir.path().join("report.json"))
			.unwrap()
			.len()
			<= 128 * 1024
	);
}
#[test]
fn classifier_vectors_invalid_coordinates_and_exceptions() {
	let vectors: Value = serde_json::from_str(include_str!(
		"../../../crates/edda-galaxy-contract/tests/fixtures/rules.json"
	))
	.unwrap();
	let records: Vec<_> = vectors["regions"].as_array().unwrap().iter().enumerate().map(|(i,v)|json!({"id64":i,"name":"Synthetic","coords":{"x":v["xyz"][0],"y":v["xyz"][1],"z":v["xyz"][2]}})).collect();
	let (_, result, report) = fixture(&gzip(&serde_json::to_vec(&records).unwrap()), |_| {});
	result.unwrap();
	assert_eq!(
		report["counts"]["selected"],
		vectors["regions"]
			.as_array()
			.unwrap()
			.iter()
			.filter(|v| v["region"] == 18)
			.count()
	);
	let (_,result,report) = fixture(&gzip(br#"[{"id64":1,"name":"x","coords":null},{"id64":"01","name":"x","coords":{"x":0,"y":0,"z":0}}]"#), |_|{});
	result.unwrap();
	assert_eq!(report["counts"]["invalid_unlocated"], 1);
	assert_eq!(report["counts"]["index_projection_rejected"], 2);
}

#[test]
fn whole_pass_ranking_and_independent_narrow_headers() {
	let records: Vec<String> = (0..100).map(|id|format!(r#"{{ "id64":{id},"name":"Synthetic-{id}","coords":{{"x":0,"y":0,"z":0}},"bodies":[{{"broken":true}}] }}"#)).collect();
	let scan = |records: &[String]| {
		let (_, result, report) =
			fixture(&gzip(format!("[{}]", records.join(",")).as_bytes()), |a| {
				a.sample_policy = SamplePolicy::HashRanked;
				a.max_samples = 5;
				a.sample_byte_bound = 8192;
				a.index_max_samples = 12;
				a.index_sample_byte_bound = 16384;
			});
		result.unwrap();
		report
	};
	let forward = scan(&records);
	let backward = scan(&records.iter().cloned().rev().collect::<Vec<_>>());
	let digests = |r: &Value, key: &str| {
		r[key]
			.as_array()
			.unwrap()
			.iter()
			.map(|v| {
				v["record"]["original_object_sha256"]
					.as_str()
					.unwrap()
					.to_owned()
			})
			.collect::<Vec<_>>()
	};
	assert_eq!(digests(&forward, "samples"), digests(&backward, "samples"));
	assert_eq!(
		digests(&forward, "index_samples"),
		digests(&backward, "index_samples")
	);
	let mut expected: Vec<_> = records
		.iter()
		.map(|r| format!("{:x}", Sha256::digest(r.as_bytes())))
		.collect();
	expected.sort();
	assert_eq!(digests(&forward, "samples"), expected[..5]);
	assert_eq!(digests(&forward, "index_samples"), expected[..12]);
	assert!(
		forward["samples"]
			.as_array()
			.unwrap()
			.iter()
			.any(|r| r["record"]["ordinal"].as_u64().unwrap() > 5)
	);
	assert_eq!(forward["whole_sampling"]["excluded_rank_or_count"], 95);
	let stats = &forward["whole_sampling"];
	assert_eq!(
		stats["retained_original_record_bytes"].as_u64().unwrap()
			+ stats["excluded_rank_original_record_bytes"]
				.as_u64()
				.unwrap(),
		records.iter().map(|r| r.len() as u64).sum::<u64>()
	);
	for row in forward["samples"].as_array().unwrap() {
		let raw = row["raw_record_utf8"].as_str().unwrap();
		assert!(records.iter().any(|v| v == raw));
		assert_eq!(row["record"]["original_object_bytes"], raw.len());
	}
	for row in forward["index_samples"].as_array().unwrap() {
		assert!(row.get("raw_record_utf8").is_none());
		assert!(row["source_header"].get("bodies").is_none());
		assert!(row["record"]["ordinal"].is_u64());
	}
}

#[test]
fn coordinate_partition_does_not_depend_on_header_or_map_coverage() {
	let records = [
		r#"{"id64":"bad","name":"x","coords":{"x":0,"y":0,"z":0}}"#,
		r#"{"id64":1,"name":null,"coords":{"x":0,"y":0,"z":0}}"#,
		r#"{"id64":2,"name":"x","coords":{"x":200000,"y":0,"z":0}}"#,
		r#"{"id64":3,"name":"x","coords":null}"#,
		r#"{"id64":4,"name":"x","coords":{"x":0,"y":0,"z":0},"date":"bad"}"#,
		r#"{"id64":5,"name":"x","coords":{"x":0,"y":0,"z":0},"bodies":[{"broken":true}]}"#,
	];
	let (_, result, report) = fixture(&gzip(format!("[{}]", records.join(",")).as_bytes()), |a| {
		a.sample_byte_bound = 48 * 1024;
		a.index_max_samples = 10;
		a.index_sample_byte_bound = 16384;
		a.sample_policy = SamplePolicy::HashRanked;
	});
	result.unwrap();
	let c = &report["counts"];
	assert_eq!(c["scanned"], 6);
	assert_eq!(c["selected"], 4);
	assert_eq!(c["outside"], 1);
	assert_eq!(c["outside_unclassified"], 1);
	assert_eq!(c["invalid_unlocated"], 1);
	assert_eq!(c["index_projection_eligible"], 2);
	assert_eq!(c["index_projection_rejected"], 4);
	assert_eq!(c["regional_index_eligible_details_unverified"], 1);
	assert_eq!(
		c["selected_original_object_bytes"],
		[0, 1, 4, 5]
			.iter()
			.map(|i| records[*i].len())
			.sum::<usize>()
	);
	assert_eq!(report["samples"].as_array().unwrap().len(), 4);
	assert_eq!(report["index_samples"].as_array().unwrap().len(), 2);
}

#[test]
fn concatenated_members_validate_one_combined_json_array_and_all_trailers() {
	let raw = format!("[{OBJECT}]");
	let split = raw.len() / 2;
	let mut members = gzip(&raw.as_bytes()[..split]);
	members.extend(gzip(&raw.as_bytes()[split..]));
	members.extend(gzip(b""));
	let (_, result, report) = fixture(&members, |_| {});
	result.unwrap();
	assert_eq!(report["gzip_eof"], true);
	assert_eq!(report["compressed_eof"], true);
	assert_eq!(report["decompressed_bytes"], raw.len());
	let mut broken = members.clone();
	let n = broken.len();
	broken[n - 8] ^= 1;
	let (_, result, report) = fixture(&broken, |_| {});
	assert!(result.is_err());
	assert_eq!(report["integrity_verified"], false);
	let (_, result, _) = fixture(&members[..members.len() - 3], |_| {});
	assert!(result.is_err());
	let mut extra = gzip(raw.as_bytes());
	extra.extend(gzip(b" trailing decoded data"));
	let (_, result, _) = fixture(&extra, |_| {});
	assert!(result.is_err());
}

#[test]
fn replaced_path_is_detected_even_with_identical_content() {
	let bytes = gzip(format!("[{OBJECT}]").as_bytes());
	let (_, result, report) = fixture_with_hook(
		&bytes,
		|_| {},
		|source| {
			let replacement = source.with_file_name("owned-replacement.gz");
			std::fs::write(&replacement, &bytes)?;
			std::fs::rename(replacement, source)?;
			Ok(())
		},
	);
	assert!(result.is_err());
	assert_eq!(report["identity_verified"], false);
	assert_eq!(report["parser_eof"], true);
	assert_ne!(
		report["initial_identity"]["inode"],
		report["final_path_identity"]["inode"]
	);
	assert_eq!(
		report["initial_identity"]["inode"],
		report["final_descriptor_identity"]["inode"]
	);
}

#[test]
fn byte_exclusions_combined_budgets_and_progress_are_bounded() {
	let raw = format!("[{}]", vec![OBJECT; 100].join(","));
	let (dir, result, report) = fixture(&gzip(raw.as_bytes()), |a| {
		a.sample_policy = SamplePolicy::HashRanked;
		a.max_samples = 128;
		a.sample_byte_bound = 128;
		a.index_max_samples = 10_000;
		a.index_sample_byte_bound = 1024;
		a.progress_records = 1;
	});
	result.unwrap();
	assert_eq!(
		report["whole_sampling"]["excluded_size_or_zero_allowance"],
		100
	);
	assert_eq!(
		report["index_sampling"]["excluded_size_or_zero_allowance"],
		100
	);
	assert_eq!(
		report["whole_sampling"]["excluded_size_original_record_bytes"],
		OBJECT.len() * 100
	);
	assert_eq!(report["progress"].as_array().unwrap().len(), 32);
	assert!(report["elapsed_millis"].is_u64());
	assert!(
		std::fs::metadata(dir.path().join("report.json"))
			.unwrap()
			.len()
			<= 128 * 1024
	);
	let (_, result, _) = fixture(&gzip(b"[]"), |a| {
		a.index_max_samples = 10001;
	});
	assert!(result.is_err());
	let (_, result, _) = fixture(&gzip(b"[]"), |a| {
		a.index_sample_byte_bound = MAX_REPORT;
	});
	assert!(result.is_err());
	let (_, result, _) = fixture(&gzip(b"[]"), |a| {
		a.index_sample_byte_bound = usize::MAX;
	});
	assert!(result.is_err());
}

#[test]
fn narrow_header_keeps_source_precision_and_exact_field_clocks() {
	let raw = r#"{"id64":"18446744073709551615","name":"x","coords":{"x":0.123456789012345678901,"y":0,"z":0},"date":"2026-01-01 00:00:00","timestamps":{"name":"2026-11-01 00:00:00","coords":null,"unrelated":"invalid"},"bodies":[{"invalid":true}]}"#;
	let (_, result, report) = fixture(&gzip(format!("[{raw}]").as_bytes()), |a| {
		a.sample_byte_bound = 0;
		a.max_samples = 0;
		a.sample_policy = SamplePolicy::None;
		a.index_max_samples = 1;
		a.index_sample_byte_bound = 8192;
	});
	result.unwrap();
	let sample = &report["index_samples"][0];
	let header = &sample["source_header"];
	assert!(header["timestamps"].get("unrelated").is_none());
	let value: Value = serde_json::from_str(raw).unwrap();
	let (expected, expected_evidence) = spansh_directory_with_raw_digest(
		&value,
		World::Live,
		None,
		sample["record"]["original_object_sha256"].as_str().unwrap(),
	)
	.unwrap();
	let (actual, evidence) = spansh_directory_with_raw_digest(
		header,
		World::Live,
		None,
		sample["record"]["original_object_sha256"].as_str().unwrap(),
	)
	.unwrap();
	assert_eq!(
		serde_json::to_value(expected).unwrap(),
		serde_json::to_value(actual).unwrap()
	);
	assert_eq!(
		serde_json::to_value(expected_evidence).unwrap(),
		serde_json::to_value(evidence).unwrap()
	);
}

#[test]
fn ten_thousand_header_cap_fits_the_shared_report_ceiling() {
	let raw = format!("[{}]", vec![OBJECT; 10_050].join(","));
	let (dir, result, report) = fixture(&gzip(raw.as_bytes()), |a| {
		a.report_bound = MAX_REPORT;
		a.sample_byte_bound = 0;
		a.max_samples = 0;
		a.sample_policy = SamplePolicy::None;
		a.index_max_samples = 10_000;
		a.index_sample_byte_bound = 4 * 1024 * 1024;
	});
	result.unwrap();
	assert_eq!(report["index_samples"].as_array().unwrap().len(), 10_000);
	assert_eq!(report["index_sampling"]["excluded_rank_or_count"], 50);
	assert!(
		std::fs::metadata(dir.path().join("report.json"))
			.unwrap()
			.len()
			<= MAX_REPORT as u64
	);
	assert!(
		report["duplicates"]
			.as_str()
			.unwrap()
			.starts_with("unverified")
	);
}
