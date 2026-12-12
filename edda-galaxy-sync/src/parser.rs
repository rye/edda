use anyhow::{Result, ensure};
use edda_galaxy::write_timing::{Phase, record};
use serde_json::Value;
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
/// Strict framing keeps the complete raw system, including all station/body trees.
pub fn array(
	r: &mut impl Read,
	max: usize,
	mut accept: impl FnMut(u64, Value) -> Result<()>,
) -> Result<u64> {
	array_with_metadata(r, max, |meta, value| accept(meta.ordinal, value))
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

pub fn array_with_metadata(
	r: &mut impl Read,
	max: usize,
	mut accept: impl FnMut(RecordMetadata, Value) -> Result<()>,
) -> Result<u64> {
	array_with_raw_record(r, max, |meta, value, _| accept(meta, value))
}

/// Raw bytes are borrowed only for the callback and cover the complete object.
pub fn array_with_raw_record(
	r: &mut impl Read,
	max: usize,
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
	loop {
		ensure!(next == Some(b'{'), "expected system object");
		let mut buf = vec![b'{'];
		let mut stack = vec![b'}'];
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
					_ => {}
				}
				ensure!(stack.len() <= 128, "nesting bound");
			}
		}
		let value = decode_record(&buf, max)?;
		n += 1;
		accept(
			RecordMetadata {
				ordinal: n,
				original_object_bytes: buf.len() as u64,
				original_object_sha256: format!("{:x}", Sha256::digest(&buf)),
			},
			value,
			&buf,
		)?;
		match token(r)? {
			Some(b',') => next = token(r)?,
			Some(b']') => break,
			_ => anyhow::bail!("expected comma or closing array"),
		}
	}
	ensure!(token(r)?.is_none(), "trailing data");
	Ok(n)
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
	#[test]
	fn raw_trees_and_bad_arrays() -> Result<()> {
		let raw=br#"[{"id64":18446744073709551615,"stations":[{"name":"x}\\\""}],"bodies":[{"id":1}]}]"#;
		array(&mut &raw[..], 4096, |n, v| {
			assert_eq!(n, 1);
			assert_eq!(v["bodies"][0]["id"], 1);
			assert_eq!(v["stations"].as_array().unwrap().len(), 1);
			Ok(())
		})?;
		for s in ["[{},]", "[{}", "[{}]x", "[{]}", "[{}{}]"] {
			assert!(array(&mut s.as_bytes(), 100, |_, _| Ok(())).is_err(), "{s}");
		}
		assert!(array(&mut &raw[..], 10, |_, _| Ok(())).is_err());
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
		assert!(array(&mut array_raw.as_slice(), 4096, |_, _| Ok(())).is_err());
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
		array(&mut array_raw.as_slice(), 4096, |_, v| {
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
