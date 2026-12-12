use anyhow::{Context, Result, ensure};
use edda_galaxy::write_timing::{Phase, record};
use serde::Deserialize;
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::io::{BufRead, Read};
use std::time::Instant;
fn byte(r: &mut impl Read) -> Result<Option<u8>> {
	let mut b = [0];
	Ok(if r.read(&mut b)? == 0 {
		None
	} else {
		Some(b[0])
	})
}
fn token(r: &mut impl Read) -> Result<Option<u8>> {
	loop {
		match byte(r)? {
			Some(b' ' | b'\t' | b'\r' | b'\n') => {}
			b => return Ok(b),
		}
	}
}
/// Validate the first `skip` objects and deliver only the remaining systems.
pub fn array(
	r: &mut impl Read,
	max: usize,
	skip: u64,
	mut accept: impl FnMut(u64, Value) -> Result<()>,
) -> Result<u64> {
	scan_array(r, max, skip, |meta, value, _| accept(meta.ordinal, value))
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
pub fn array_with_metadata(
	r: &mut impl Read,
	max: usize,
	mut accept: impl FnMut(RecordMetadata, Value) -> Result<()>,
) -> Result<u64> {
	array_with_raw_record(r, max, |meta, value, _| accept(meta, value))
}

/// Raw bytes are borrowed only for the callback and cover the complete object.
#[allow(dead_code)] // Used by the preflight binary.
pub fn array_with_raw_record(
	r: &mut impl Read,
	max: usize,
	accept: impl FnMut(RecordMetadata, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	scan_array(r, max, 0, accept)
}

fn scan_array(
	r: &mut impl Read,
	max: usize,
	skip: u64,
	mut accept: impl FnMut(RecordMetadata, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	use sha2::{Digest, Sha256};
	ensure!(max > 0 && max <= 256 * 1024 * 1024, "invalid record bound");
	ensure!(token(r)? == Some(b'['), "expected array");
	let mut n = 0;
	let mut next = token(r)?;
	if next == Some(b']') {
		ensure!(token(r)?.is_none(), "trailing data");
		return Ok(0);
	}
	let mut buf = Vec::new();
	let mut stack = Vec::new();
	loop {
		ensure!(next == Some(b'{'), "expected system object");
		buf.clear();
		buf.push(b'{');
		stack.push(b'}');
		let skipped = n < skip;
		let mut keys = 0;
		let mut quoted = false;
		let mut escape = false;
		while !stack.is_empty() {
			let b = byte(r)?.ok_or_else(|| anyhow::anyhow!("truncated object"))?;
			ensure!(buf.len() < max, "record exceeds byte bound");
			buf.push(b);
			if quoted {
				if escape {
					escape = false;
				} else if b == b'\\' {
					escape = true;
				} else if b == b'"' {
					quoted = false;
				}
			} else {
				match b {
					b'"' => quoted = true,
					b'{' => stack.push(b'}'),
					b'[' => stack.push(b']'),
					b'}' | b']' => ensure!(stack.pop() == Some(b), "mismatched delimiter"),
					// In well-formed JSON each colon outside a string denotes
					// a key. Counting here excludes serde's internal maps for
					// arbitrary-precision numbers from the record-wide limit.
					b':' if skipped => {
						keys += 1;
						ensure!(
							keys <= edda_sources::MAX_KEYS_PER_RECORD,
							"record key bound"
						);
					}
					_ => {}
				}
				ensure!(stack.len() <= 128, "nesting bound");
			}
		}
		n += 1;
		if skipped {
			serde_json::from_slice::<SkippedValue>(&buf)
				.with_context(|| format!("invalid JSON in skipped record {n}"))?;
		} else {
			let value = decode_record(&buf, max)?;
			accept(
				RecordMetadata {
					ordinal: n,
					original_object_bytes: buf.len() as u64,
					original_object_sha256: format!("{:x}", Sha256::digest(&buf)),
				},
				value,
				&buf,
			)?;
		}
		match token(r)? {
			Some(b',') => next = token(r)?,
			Some(b']') => break,
			_ => anyhow::bail!("expected comma or closing array"),
		}
	}
	ensure!(token(r)?.is_none(), "trailing data");
	Ok(n)
}

/// Unlike IgnoredAny, deserialize_any validates UTF-8 and surrogate pairs.
/// The visitor drops scalars and sequences and retains only keys for duplicate
/// detection, borrowing unescaped keys directly from the framed record.
struct SkippedValue;

#[derive(Deserialize)]
#[serde(transparent)]
struct ObjectKey<'a>(#[serde(borrow)] Cow<'a, str>);

impl<'de> Deserialize<'de> for SkippedValue {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		deserializer.deserialize_any(Self)
	}
}

impl<'de> Visitor<'de> for SkippedValue {
	type Value = Self;

	fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str("a JSON value")
	}

	fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
		let mut keys = BTreeSet::new();
		while let Some(ObjectKey(key)) = map.next_key()? {
			if !keys.insert(key) {
				return Err(A::Error::custom("duplicate object key"));
			}
			if keys.len() > edda_sources::MAX_KEYS_PER_OBJECT {
				return Err(A::Error::custom("object key bound"));
			}
			map.next_value::<Self>()?;
		}
		Ok(self)
	}

	fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
		while seq.next_element::<Self>()?.is_some() {}
		Ok(self)
	}

	fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
		Ok(self)
	}

	fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
		Ok(self)
	}

	fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
		Ok(self)
	}

	fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
		Ok(self)
	}

	fn visit_str<E>(self, _: &str) -> Result<Self, E> {
		Ok(self)
	}

	fn visit_unit<E>(self) -> Result<Self, E> {
		Ok(self)
	}
}

