use anyhow::{Context, Result, ensure};
#[cfg(test)]
use edda_eddn::decompress;
use edda_galaxy::write_timing::{Phase, record};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{BufRead, Read};
use std::time::Instant;

/// Skip the verified, checkpointed prefix and deliver the remaining systems.
///
/// # Errors
/// Returns an error for malformed or oversized input, a read failure, or a callback failure.
pub fn array(
	r: &mut impl BufRead,
	max: usize,
	skip: u64,
	mut accept: impl FnMut(u64, Value) -> Result<()>,
) -> Result<u64> {
	scan_array_from(r, max, skip, |ordinal, value, _| accept(ordinal, value))
}

#[cfg(test)]
fn array_from(
	r: &mut impl BufRead,
	max: usize,
	skip: u64,
	mut accept: impl FnMut(RecordMetadata, Value) -> Result<()>,
) -> Result<u64> {
	scan_array_from(r, max, skip, |ordinal, value, raw| {
		accept(record_metadata(ordinal, raw), value)
	})
}

/// Deliver each decoded system and its original JSON object bytes.
///
/// # Errors
/// Returns an error for malformed or oversized input, a read failure, or a callback failure.
pub fn scan_array_from(
	r: &mut impl BufRead,
	max: usize,
	skip: u64,
	accept: impl FnMut(u64, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	if skip == 0 {
		return scan_array(r, max, accept);
	}
	check_array_bound(max)?;
	let mut offset = 0;
	let opener = token(r, &mut offset)?;
	ensure!(
		opener == Some(b'['),
		"expected array at byte {}",
		offset - u64::from(opener.is_some())
	);
	let mut next = token(r, &mut offset)?;
	if next == Some(b']') {
		ensure!(
			token(r, &mut offset)?.is_none(),
			"trailing data at byte {}",
			offset - 1
		);
		return Ok(0);
	}
	for ordinal in 1..=skip {
		let start = offset - u64::from(next.is_some());
		ensure!(
			next == Some(b'{'),
			"expected system object at record {ordinal}, byte {start}"
		);
		// Both framing paths end a record when the root object's delimiter closes.
		// Serde can reject its contents but cannot change that boundary. The import
		// checkpoint is keyed by artifact ID. Import checks the source identity
		// before reading and checks its SHA-256 before marking completion.
		// Each checkpointed record has already passed full JSON validation.
		skip_object(r, max, &mut offset)
			.with_context(|| format!("skipped record {ordinal} at byte {start}"))?;
		let separator = token(r, &mut offset)?;
		match separator {
			Some(b',') => next = token(r, &mut offset)?,
			Some(b']') => {
				ensure!(
					token(r, &mut offset)?.is_none(),
					"trailing data after record {ordinal} at byte {}",
					offset - 1
				);
				return Ok(ordinal);
			}
			_ => anyhow::bail!(
				"expected comma or closing array after record {ordinal} at byte {}",
				offset - u64::from(separator.is_some())
			),
		}
	}
	ensure!(
		next == Some(b'{'),
		"expected system object at record {}, byte {}",
		skip + 1,
		offset - u64::from(next.is_some()),
	);
	scan_array_tail(r, max, skip, next, &mut offset, accept)
}

fn token(r: &mut impl BufRead, offset: &mut u64) -> Result<Option<u8>> {
	loop {
		let bytes = r.fill_buf()?;
		if bytes.is_empty() {
			return Ok(None);
		}
		let next = bytes
			.iter()
			.position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
		let token = next.map(|i| bytes[i]);
		let consumed = next.map_or(bytes.len(), |i| i + 1);
		r.consume(consumed);
		*offset += consumed as u64;
		if token.is_some() {
			return Ok(token);
		}
	}
}

fn skip_object(r: &mut impl BufRead, max: usize, offset: &mut u64) -> Result<()> {
	// serde_json's recursion limit permits at most 127 nested containers,
	// including the root object. Keep the effective full-decoder limit.
	let mut stack = [(b'}', 0); 127];
	let mut depth = 1;
	let mut remaining = max - 1; // The opener was consumed by token.
	let mut quoted = false;
	let mut escaped = false;
	let mut keys = 0;
	while depth > 0 {
		let bytes = r.fill_buf()?;
		ensure!(!bytes.is_empty(), "truncated object");
		ensure!(remaining > 0, "record exceeds byte bound");
		let bytes = &bytes[..bytes.len().min(remaining)];
		let mut i = 0;
		while i < bytes.len() {
			if quoted {
				if escaped {
					i += 1;
					escaped = false;
					continue;
				}
				let Some(next) = bytes[i..].iter().position(|b| matches!(b, b'"' | b'\\')) else {
					i = bytes.len();
					break;
				};
				i += next;
				escaped = bytes[i] == b'\\';
				quoted = escaped;
			} else {
				let Some(next) = bytes[i..]
					.iter()
					.position(|b| matches!(b, b'"' | b'{' | b'}' | b'[' | b']' | b':'))
				else {
					i = bytes.len();
					break;
				};
				i += next;
				match bytes[i] {
					b'"' => quoted = true,
					b'{' | b'[' => {
						ensure!(depth < stack.len(), "nesting bound");
						stack[depth] = (if bytes[i] == b'{' { b'}' } else { b']' }, 0);
						depth += 1;
					}
					b':' => {
						// A colon outside a string counts once for the record and
						// for the current container.
						keys += 1;
						let object_keys = &mut stack[depth - 1].1;
						*object_keys += 1;
						ensure!(
							keys <= edda_sources::MAX_KEYS_PER_RECORD,
							"record key bound"
						);
						ensure!(
							*object_keys <= edda_sources::MAX_KEYS_PER_OBJECT,
							"object key bound"
						);
					}
					closing => {
						depth -= 1;
						ensure!(stack[depth].0 == closing, "mismatched delimiter");
						if depth == 0 {
							i += 1;
							break;
						}
					}
				}
			}
			i += 1;
		}
		r.consume(i);
		*offset += i as u64;
		remaining -= i;
	}
	Ok(())
}

fn check_array_bound(max: usize) -> Result<()> {
	ensure!(max > 0 && max <= 256 * 1024 * 1024, "invalid record bound");
	Ok(())
}

#[allow(dead_code)] // Consumed by standalone preflight; legacy importer keeps its binding.
pub const VERSION: &str = "strict-array-object-bytes-v2";

#[derive(Debug, Clone, serde::Serialize)]
pub struct RecordMetadata {
	pub ordinal: u64,
	/// Exact object bytes from opening { through closing }, excluding separators.
	pub original_object_bytes: u64,
	pub original_object_sha256: String,
}

#[allow(dead_code)] // Used by the tiered import and size estimation binaries.
/// # Errors
/// Returns an error for malformed or oversized input, a read failure, or a callback failure.
pub fn array_with_metadata(
	r: &mut impl BufRead,
	max: usize,
	mut accept: impl FnMut(RecordMetadata, Value) -> Result<()>,
) -> Result<u64> {
	array_with_raw_record(r, max, |meta, value, _| accept(meta, value))
}

/// Raw bytes are borrowed only for the callback and cover the complete object.
///
/// # Errors
/// Returns an error for malformed or oversized input, a read failure, or a callback failure.
#[allow(dead_code)] // Used by the preflight binary.
pub fn array_with_raw_record(
	r: &mut impl BufRead,
	max: usize,
	mut accept: impl FnMut(RecordMetadata, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	scan_array(r, max, |ordinal, value, raw| {
		accept(record_metadata(ordinal, raw), value, raw)
	})
}

fn record_metadata(ordinal: u64, raw: &[u8]) -> RecordMetadata {
	RecordMetadata {
		ordinal,
		original_object_bytes: raw.len() as u64,
		original_object_sha256: raw_record_digest(raw),
	}
}

#[must_use]
pub fn raw_record_digest(raw: &[u8]) -> String {
	format!("{:x}", Sha256::digest(raw))
}

fn scan_array(
	r: &mut impl BufRead,
	max: usize,
	accept: impl FnMut(u64, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	check_array_bound(max)?;
	let mut offset = 0;
	ensure!(token(r, &mut offset)? == Some(b'['), "expected array");
	let next = token(r, &mut offset)?;
	scan_array_tail(r, max, 0, next, &mut offset, accept)
}

fn scan_array_tail(
	r: &mut impl BufRead,
	max: usize,
	mut n: u64,
	mut next: Option<u8>,
	offset: &mut u64,
	mut accept: impl FnMut(u64, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	if next == Some(b']') {
		ensure!(token(r, offset)?.is_none(), "trailing data");
		return Ok(0);
	}
	let mut buf = Vec::new();
	loop {
		ensure!(next == Some(b'{'), "expected system object");
		read_object(r, max, &mut buf)?;
		*offset += buf.len() as u64 - 1;
		n += 1;
		accept(n, decode_record(&buf, max)?, &buf)?;
		match token(r, offset)? {
			Some(b',') => next = token(r, offset)?,
			Some(b']') => break,
			_ => anyhow::bail!("expected comma or closing array"),
		}
	}
	ensure!(token(r, offset)?.is_none(), "trailing data");
	Ok(n)
}

fn read_object(r: &mut impl BufRead, max: usize, buf: &mut Vec<u8>) -> Result<()> {
	buf.clear();
	buf.push(b'{');
	let mut stack = [b'}'; 128];
	let mut depth = 1;
	let mut quoted = false;
	let mut escaped = false;
	while depth > 0 {
		let bytes = r.fill_buf()?;
		ensure!(!bytes.is_empty(), "truncated object");
		let remaining = max - buf.len();
		if remaining == 0 {
			r.consume(1);
			anyhow::bail!("record exceeds byte bound");
		}
		let bytes = &bytes[..bytes.len().min(remaining)];
		let mut i = 0;
		while i < bytes.len() {
			if quoted {
				if escaped {
					i += 1;
					escaped = false;
					continue;
				}
				let Some(next) = memchr::memchr2(b'"', b'\\', &bytes[i..]) else {
					i = bytes.len();
					break;
				};
				i += next;
				escaped = bytes[i] == b'\\';
				quoted = escaped;
			} else {
				match bytes[i] {
					b'"' => quoted = true,
					b'{' | b'[' => {
						if depth == stack.len() {
							r.consume(i + 1);
							anyhow::bail!("nesting bound");
						}
						stack[depth] = if bytes[i] == b'{' { b'}' } else { b']' };
						depth += 1;
					}
					b'}' | b']' => {
						depth -= 1;
						if stack[depth] != bytes[i] {
							r.consume(i + 1);
							anyhow::bail!("mismatched delimiter");
						}
						if depth == 0 {
							i += 1;
							break;
						}
					}
					_ => {}
				}
			}
			i += 1;
		}
		buf.extend_from_slice(&bytes[..i]);
		r.consume(i);
	}
	Ok(())
}

/// # Errors
/// Returns an error for malformed or oversized JSON lines, a read failure, or a callback failure.
pub fn lines(
	r: &mut impl BufRead,
	max: usize,
	mut accept: impl FnMut(u64, Value) -> Result<()>,
) -> Result<u64> {
	raw_lines(r, max, |n, value, _| accept(n, value))
}

/// Like [`lines`], and also deliver the bytes of each line.
///
/// # Errors
/// As for [`lines`].
pub fn raw_lines(
	r: &mut impl BufRead,
	max: usize,
	mut accept: impl FnMut(u64, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	let mut n = 0;
	loop {
		let mut buf = Vec::new();
		let read = r.take(max as u64 + 1).read_until(b'\n', &mut buf)?;
		if read == 0 {
			break;
		}
		ensure!(buf.len() <= max, "archive line bound");
		if buf
			.iter()
			.all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
		{
			continue;
		}
		n += 1;
		accept(n, decode_record(&buf, max)?, &buf)?;
	}
	Ok(n)
}
fn decode_record(bytes: &[u8], max: usize) -> Result<Value> {
	let start = Instant::now();
	let result = edda_sources::parse_public_json_record(bytes, max);
	record(Phase::Decode, start, &result, |_| 0);
	result
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	use std::io::BufReader;

	fn check_resume_suffixes(input: &str, records: &[&str]) -> Result<()> {
		let mut full = Vec::new();
		let total = array_with_raw_record(&mut input.as_bytes(), 4096, |meta, value, raw| {
			let ordinal = full.len() + 1;
			assert_eq!(meta.ordinal, ordinal as u64);
			assert_eq!(raw, records[ordinal - 1].as_bytes());
			full.push((meta.ordinal, value));
			Ok(())
		})?;
		assert_eq!(total, records.len() as u64);
		for (skip, capacity) in
			(0..=records.len() + 1).flat_map(|skip| [1, 7, 8192].map(|size| (skip, size)))
		{
			let mut resumed = Vec::new();
			assert_eq!(
				array(
					&mut BufReader::with_capacity(capacity, input.as_bytes()),
					4096,
					skip as u64,
					|ordinal, value| {
						resumed.push((ordinal, value));
						Ok(())
					}
				)?,
				total,
			);
			assert_eq!(resumed, full[skip.min(records.len())..]);
		}
		Ok(())
	}

	#[test]
	fn resume_preserves_raw_boundaries_and_absolute_ordinals() -> Result<()> {
		check_resume_suffixes(" \t[\n ] \r\n", &[])?;
		check_resume_suffixes("[ {} ]", &["{}"])?;
		let records = [
			r#"{"bodies":[{"name":"[ ] { } , \" \\ \u005d \ud83d\ude00","values":[-1.5e+2,null,true,false]}]}"#,
			"{\t\n\"name\" : \"☀\", \"id64\":18446744073709551615}",
			r#"{"\u006b": {"k": []}, "n": 1e9999}"#,
		];
		let input = format!(" \n [\r\n{} \t] \r\n", records.join(" \r,\t\n"));
		check_resume_suffixes(&input, &records)
	}

	#[test]
	#[expect(
		clippy::cast_precision_loss,
		reason = "generated floating-point values exercise both parser paths with identical input"
	)]
	fn generated_json_resumes_at_each_checkpoint() -> Result<()> {
		let mut state = 0x75f9_2026_94f3_1771;
		let records = (0..48)
			.map(|n| {
				let bits = sample(&mut state);
				let mut value = json!([
					n,
					bits as f64 / 7.0,
					format!(
						"{}\")[]{{}}😀,",
						"\\".repeat(usize::try_from(bits % 12).expect("at most eleven"))
					),
				]);
				for depth in 0..bits % 14 {
					value = match (bits >> depth) & 1 {
						0 => json!([false, null, value]),
						_ => json!({format!("key : {{ {depth}"): value}),
					};
				}
				let whitespace =
					["", " ", "\r\n", "\t"][usize::try_from(bits % 4).expect("at most three")];
				format!(
					r#"{{{whitespace}"ordinal":{n}, "nested":{value}, "escaped":"\uD83D\uDE00"}}"#
				)
			})
			.collect::<Vec<_>>();
		let input = format!("[{}]", records.join("\n, \t"));
		check_resume_suffixes(
			&input,
			&records.iter().map(String::as_str).collect::<Vec<_>>(),
		)
	}

	#[test]
	fn replay_digest_uses_raw_bytes_after_resume() -> Result<()> {
		let input = br#"[{"id64":1}, {"id64": 1}, {"id64":1}]"#;
		let mut records = Vec::new();
		array_from(&mut input.as_slice(), 128, 0, |meta, value| {
			records.push((meta.ordinal, meta.original_object_sha256, value));
			Ok(())
		})?;
		assert_eq!(records[0].2, records[1].2);
		assert_ne!(records[0].1, records[1].1);
		assert_eq!(records[0].1, records[2].1);
		let mut suffix = Vec::new();
		array_from(&mut input.as_slice(), 128, 1, |meta, value| {
			suffix.push((meta.ordinal, meta.original_object_sha256, value));
			Ok(())
		})?;
		assert_eq!(suffix, records[1..]);
		Ok(())
	}

	#[test]
	fn malformed_skipped_prefix_never_delivers_the_suffix() {
		for mut source in [
			b"[{}, {] , {}]".as_slice(),
			br#"[{}, {"x":"unterminated}, {}]"#,
			b"[{},]",
			b"[{}",
			b"[{}]x",
			b"[{}{}]",
			b"[{}, []]",
		] {
			assert!(array(&mut source, 4096, 2, |_, _| unreachable!()).is_err());
		}
		let err = array(&mut b"[{}, {]]".as_slice(), 4096, 2, |_, _| unreachable!()).unwrap_err();
		assert_eq!(
			format!("{err:#}"),
			"skipped record 2 at byte 5: mismatched delimiter"
		);
	}

	#[test]
	fn verified_prefix_is_framed_without_decoding() -> Result<()> {
		let input = b"[{bad}, {}]";
		assert!(array(&mut input.as_slice(), 4096, 0, |_, _| unreachable!()).is_err());
		assert_eq!(
			array(&mut input.as_slice(), 4096, 1, |ordinal, value| {
				assert_eq!(ordinal, 2);
				assert_eq!(value, json!({}));
				Ok(())
			})?,
			2,
		);
		Ok(())
	}

	#[test]
	fn skipped_records_keep_existing_byte_nesting_and_key_bounds() -> Result<()> {
		for skip in [0, 1] {
			assert_eq!(array(&mut b"[{}]".as_slice(), 2, skip, |_, _| Ok(()))?, 1);
			let err = array(&mut b"[{}]".as_slice(), 1, skip, |_, _| unreachable!()).unwrap_err();
			assert!(format!("{err:#}").contains("record exceeds byte bound"));
			for depth in [126, 127, 128] {
				let source = format!("[{{\"x\":{}0{}}}]", "[".repeat(depth), "]".repeat(depth));
				assert_eq!(
					array(&mut source.as_bytes(), 4096, skip, |_, _| Ok(())).is_ok(),
					depth == 126,
				);
			}
			let keys = (0..=edda_sources::MAX_KEYS_PER_OBJECT)
				.map(|n| format!("\"{n}\":0"))
				.collect::<Vec<_>>()
				.join(",");
			let source = format!("[{{{keys}}}]");
			let err = array(
				&mut source.as_bytes(),
				source.len(),
				skip,
				|_, _| unreachable!(),
			)
			.unwrap_err();
			assert!(format!("{err:#}").contains(if skip == 0 {
				"ObjectKeyLimit"
			} else {
				"object key bound"
			}));
		}
		Ok(())
	}

	// Deterministic xorshift for reproducible generated fixtures.
	fn sample(state: &mut u64) -> u64 {
		*state ^= *state << 13;
		*state ^= *state >> 7;
		*state ^= *state << 17;
		*state
	}

	#[test]
	#[ignore = "synthetic gzip resume benchmark"]
	#[expect(
		clippy::cast_precision_loss,
		reason = "the synthetic compression benchmark reports approximate sizes and rates"
	)]
	fn benchmark_gzip_resume() -> Result<()> {
		use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
		use std::io::{Seek, Write};

		const CHECKPOINT: u64 = 100_000;
		let mut fixture = tempfile::tempfile()?;
		let mut gzip = GzEncoder::new(&mut fixture, Compression::default());
		gzip.write_all(b"[")?;
		let mut raw_bytes = br#"[{"id64":43}]"#.len() as u64;
		let mut state = 0x4137_bb2a_e943_8471;
		let mut record = Vec::new();
		for ordinal in 0..CHECKPOINT {
			let bits = sample(&mut state);
			let bodies = (0..16 + bits % 5)
				.map(|id| {
					let subtype = ["High metal content world", "Rocky body", "Icy body"]
						[usize::try_from((bits >> id) % 3).expect("at most two")];
					json!({
						"bodyId": id, "name": format!("Sector {} A {}", ordinal % 2048, id),
						"subType": subtype,
						"isLandable": (bits >> id) & 1 != 0,
						"gravity": (100 + id * 17 + ((bits >> (id * 3)) & 15)) as f64 / 1000.0,
						"distanceToArrival": (86_535 + id * 977) as f64 / 100.0,
						"materials": {"Iron": 21.48, "Nickel": 6.72, "Carbon": 15.21},
					})
				})
				.collect::<Vec<_>>();
			let system = json!({
				"id64": 3_000_000 + ordinal, "name": format!("Sector {} A", ordinal % 2048),
				"coords": {"x": bits % 16_384, "y": (bits >> 16) % 4096, "z": (bits >> 30) % 16_384},
				"bodies": bodies,
			});
			record.clear();
			serde_json::to_writer(&mut record, &system)?;
			gzip.write_all(&record)?;
			gzip.write_all(b",\n")?;
			raw_bytes += record.len() as u64 + 2;
		}
		gzip.write_all(br#"{"id64":43}]"#)?;
		gzip.finish()?;
		let compressed_bytes = fixture.metadata()?.len();
		eprintln!(
			"fixture: {raw_bytes} raw bytes, {compressed_bytes} gzip bytes, {:.1}x ratio",
			raw_bytes as f64 / compressed_bytes as f64,
		);

		for _ in 0..3 {
			for (mode, skip) in [
				("full decode", Some(0)),
				("skip", Some(CHECKPOINT)),
				("decompress only", None),
			] {
				fixture.rewind()?;
				let mut reader = BufReader::new(MultiGzDecoder::new(BufReader::new(&mut fixture)));
				let start = Instant::now();
				if let Some(skip) = skip {
					let mut resumed = 0;
					let count = array(&mut reader, 16_384, skip, |ordinal, value| {
						if ordinal > CHECKPOINT {
							assert_eq!(value["id64"], 43);
							resumed += 1;
						}
						Ok(())
					})?;
					assert_eq!(count, CHECKPOINT + 1);
					assert_eq!(resumed, 1);
				} else {
					assert_eq!(std::io::copy(&mut reader, &mut std::io::sink())?, raw_bytes);
				}
				let elapsed = start.elapsed().as_secs_f64();
				eprintln!(
					"{mode}: {elapsed:.3}s, {:.1} MB/s",
					raw_bytes as f64 / elapsed / 1e6
				);
			}
		}
		Ok(())
	}

	#[test]
	fn raw_trees_and_bad_arrays() -> Result<()> {
		let raw=br#"[{"id64":18446744073709551615,"stations":[{"name":"x}\\\""}],"bodies":[{"id":1}]}]"#;
		array(&mut &raw[..], 4096, 0, |n, v| {
			assert_eq!(n, 1);
			assert_eq!(v["bodies"][0]["id"], 1);
			assert_eq!(v["stations"].as_array().unwrap().len(), 1);
			Ok(())
		})?;
		for s in ["[{},]", "[{}", "[{}]x", "[{]}", "[{}{}]"] {
			assert!(
				array(&mut s.as_bytes(), 100, 0, |_, _| Ok(())).is_err(),
				"{s}"
			);
		}
		assert!(array(&mut &raw[..], 10, 0, |_, _| Ok(())).is_err());
		Ok(())
	}
	#[test]
	fn large_valid_message_and_missing_checksum() -> Result<()> {
		use std::io::Write;
		let v = serde_json::json!({"$schemaRef":"commodity/3","message":{"commodities":[{"name":"x","padding":"z".repeat(100_000)}]}});
		let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
		e.write_all(&serde_json::to_vec(&v)?)?;
		let b = e.finish()?;
		assert_eq!(decompress(&b, 200_000)?, v);
		assert!(decompress(&b, 8192).is_err());
		for missing in 1..=5 {
			assert!(decompress(&b[..b.len() - missing], 200_000).is_err());
		}
		Ok(())
	}

	#[test]
	fn zip_bomb_and_crc() -> Result<()> {
		use std::io::Write;
		let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
		e.write_all(&vec![b' '; 10000])?;
		let b = e.finish()?;
		assert!(decompress(&b, 100).is_err());
		assert!(decompress(&b[..b.len() - 3], 20000).is_err());
		Ok(())
	}
}

#[cfg(test)]
mod public_record_tests {
	use super::*;
	use std::io::{BufReader, Write};
	#[test]
	fn duplicate_decoded_keys_rejected_in_all_formats() -> Result<()> {
		let raw = br#"{"id64":1,"id\u00364":2}"#;
		let array_raw = [b"[".as_slice(), raw, b"]"].concat();
		assert!(array(&mut array_raw.as_slice(), 4096, 0, |_, _| Ok(())).is_err());
		assert!(lines(&mut BufReader::new(raw.as_slice()), 4096, |_, _| Ok(())).is_err());
		let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
		e.write_all(raw)?;
		assert!(decompress(&e.finish()?, 4096).is_err());
		Ok(())
	}
	#[test]
	fn unknown_trees_and_unsigned_max_survive_all_formats() -> Result<()> {
		let raw =
			br#"{"id64":18446744073709551615,"future":{"unknown":[{"id":18446744073709551615}]}}"#;
		let expected: Value = serde_json::from_slice(raw)?;
		let array_raw = [b"[".as_slice(), raw, b"]"].concat();
		array(&mut array_raw.as_slice(), 4096, 0, |_, v| {
			assert_eq!(v, expected);
			Ok(())
		})?;
		lines(&mut BufReader::new(raw.as_slice()), 4096, |_, v| {
			assert_eq!(v, expected);
			Ok(())
		})?;
		let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
		e.write_all(raw)?;
		assert_eq!(decompress(&e.finish()?, 4096)?, expected);
		Ok(())
	}
}
