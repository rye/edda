//! Bounded SSE framing for one explicitly requested wait operation.
use anyhow::{Result, ensure};

#[derive(Default)]
pub struct Decoder {
	line: Vec<u8>,
	data: String,
	kind: String,
	size: usize,
	skip_lf: bool,
}

impl Decoder {
	pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
		let mut messages = Vec::new();
		for &byte in bytes {
			if self.skip_lf {
				self.skip_lf = false;
				if byte == b'\n' {
					continue;
				}
			}
			if byte == b'\n' || byte == b'\r' {
				self.skip_lf = byte == b'\r';
				let line = std::mem::take(&mut self.line);
				let line = std::str::from_utf8(&line)?;
				if line.is_empty() {
					if self.kind == "eddington" && !self.data.is_empty() {
						self.data.pop();
						messages.push(std::mem::take(&mut self.data));
					}
					self.data.clear();
					self.kind.clear();
					self.size = 0;
				} else {
					self.size = self.size.saturating_add(line.len());
					ensure!(
						self.size <= edd_events::MAX_FRAME_BYTES,
						"event frame exceeds limit"
					);
					if let Some(value) = line.strip_prefix("data:") {
						self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
						self.data.push('\n');
					} else if let Some(value) = line.strip_prefix("event:") {
						self.kind = value.strip_prefix(' ').unwrap_or(value).into();
					}
				}
			} else {
				ensure!(
					self.line.len() < edd_events::MAX_FRAME_BYTES,
					"event line exceeds limit"
				);
				self.line.push(byte);
			}
		}
		Ok(messages)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn fragmented_multiline_frames_and_disconnect_are_bounded() {
		let mut decoder = Decoder::default();
		let mut frames = Vec::new();
		for byte in
			"event: eddington\r\ndata: {\"name\":\"界\",\r\ndata: \"ok\":true}\r\n\r\n".as_bytes()
		{
			frames.extend(decoder.feed(&[*byte]).unwrap());
		}
		assert_eq!(frames, vec!["{\"name\":\"界\",\n\"ok\":true}".to_owned()]);
		assert_eq!(
			decoder.feed(b"event: eddington\ndata: partial\n").unwrap(),
			[] as [std::string::String; 0]
		);
		assert!(
			Decoder::default()
				.feed(&vec![b'x'; edd_events::MAX_FRAME_BYTES + 1])
				.is_err()
		);
	}
}
