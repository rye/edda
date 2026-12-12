use anyhow::{Context, Result, ensure};
use std::io::BufRead;

pub(super) fn token(input: &mut impl BufRead) -> Result<Option<u8>> {
	loop {
		let bytes = input.fill_buf()?;
		if bytes.is_empty() {
			return Ok(None);
		}
		let next = bytes
			.iter()
			.position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
		let value = next.map(|i| bytes[i]);
		let count = next.map_or(bytes.len(), |i| i + 1);
		input.consume(count);
		if value.is_some() {
			return Ok(value);
		}
	}
}

pub(super) struct Fields<'a> {
	pub id: Option<&'a [u8]>,
	pub date: Option<&'a [u8]>,
}

/// The opening brace has already been consumed. Scan strings and balanced
/// delimiters only, collecting offsets for the two root metadata members.
pub(super) fn object<'a>(input: &mut impl BufRead, record: &'a mut Vec<u8>) -> Result<Fields<'a>> {
	record.clear();
	record.push(b'{');
	let mut stack = [0; 128];
	stack[0] = b'}';
	let mut depth = 1;
	let mut quoted = false;
	let mut escaped = false;
	let mut member = 1;
	let mut colon = None;
	let mut id = None;
	let mut date = None;
	while depth > 0 {
		let bytes = input.fill_buf()?;
		ensure!(!bytes.is_empty(), "truncated system object");
		let mut count = 0;
		for &b in bytes {
			let position = record.len() + count;
			ensure!(position < 256 * 1024 * 1024, "record exceeds byte bound");
			count += 1;
			if quoted {
				if escaped {
					escaped = false;
				} else if b == b'\\' {
					escaped = true;
				} else if b == b'"' {
					quoted = false;
				}
				continue;
			}
			if depth == 1 {
				match b {
					b':' if colon.is_none() => colon = Some(position),
					b',' | b'}' => {
						if let Some(separator) = colon.take() {
							// A root member can span input buffers. Its bytes
							// are examined after the complete record is copied.
							let key = member..separator;
							let value = separator + 1..position;
							let key_matches = |expected: &[u8]| {
								let at = |i| {
									if i < record.len() {
										record[i]
									} else {
										bytes[i - record.len()]
									}
								};
								let space = |i| matches!(at(i), b' ' | b'\t' | b'\r' | b'\n');
								let begin = key.clone().find(|&i| !space(i));
								let end = key.clone().rfind(|&i| !space(i));
								begin.zip(end).is_some_and(|(begin, end)| {
									(begin..=end).map(at).eq(expected.iter().copied())
								})
							};
							if key_matches(b"\"id64\"") {
								ensure!(id.replace(value.clone()).is_none(), "duplicate id64");
							}
							if key_matches(b"\"date\"") {
								ensure!(date.replace(value).is_none(), "duplicate date");
							}
						}
						member = position + 1;
					}
					_ => {}
				}
			}
			match b {
				b'"' => quoted = true,
				b'{' | b'[' => {
					ensure!(depth < stack.len(), "record nesting bound");
					stack[depth] = if b == b'{' { b'}' } else { b']' };
					depth += 1;
				}
				b'}' | b']' => {
					depth -= 1;
					ensure!(stack[depth] == b, "mismatched record delimiter");
					if depth == 0 {
						break;
					}
				}
				_ => {}
			}
		}
		record.extend_from_slice(&bytes[..count]);
		input.consume(count);
	}
	Ok(Fields {
		id: id.map(|range| record[range].trim_ascii()),
		date: date.map(|range| record[range].trim_ascii()),
	})
}

impl Fields<'_> {
	pub fn id64(&self) -> Result<u64> {
		let digits = self.id.context("system has no id64")?;
		ensure!(
			!digits.is_empty() && digits.iter().all(u8::is_ascii_digit),
			"invalid system id64"
		);
		Ok(std::str::from_utf8(digits)?.parse()?)
	}
}
