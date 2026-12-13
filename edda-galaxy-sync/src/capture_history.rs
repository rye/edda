//! The EDDN listener's published counters plus a bounded history of capture
//! gaps derived from `capture-events.jsonl`, for dashboards.
//!
//! Every read is diagnostic: a missing, unreadable or incomplete source leaves
//! its part out instead of reporting an error.
use crate::{
	eddn_status::read_listener,
	gaps::{Interruption, interruptions, read_log},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::{
	collections::VecDeque,
	fs::{self, File},
	io::{BufRead, BufReader, Read, Seek, SeekFrom},
	path::{Path, PathBuf},
	time::SystemTime,
};

/// Newest gaps published per worker.
const GAPS: usize = 32;
/// Newest part of the event log considered. A reconnect loop appends a few
/// hundred bytes a minute, so this covers an outage of more than a week; a
/// listener restarted every few seconds fills it in about a day. Past that no
/// receipt is read and the history is reported as unknown.
const LOG_BYTES: u64 = 4 * 1024 * 1024;
/// Largest listener value as jsonb text. The status column allows 8192 bytes.
const TEXT_BYTES: usize = 8000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct History {
	/// `gaps` lists every recorded gap from this time on.
	since: DateTime<Utc>,
	/// Oldest first. Only the last can be open.
	gaps: VecDeque<Interruption>,
	/// Earlier history exists but is not included.
	truncated: bool,
}

impl History {
	/// Drops the oldest closed gap and moves `since` to its end.
	fn drop_oldest(&mut self) -> bool {
		let Some(until) = self.gaps.front().and_then(|gap| gap.until) else {
			return false;
		};
		self.gaps.pop_front();
		self.since = until;
		self.truncated = true;
		true
	}

	fn value(&self) -> Value {
		json!({"since":self.since, "gaps":self.gaps, "truncated":self.truncated})
	}
}

/// Reads at most the last `limit` bytes of the event log. `None` means the
/// part read has no receipt, so no start of complete history is known. The
/// flag is false when a later read of the same file could differ.
fn read_history(
	path: &Path,
	limit: u64,
	now: DateTime<Utc>,
) -> Result<((u64, SystemTime), Option<History>, bool)> {
	let mut file = File::open(path)?;
	let metadata = file.metadata()?;
	ensure!(metadata.is_file(), "capture event log is not a file");
	let stamp = (metadata.len(), metadata.modified()?);
	let start = stamp.0.saturating_sub(limit);
	let truncated = start > 0;
	// Include the byte before the cut: a newline there keeps the first line.
	let from = start.saturating_sub(1);
	file.seek(SeekFrom::Start(from))?;
	let mut reader = BufReader::new(file.take(stamp.0 - from));
	if truncated {
		reader.read_until(b'\n', &mut Vec::new())?;
	}
	let log = read_log(reader, now)?;
	let repeatable = !log.has_future_events;
	let (since, gaps) = interruptions(log.events);
	let history = since.map(|since| {
		let mut history = History {
			since,
			gaps: gaps.into(),
			truncated,
		};
		while history.gaps.len() > GAPS && history.drop_oldest() {}
		history
	});
	Ok((stamp, history, repeatable))
}

/// Length of `value` as PostgreSQL prints jsonb, with a space after each
/// colon and comma.
fn jsonb_text_len(value: &Value) -> usize {
	let separators = |items: usize| 2 + 2 * items.saturating_sub(1);
	match value {
		Value::Array(items) => {
			separators(items.len()) + items.iter().map(jsonb_text_len).sum::<usize>()
		}
		Value::Object(fields) => {
			separators(fields.len())
				+ fields
					.iter()
					.map(|(key, value)| json!(key).to_string().len() + 2 + jsonb_text_len(value))
					.sum::<usize>()
		}
		scalar => scalar.to_string().len(),
	}
}

/// Adds as many of the newest gaps as fit. `None` if even `listener` alone is
/// too large to store.
fn with_capture(mut listener: Value, history: Option<History>) -> Option<Value> {
	if jsonb_text_len(&listener) > TEXT_BYTES {
		return None;
	}
	let Some(mut history) = history else {
		return Some(listener);
	};
	loop {
		listener["capture"] = history.value();
		if jsonb_text_len(&listener) <= TEXT_BYTES {
			return Some(listener);
		}
		if !history.drop_oldest() {
			listener.as_object_mut()?.remove("capture");
			return Some(listener);
		}
	}
}

/// Reads one spool's `listener.json` with its capture history. The event log
/// is read again only after its length or modification time changes.
pub(crate) struct ListenerReader {
	listener: PathBuf,
	events: PathBuf,
	cached: Option<((u64, SystemTime), Option<History>)>,
}

impl ListenerReader {
	pub(crate) fn new(root: &Path) -> Self {
		Self {
			listener: root.join("listener.json"),
			events: root.join("capture-events.jsonl"),
			cached: None,
		}
	}

	/// The listener's counters with `capture` when receipt history exists, or
	/// `None` when `listener.json` cannot be read.
	pub(crate) fn read(&mut self) -> Option<Value> {
		let listener = read_listener(&self.listener)?;
		let history = self.history(Utc::now());
		with_capture(listener, history)
	}

	fn history(&mut self, now: DateTime<Utc>) -> Option<History> {
		let metadata = fs::metadata(&self.events).ok()?;
		let stamp = (metadata.len(), metadata.modified().ok()?);
		if let Some((cached, history)) = &self.cached
			&& *cached == stamp
		{
			return history.clone();
		}
		self.cached = None;
		let (stamp, history, repeatable) = read_history(&self.events, LOG_BYTES, now).ok()?;
		if repeatable {
			self.cached = Some((stamp, history.clone()));
		}
		history
	}
}

#[cfg(test)]
mod tests;
