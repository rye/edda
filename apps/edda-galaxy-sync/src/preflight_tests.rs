use super::*;
use flate2::{Compression, write::GzEncoder};
fn gzip(raw: &[u8]) -> Vec<u8> {
	let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
	encoder.write_all(raw).unwrap();
	encoder.finish().unwrap()
}
fn fixture(bytes: &[u8], change: impl FnOnce(&mut Args)) -> (tempfile::TempDir, Result<()>, Value) {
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
	};
	change(&mut args);
	let dest = args.report.clone();
	let result = run(args);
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
	assert_eq!(report["counts"]["exceptions"], 1);
}
