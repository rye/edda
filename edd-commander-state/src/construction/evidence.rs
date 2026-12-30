use crate::fields::decimal;
use chrono::DateTime;
use edd_journal_archive::StoredRecord;
use serde::Serialize;
use serde_json::Value;

/// The journal record that a fact comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Evidence {
	#[serde(serialize_with = "decimal")]
	pub sequence: u64,
	pub event_id: String,
	/// The game's time. Missing or invalid times stay unknown.
	pub observed_at: Option<String>,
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

	/// The game's time in milliseconds since 1970.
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
