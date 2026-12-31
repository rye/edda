use crate::fields::decimal;
use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;

/// The journal record that a fact comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Evidence {
	/// The number of the record in the journal: see [Records and their
	/// order](crate#records-and-their-order). JSON has it as text, because many programs
	/// can't hold every 64-bit number exactly.
	#[serde(serialize_with = "decimal")]
	pub sequence: u64,
	/// The time that the game wrote into the event, in its original RFC 3339 text. `None`
	/// if it is missing or not valid. It is never replaced by the time when the record
	/// was received.
	pub observed_at: Option<String>,
}

impl Evidence {
	pub(crate) fn new(event: &Value, sequence: u64) -> Self {
		Self {
			sequence,
			observed_at: event["timestamp"]
				.as_str()
				.filter(|time| time.len() <= 64 && DateTime::parse_from_rfc3339(time).is_ok())
				.map(str::to_owned),
		}
	}
}

/// The journal event that states a fact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
	/// The kind of the event, by the game's name for it, such as `LoadGame`.
	pub event: String,
	/// The record of the event. In JSON its fields are beside `event`.
	#[serde(flatten)]
	pub evidence: Evidence,
}

impl Source {
	pub(crate) fn new(kind: &str, event: &Value, sequence: u64) -> Self {
		Self {
			event: kind.to_owned(),
			evidence: Evidence::new(event, sequence),
		}
	}
}