pub fn lines(
	r: &mut impl BufRead,
	max: usize,
	mut accept: impl FnMut(u64, Value) -> Result<()>,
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
		accept(n, decode_record(&buf, max)?)?;
	}
	Ok(n)
}
fn decode_record(bytes: &[u8], max: usize) -> Result<Value> {
	let start = Instant::now();
	let result = edda_sources::parse_public_json_record(bytes, max);
	record(Phase::Decode, start, &result, |_| 0);
	result
}

pub fn decompress(data: &[u8], max: usize) -> Result<Value> {
	use flate2::{Decompress, FlushDecompress, Status};
	let mut d = Decompress::new(true);
	let mut out = Vec::new();
	let mut chunk = [0; 8192];
	loop {
		let before_in = d.total_in();
		let before_out = d.total_out();
		let status = d.decompress(
			&data[before_in as usize..],
			&mut chunk,
			FlushDecompress::None,
		)?;
		let n = (d.total_out() - before_out) as usize;
		ensure!(
			out.len() + n <= max,
			"decompressed EDDN record exceeds bound"
		);
		out.extend_from_slice(&chunk[..n]);
		if status == Status::StreamEnd {
			break;
		}
		ensure!(
			d.total_in() > before_in || n > 0,
			"truncated compressed EDDN record"
		);
	}
	ensure!(
		d.total_in() == data.len() as u64,
		"trailing compressed data"
	);
	edda_sources::parse_public_json_record(&out, max)
}
#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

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
		for skip in 0..=records.len() + 1 {
			let mut resumed = Vec::new();
			assert_eq!(
				array(
					&mut input.as_bytes(),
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
	fn generated_json_resumes_at_each_checkpoint() -> Result<()> {
		let records = (0..48)
			.map(|n| {
				let mut value = json!([
					n,
					n as f64 / 7.0,
					format!("{}\")[]{{}}😀,", "\\".repeat(n % 8))
				]);
				for depth in 0..n % 12 {
					value = match (n >> depth) & 1 {
						0 => json!([false, null, value]),
						_ => json!({format!("key {depth}"): value}),
					};
				}
				json!({"ordinal":n, "nested":value}).to_string()
			})
			.collect::<Vec<_>>();
		let input = format!("[{}]", records.join("\n, \t"));
		check_resume_suffixes(
			&input,
			&records.iter().map(String::as_str).collect::<Vec<_>>(),
		)
	}

	#[test]
	fn malformed_skipped_prefix_never_delivers_the_suffix() {
		let malformed: &[&[u8]] = &[
			br#"{bad}"#,
			br#"{"x":0 "y":1}"#,
			br#"{"x":01}"#,
			br#"{"x":1e}"#,
			br#"{"x":truee}"#,
			br#"{"x":"\q"}"#,
			br#"{"x":"\u00zz"}"#,
			br#"{"x":"\ud800"}"#,
			b"{\"x\":\"\xff\"}",
			br#"{"x":1,"\u0078":2}"#,
			br#"{"x":[1,]}"#,
			br#"{"x":[1}}"#,
			br#"{"x":"unterminated"#,
		];
		for bad in malformed {
			let source = [b"[".as_slice(), bad, b",{}]"].concat();
			let result = array(&mut source.as_slice(), 4096, 1, |_, _| {
				panic!("delivered a suffix after malformed prefix: {bad:?}");
			});
			assert!(result.is_err(), "{bad:?}");
		}
		for mut bad in [b"[{},]".as_slice(), b"[{}", b"[{}]x", b"[{}{}]", b"[[]]"] {
			assert!(array(&mut bad, 4096, 1, |_, _| unreachable!()).is_err());
		}
	}

	#[test]
	fn skipped_records_keep_existing_byte_nesting_and_key_bounds() -> Result<()> {
		for skip in [0, 1] {
			assert_eq!(array(&mut b"[{}]".as_slice(), 2, skip, |_, _| Ok(()))?, 1);
			let err = array(&mut b"[{}]".as_slice(), 1, skip, |_, _| unreachable!()).unwrap_err();
			assert!(err.to_string().contains("record exceeds byte bound"));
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

	#[test]
	#[ignore = "synthetic gzip resume benchmark"]
	fn benchmark_gzip_resume() -> Result<()> {
		use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
		use std::io::{BufReader, Seek, Write};

		const CHECKPOINT: u64 = 60_000;
		let bodies = (0..32)
			.map(|id| {
				json!({
					"bodyId": id, "name": format!("System A 1 {id}"),
					"subType": "High metal content world", "isLandable": false,
					"gravity": 0.42, "distanceToArrival": 865.35,
					"materials": {"Iron": 21.48, "Nickel": 6.72, "Carbon": 15.21},
				})
			})
			.collect::<Vec<_>>();
		let system = json!({"id64": 42, "coords": {"x": 1, "y": 2, "z": 3}, "bodies": bodies});
		let record = serde_json::to_vec(&system)?;
		let mut fixture = tempfile::tempfile()?;
		let mut gzip = GzEncoder::new(&mut fixture, Compression::fast());
		gzip.write_all(b"[")?;
		for _ in 0..CHECKPOINT {
			gzip.write_all(&record)?;
			gzip.write_all(b",\n")?;
		}
		gzip.write_all(br#"{"id64":43}]"#)?;
		gzip.finish()?;
		let raw_bytes = CHECKPOINT * (record.len() as u64 + 2) + br#"[{"id64":43}]"#.len() as u64;
		eprintln!(
			"fixture: {raw_bytes} raw bytes, {} gzip bytes",
			fixture.metadata()?.len()
		);

		for skip in [0, CHECKPOINT, CHECKPOINT, 0, 0, CHECKPOINT] {
			fixture.rewind()?;
			let mut reader = BufReader::new(MultiGzDecoder::new(BufReader::new(&mut fixture)));
			let start = Instant::now();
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
			eprintln!("skip={skip}: {:.3}s", start.elapsed().as_secs_f64());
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
		let v = serde_json::json!({"$schemaRef":"commodity/3","message":{"commodities":[{"name":"x","padding":"z".repeat(100000)}]}});
		let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
		e.write_all(&serde_json::to_vec(&v)?)?;
		let b = e.finish()?;
		assert_eq!(decompress(&b, 200000)?, v);
		assert!(decompress(&b, 8192).is_err());
		for missing in 1..=5 {
			assert!(decompress(&b[..b.len() - missing], 200000).is_err());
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
