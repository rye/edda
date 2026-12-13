//! Byte-at-a-time framing and decode from before the parser optimization.
use anyhow::{Result, ensure};
mod raw_json;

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
fn check_array_bound(max: usize) -> Result<()> {
	ensure!(max > 0 && max <= 256 * 1024 * 1024, "invalid record bound");
	Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RecordMetadata {
	pub ordinal: u64,
	/// Exact object bytes from opening { through closing }, excluding separators.
	pub original_object_bytes: u64,
	pub original_object_sha256: String,
}

pub(super) fn array(
	r: &mut impl Read,
	max: usize,
	accept: impl FnMut(RecordMetadata, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	check_array_bound(max)?;
	ensure!(token(r)? == Some(b'['), "expected array");
	let next = token(r)?;
	scan_array_tail(r, max, 0, next, accept)
}

fn scan_array_tail(
	r: &mut impl Read,
	max: usize,
	mut n: u64,
	mut next: Option<u8>,
	mut accept: impl FnMut(RecordMetadata, Value, &[u8]) -> Result<()>,
) -> Result<u64> {
	use sha2::{Digest, Sha256};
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
		n += 1;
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
		match token(r)? {
			Some(b',') => next = token(r)?,
			Some(b']') => break,
			_ => anyhow::bail!("expected comma or closing array"),
		}
	}
	ensure!(token(r)?.is_none(), "trailing data");
	Ok(n)
}

pub(super) fn lines(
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
	ensure!(
		max > 0 && max <= edda_sources::MAX_RECORD_BYTES && bytes.len() <= max,
		"public JSON record exceeds its byte bound"
	);
	let result = raw_json::parse(bytes).map_err(|error| {
		anyhow::anyhow!(
			"invalid public JSON record: {:?}/{:?}",
			error.code,
			error.reason
		)
	});
	record(Phase::Decode, start, &result, |_| 0);
	result
}
