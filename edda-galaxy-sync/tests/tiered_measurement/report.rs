use super::*;
use std::{fs::File, io::Read};
pub const MAX_REPORT: usize = 16 * 1024 * 1024;

pub struct Witnessed {
	pub raw: Value,
	pub digest: String,
}
pub struct Samples {
	pub artifact_sha256: String,
	pub headers: Vec<Witnessed>,
	pub whole: Vec<Value>,
	pub summary: Value,
}
fn number(v: &Value, key: &str) -> Result<u64> {
	v[key].as_u64().context("missing report integer")
}
fn sha(s: &str) -> bool {
	s.len() == 64
		&& s.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn meta(v: &Value, scanned: u64, record_bound: u64) -> Result<(u64, String, u64)> {
	let m = &v["record"];
	let ordinal = number(m, "ordinal")?;
	let size = number(m, "original_object_bytes")?;
	let digest = m["original_object_sha256"]
		.as_str()
		.context("missing record digest")?;
	ensure!(
		ordinal > 0 && ordinal <= scanned && size > 0 && size <= record_bound && sha(digest),
		"invalid record witness"
	);
	Ok((ordinal, digest.into(), size))
}
/// # Errors
/// Returns an error for an unreadable, oversized, or invalid report.
pub fn load(path: &std::path::Path) -> Result<Samples> {
	// This is the ONLY optional external file read. Never follow report source paths.
	let file = File::open(path)?;
	ensure!(
		file.metadata()?.is_file() && file.metadata()?.len() <= MAX_REPORT as u64,
		"report file bound/type"
	);
	let mut bytes = Vec::new();
	file.take(MAX_REPORT as u64 + 1).read_to_end(&mut bytes)?;
	validate(&bytes)
}
/// # Errors
/// Returns an error if the report metadata or enclosed records violate the fixture contract.
pub fn validate(bytes: &[u8]) -> Result<Samples> {
	validate_mode(bytes, 1000, true)
}
/// Header-only measurement admission. Raw sample hashes/statistics still verify,
/// but unused whole values and their semantic/header correspondence are not read.
///
/// # Errors
/// Returns an error if the header-only report exceeds its bound or its evidence is inconsistent.
pub fn validate_headers_only(bytes: &[u8], maximum: usize) -> Result<Samples> {
	ensure!(
		(1..=10000).contains(&maximum),
		"header measurement count bound"
	);
	validate_mode(bytes, maximum, false)
}
#[expect(
	clippy::too_many_lines,
	reason = "the measurement fixture validates interdependent counts, bounds and record evidence as one proof"
)]
fn validate_mode(bytes: &[u8], maximum: usize, collect_whole: bool) -> Result<Samples> {
	ensure!(bytes.len() <= MAX_REPORT, "report byte bound");
	let v = edda_sources::parse_public_json_record(bytes, MAX_REPORT)?;
	let fingerprint = contract_fingerprint()?;
	for field in [
		"integrity_verified",
		"parser_eof",
		"gzip_eof",
		"compressed_eof",
		"identity_verified",
	] {
		ensure!(v[field] == true, "unverified/partial preflight report");
	}
	for (field, expected) in [
		("report_version", "galaxy-preflight-v2"),
		("contract", VERSION),
		("classifier", CLASSIFIER),
		("parser", parser::VERSION),
		("transformation", SPANSH_TRANSFORMATION),
		("contract_fingerprint", fingerprint.as_str()),
	] {
		ensure!(
			v[field].as_str() == Some(expected),
			"preflight version/fingerprint mismatch"
		);
	}
	ensure!(
		v["world"] == "live"
			&& v["index_scope"] == "dump-wide"
			&& v["detail_selection"] == "region-18",
		"report scope mismatch"
	);
	let expected = v["expected_sha256"]
		.as_str()
		.context("artifact SHA missing")?;
	ensure!(
		sha(expected) && v["compressed_sha256_of_read_bytes"] == expected,
		"artifact SHA claim mismatch"
	);
	ensure!(
		number(&v, "expected_length")? == number(&v, "compressed_bytes_read")?,
		"artifact length mismatch"
	);
	let identity = &v["initial_identity"];
	for key in [
		"device",
		"inode",
		"links",
		"logical_bytes",
		"allocated_bytes",
	] {
		number(identity, key)?;
	}
	for key in ["mtime", "ctime"] {
		ensure!(
			identity[key]
				.as_array()
				.is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_i64)),
			"invalid identity timestamps"
		);
	}
	ensure!(
		*identity == v["final_descriptor_identity"]
			&& *identity == v["final_path_identity"]
			&& number(identity, "logical_bytes")? == number(&v, "expected_length")?,
		"identity claims differ"
	);
	let bound = number(&v, "report_bound")?;
	let record_bound = number(&v, "record_bound")?;
	ensure!(
		(65536..=MAX_REPORT as u64).contains(&bound)
			&& bytes.len() as u64 <= bound
			&& (1..=64 * 1024 * 1024).contains(&record_bound),
		"report/parser bounds invalid"
	);
	let whole_budget = number(&v, "sample_byte_bound")?;
	let index_budget = number(&v, "index_sample_byte_bound")?;
	ensure!(
		whole_budget
			.checked_add(index_budget)
			.is_some_and(|n| n <= bound - 65536),
		"combined sample allowance"
	);
	let c = &v["counts"];
	let scanned = number(c, "scanned")?;
	ensure!(
		number(c, "selected")?
			.checked_add(number(c, "outside")?)
			.and_then(|n| n.checked_add(number(c, "invalid_unlocated").ok()?))
			== Some(scanned),
		"coordinate count partition"
	);
	ensure!(
		number(c, "index_projection_eligible")?
			.checked_add(number(c, "index_projection_rejected")?)
			== Some(scanned),
		"index count partition"
	);
	ensure!(
		number(c, "outside_unclassified")? <= number(c, "outside")?
			&& number(c, "regional_index_eligible_details_unverified")? <= number(c, "selected")?,
		"subset count mismatch"
	);
	ensure!(
		["HashRanked", "FirstSelected", "None"].contains(
			&v["sample_policy"]
				.as_str()
				.context("sample policy missing")?
		),
		"unknown selection policy"
	);
	let original = number(c, "original_object_bytes")?;
	ensure!(
		number(c, "selected_original_object_bytes")? <= original
			&& original <= number(&v, "decompressed_bytes")?,
		"original/decompressed byte accounting mismatch"
	);
	ensure!(
		u128::from(original) <= u128::from(scanned) * u128::from(record_bound),
		"original record bytes exceed parser allowance"
	);
	let mut headers = Vec::new();
	let mut whole = Vec::new();
	let mut raw_ordinals = BTreeMap::new();
	let mut shared = BTreeMap::<u64, (String, u64)>::new();
	for (field, limit, budget, max_count, stats_name) in [
		(
			"samples",
			128,
			whole_budget,
			number(&v, "max_samples")?,
			"whole_sampling",
		),
		(
			"index_samples",
			10000,
			index_budget,
			number(&v, "index_max_samples")?,
			"index_sampling",
		),
	] {
		let rows = v[field].as_array().context("sample array missing")?;
		let candidates = if field == "samples" {
			if v["sample_policy"] == "None" {
				0
			} else {
				number(c, "selected")?
			}
		} else {
			number(c, "index_projection_eligible")?
		};
		ensure!(
			number(&v[stats_name], "candidates")? == candidates,
			"sampling candidate count mismatch"
		);
		ensure!(
			max_count <= limit && rows.len() as u64 <= max_count,
			"sample count exceeds declared cap"
		);
		let slot = budget.checked_div(max_count).unwrap_or(0).saturating_sub(1);
		let mut ordinals = BTreeSet::new();
		let mut prior = None;
		let mut encoded = 0u64;
		let mut original = 0u64;
		for row in rows {
			let (ordinal, digest, size) = meta(row, scanned, record_bound)?;
			ensure!(ordinals.insert(ordinal), "duplicate sample ordinal");
			if let Some(previous) = shared.insert(ordinal, (digest.clone(), size)) {
				ensure!(
					previous == (digest.clone(), size),
					"conflicting shared record witness"
				);
			}
			let row_bytes = serde_json::to_vec(row)?.len() as u64;
			ensure!(row_bytes <= slot, "encoded sample slot exceeded");
			encoded += row_bytes;
			original += size;
			let rank = if field == "samples" && v["sample_policy"] == "FirstSelected" {
				(String::new(), ordinal)
			} else {
				(digest.clone(), ordinal)
			};
			ensure!(
				prior.as_ref().is_none_or(|p| p < &rank),
				"sample rank order invalid"
			);
			prior = Some(rank);
			if field == "samples" {
				ensure!(
					v["sample_policy"] != "None",
					"disabled policy retained whole records"
				);
				let raw = row["raw_record_utf8"]
					.as_str()
					.context("raw UTF8 record missing")?;
				ensure!(
					raw.len() as u64 == size
						&& format!("{:x}", Sha256::digest(raw.as_bytes())) == digest,
					"whole-record bytes/SHA mismatch"
				);
				ensure!(
					raw.starts_with('{') && raw.ends_with('}'),
					"raw object boundary mismatch"
				);
				if collect_whole {
					let value = edda_sources::parse_public_json_record(
						raw.as_bytes(),
						usize::try_from(record_bound).expect("bounded fixture value"),
					)?;
					let position: PositionLy = serde_json::from_value(value["coords"].clone())?;
					ticks(position)?;
					ensure!(
						region(position) == Some(18),
						"whole record outside region 18"
					);
					raw_ordinals.insert(ordinal, whole.len());
					whole.push(value);
				}
			} else {
				let header = &row["source_header"];
				ensure!(
					header
						.as_object()
						.context("header object missing")?
						.keys()
						.all(|k| ["id64", "name", "coords", "date", "timestamps"]
							.contains(&k.as_str())),
					"header is not narrow"
				);
				if let Some(clocks) = header.get("timestamps") {
					ensure!(
						clocks
							.as_object()
							.context("header clocks object")?
							.keys()
							.all(|k| ["name", "coords"].contains(&k.as_str())),
						"unexpected header clocks"
					);
				}
				if let Some(index) = raw_ordinals.get(&ordinal) {
					let raw = &whole[*index];
					let mut projected = serde_json::Map::new();
					for key in ["id64", "name", "coords", "date"] {
						if let Some(v) = raw.get(key) {
							projected.insert(key.into(), v.clone());
						}
					}
					let clocks: serde_json::Map<String, Value> = ["name", "coords"]
						.iter()
						.filter_map(|key| {
							raw["timestamps"]
								.get(*key)
								.map(|v| ((*key).into(), v.clone()))
						})
						.collect();
					if !clocks.is_empty() {
						projected.insert("timestamps".into(), clocks.into());
					}
					ensure!(
						*header == Value::Object(projected),
						"header differs from stored complete record"
					);
				}
				spansh_directory_with_raw_digest(header, World::Live, Some(expected), &digest)?;
				if headers.len() < maximum {
					headers.push(Witnessed {
						raw: header.clone(),
						digest,
					});
				}
			}
		}
		ensure!(
			encoded
				.checked_add(rows.len() as u64)
				.is_some_and(|n| n <= budget),
			"sample byte allowance exceeded"
		);
		let stats = &v[stats_name];
		ensure!(
			number(stats, "retained")? == rows.len() as u64
				&& number(stats, "encoded_slot_bytes")? == slot
				&& number(stats, "retained_encoded_row_bytes")? == encoded
				&& number(stats, "retained_original_record_bytes")? == original,
			"sample statistics mismatch"
		);
		ensure!(
			number(stats, "excluded_size_or_zero_allowance")?
				.checked_add(number(stats, "excluded_rank_or_count")?)
				.and_then(|n| n.checked_add(rows.len() as u64))
				== Some(number(stats, "candidates")?),
			"sample exclusion count partition"
		);
	}
	for field in ["whole_sampling", "index_sampling"] {
		let stats = &v[field];
		let accounted = number(stats, "excluded_size_original_record_bytes")?
			.checked_add(number(stats, "excluded_rank_original_record_bytes")?)
			.and_then(|n| n.checked_add(number(stats, "retained_original_record_bytes").ok()?));
		if field == "whole_sampling" && v["sample_policy"] != "None" {
			ensure!(
				accounted == Some(number(c, "selected_original_object_bytes")?),
				"regional sampling byte partition mismatch"
			);
		} else {
			ensure!(
				accounted.is_some_and(|n| n <= original),
				"sampling bytes exceed source objects"
			);
		}
	}
	let clean_stats = |field: &str| -> Result<Value> {
		let mut stats = serde_json::Map::new();
		for key in [
			"candidates",
			"excluded_size_or_zero_allowance",
			"excluded_size_original_record_bytes",
			"excluded_rank_or_count",
			"excluded_rank_original_record_bytes",
			"retained",
			"retained_original_record_bytes",
			"retained_encoded_row_bytes",
			"encoded_slot_bytes",
		] {
			stats.insert(key.into(), json!(number(&v[field], key)?));
		}
		Ok(stats.into())
	};
	let mut summary = json!({
		"origin":"verified-report-claims; no source artifact reopened or authenticated",
		"selection_policy":v["sample_policy"],"whole_exclusions":clean_stats("whole_sampling")?,"index_exclusions":clean_stats("index_sampling")?,
		"stored_index_rows":v["index_samples"].as_array().unwrap().len(),"limited_index_rows_used":headers.len(),
		"limited_whole_records_used":whole.len(),"report_sha256":format!("{:x}",Sha256::digest(bytes)),
		"limitations":["header complete-record digests cannot be independently recomputed without raw records","no representativeness or capacity forecast","all stored raw record digests checked; ordinal ranges/uniqueness checked but source ordinal authenticity not re-established"]
	});
	if !collect_whole {
		summary["validation_mode"] = json!("headers-only; whole values not decoded");
		summary["correspondence_scope"] = json!(
			"shared ordinal/digest/size agreement only; whole-record semantics, region and header correspondence not re-established; authenticate retained measurements with pinned report SHA"
		);
	}
	Ok(Samples {
		artifact_sha256: expected.into(),
		headers,
		whole,
		summary,
	})
}
