use edd_journal_archive::StoredRecord;
use serde_json::Value;

/// One journal event, and where in the journal it was reported.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Event<'a> {
	pub(crate) kind: &'a str,
	pub(crate) fields: &'a Value,
	pub(crate) sequence: u64,
	pub(crate) received_at_unix: u64,
}

impl<'a> Event<'a> {
	/// `None` when the fields don't name an event.
	pub(crate) fn new(fields: &'a Value, stored: &StoredRecord) -> Option<Self> {
		Some(Self {
			kind: fields.get("event")?.as_str()?,
			fields,
			sequence: stored.record.sequence,
			received_at_unix: stored.received_at_unix,
		})
	}

	/// The reported time, exactly as the journal wrote it.
	pub(crate) fn timestamp(&self) -> Option<&'a str> {
		self.fields.get("timestamp")?.as_str()
	}
}

/// Whether the events after this one are about another commander, or the same
/// one from the beginning.
pub(crate) fn starts_over(kind: &str) -> bool {
	matches!(kind, "ClearSavedGame" | "NewCommander")
}

pub(crate) fn is_rfc3339(time: &str) -> bool {
	!time.is_empty() && time.len() <= 128 && chrono::DateTime::parse_from_rfc3339(time).is_ok()
}
