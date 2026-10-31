//! Bounded streaming SSE framing; no journal interpretation.
use anyhow::{Result, bail};

const MAX_FRAME_BYTES: usize = edda_events::MAX_FRAME_BYTES;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub event: String,
    pub id: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub struct Decoder {
    line: Vec<u8>,
    frame: Frame,
    frame_bytes: usize,
    data_seen: bool,
    skip_lf: bool,
    first_line: bool,
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            first_line: true,
            ..Self::default()
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Frame>> {
        let mut output = Vec::new();
        for &byte in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if byte == b'\r' || byte == b'\n' {
                self.skip_lf = byte == b'\r';
                if let Some(frame) = self.finish_line()? {
                    output.push(frame);
                }
            } else {
                if self.line.len() >= MAX_FRAME_BYTES {
                    bail!("SSE line exceeds limit");
                }
                self.line.push(byte);
            }
        }
        Ok(output)
    }

    fn finish_line(&mut self) -> Result<Option<Frame>> {
        let bytes = std::mem::take(&mut self.line);
        let mut line = std::str::from_utf8(&bytes)?;
        if self.first_line {
            self.first_line = false;
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
        }
        if line.is_empty() {
            let mut frame = std::mem::take(&mut self.frame);
            self.frame_bytes = 0;
            let data_seen = std::mem::take(&mut self.data_seen);
            if data_seen {
                frame.data.pop(); // SSE appends one newline per data line.
                if frame.event.is_empty() {
                    frame.event = "message".into();
                }
                return Ok(Some(frame));
            }
            return Ok(None);
        }
        self.frame_bytes = self.frame_bytes.saturating_add(line.len());
        if self.frame_bytes > MAX_FRAME_BYTES {
            bail!("SSE frame exceeds limit");
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => {
                self.frame.data.push_str(value);
                self.frame.data.push('\n');
                self.data_seen = true;
            }
            "event" => self.frame.event = value.into(),
            "id" if !value.contains('\0') => self.frame.id = Some(value.into()),
            // No replay cursor or remote retry override: client reconnects live-only.
            _ => {}
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_utf8_crlf_comments_and_multiline_data_are_supported() {
        let bytes = "\u{feff}: heartbeat\r\nevent: journal\r\nid: stable\r\ndata: {\"name\":\"界\",\r\ndata: \"value\":1}\r\n\r\n".as_bytes();
        for width in 1..=bytes.len() {
            let mut decoder = Decoder::new();
            let mut frames = Vec::new();
            for chunk in bytes.chunks(width) {
                frames.extend(decoder.feed(chunk).unwrap());
            }
            assert_eq!(
                frames,
                vec![Frame {
                    event: "journal".into(),
                    id: Some("stable".into()),
                    data: "{\"name\":\"界\",\n\"value\":1}".into()
                }]
            );
        }
    }

    #[test]
    fn incomplete_disconnect_data_is_not_dispatched_and_empty_data_is_valid() {
        let mut decoder = Decoder::new();
        assert!(decoder.feed(b"data: incomplete\n").unwrap().is_empty());
        let mut decoder = Decoder::new();
        assert_eq!(decoder.feed(b"data:\n\n").unwrap()[0].data, "");
        assert_eq!(decoder.feed(b"data: next\r\r").unwrap()[0].data, "next");
    }

    #[test]
    fn malformed_utf8_and_unbounded_lines_or_frames_are_rejected() {
        assert!(Decoder::new().feed(b"data: \xff\n\n").is_err());
        assert!(
            Decoder::new()
                .feed(&vec![b'x'; MAX_FRAME_BYTES + 1])
                .is_err()
        );
        let mut decoder = Decoder::new();
        for _ in 0..(MAX_FRAME_BYTES / 1006) {
            decoder
                .feed(format!("data: {}\n", "x".repeat(1000)).as_bytes())
                .unwrap();
        }
        assert!(
            decoder
                .feed(format!("data: {}\n", "x".repeat(1000)).as_bytes())
                .is_err()
        );
    }
}
