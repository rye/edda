use crate::{Commander, Disposition, Progress};
use anyhow::{Result, ensure};
use edd_journal_archive::StoredRecord;
use serde_json::Value;

/// A commander's journal as far as it was read, and what it says.
///
/// Start with [`Journal::new`], then give it every record with [`Journal::read`]. The
/// [crate documentation](crate#reading-a-journal) has an example.
///
/// All parts of the [`Commander`] have read the same records, up to
/// [`processed_through`](Self::processed_through). If the journal goes on with another
/// commander, the same `Commander` goes on too: see [When another commander
/// begins](crate#when-another-commander-begins).
#[derive(Clone, Debug)]
pub struct Journal {
	progress: Progress,
	commander: Commander,
}

/// What came of reading one record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
	/// The line as JSON, so that the caller need not parse it again. `None` if it is not
	/// JSON. It can be JSON that is no event, such as a number.
	pub event: Option<Value>,
	/// What the record did to the [`Situation`](crate::Situation). It says nothing about
	/// the other parts of the commander.
	pub disposition: Disposition,
}

impl Journal {
	/// A journal of which nothing was read yet.
	///
	/// `parser_version` is one of the [parser versions](crate#parser-versions). It is not
	/// checked: do that with
	/// [`require_supported_versions`](crate::require_supported_versions).
	#[must_use]
	pub fn new(parser_version: u32) -> Self {
		Self {
			progress: Progress::new(parser_version),
			commander: Commander::default(),
		}
	}

	/// How far the journal was read, and what could not be understood on the way.
	#[must_use]
	pub fn progress(&self) -> &Progress {
		&self.progress
	}

	/// The sequence of the last record read; 0 before the first.
	#[must_use]
	pub fn processed_through(&self) -> u64 {
		self.progress.processed_through
	}

	/// What the records read so far say about the commander.
	#[must_use]
	pub fn commander(&self) -> &Commander {
		&self.commander
	}

	/// Reads the next record.
	///
	/// Its sequence must be [`processed_through`](Self::processed_through) plus 1.
	/// Nothing else about the record is checked, such as its `event_id`. A line that
	/// can't be understood is no error: it counts as read, and the parts note that they
	/// may have missed something.
	///
	/// # Errors
	///
	/// Returns an error, and changes nothing, if the record is not the next one.
	pub fn read(&mut self, stored: &StoredRecord) -> Result<Reading> {
		ensure!(
			self.processed_through().checked_add(1) == Some(stored.record.sequence),
			"a journal is read one record after the other"
		);
		let event = serde_json::from_str(&stored.record.raw_line).ok();
		let disposition = self
			.commander
			.read(event.as_ref(), stored, &mut self.progress);
		Ok(Reading { event, disposition })
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::MATERIAL_SPEND_PARSER_VERSION;
	use serde_json::json;

	fn stored(sequence: u64, line: &str) -> StoredRecord {
		serde_json::from_value(json!({"record":{
			"sequence":sequence, "file_id":"synthetic", "byte_offset":sequence * 100,
			"raw_line":format!("{line}\n"), "event_id":"0".repeat(64)},
			"received_at_unix":100 + sequence}))
		.unwrap()
	}

	#[test]
	fn every_part_moves_past_a_record_together() {
		let mut journal = Journal::new(MATERIAL_SPEND_PARSER_VERSION);
		let rank = r#"{"event":"Rank","timestamp":"2026-01-01T00:00:00Z","Combat":1}"#;
		let reading = journal.read(&stored(1, rank)).unwrap();
		assert_eq!(reading.event.unwrap()["Combat"], 1);
		assert_eq!(journal.commander().ranks().ranks().count(), 1);

		let reading = journal.read(&stored(2, "not JSON")).unwrap();
		assert_eq!(
			reading,
			Reading {
				event: None,
				disposition: Disposition::MalformedJson
			}
		);
		assert_eq!(journal.processed_through(), 2);
		assert_eq!(journal.progress().malformed_events(), 1);
		assert_eq!(journal.commander().ranks().omissions().unreadable_lines, 1);
	}

	#[test]
	fn a_record_out_of_order_changes_nothing() {
		let mut journal = Journal::new(MATERIAL_SPEND_PARSER_VERSION);
		journal.read(&stored(1, "{}")).unwrap();
		for sequence in [0, 1, 3] {
			journal.read(&stored(sequence, "not JSON")).unwrap_err();
		}
		assert_eq!(journal.processed_through(), 1);
		assert_eq!(journal.commander().ranks().omissions().unreadable_lines, 1);
	}
}
