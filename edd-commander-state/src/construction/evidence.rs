use crate::fields::decimal;
use chrono::DateTime;
use edd_journal_archive::StoredRecord;
use serde::Serialize;
use serde_json::Value;

/// The journal record that a fact comes from.
///
/// It has more than [`crate::Evidence`]: also the ID of the record and the time of its
/// receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Evidence {
	/// The [sequence](crate#records-and-their-order) of the record. Text in JSON.
	#[serde(serialize_with = "decimal")]
	pub sequence: u64,
	/// The ID of the record, which the collector computes from the file, the place in it
	/// and the text of the line.
	pub event_id: String,
	/// The time of the event by the game's clock, as an RFC 3339 text. `None` if it was
	/// missing or invalid.
	pub observed_at: Option<String>,
	/// When the server received the record, in Unix seconds by the server's clock.
	pub received_at_unix: u64,
}

impl Evidence {
	pub(super) fn new(event: &Value, stored: &StoredRecord) -> Self {
		Self {
			sequence: stored.record.sequence,
			event_id: stored.record.event_id.clone(),
			observed_at: event["timestamp"]
				.as_str()
				.filter(|time| unix_millis(time).is_some())
				.map(str::to_owned),
			received_at_unix: stored.received_at_unix,
		}
	}

	/// The game's time in milliseconds since 1970. `None` if `observed_at` is.
	#[must_use]
	pub fn observed_at_millis(&self) -> Option<i64> {
		self.observed_at.as_deref().and_then(unix_millis)
	}
}

fn unix_millis(time: &str) -> Option<i64> {
	(time.len() <= 64)
		.then(|| DateTime::parse_from_rfc3339(time).ok())
		.flatten()
		.map(|time| time.timestamp_millis())
}
