//! The messages that carry a commander's journal from the gaming PC to the server.
//!
//! Elite Dangerous writes what happens to a commander into *journal files*, one JSON
//! event per line. Beside them it keeps a few *companion files*, each with the latest
//! state of one thing, such as the cargo or the plotted route. A small program on the
//! gaming PC, the *collector*, reads both and sends them to the Eddington server.
//!
//! This crate defines what the two programs say to each other, and nothing else. It
//! does not read files, open connections or interpret game events. The crates
//! `edd-collector` and `edd-ingest-api` do that, and they choose the addresses, the sign-in
//! and the error answers of the HTTP requests. A journal line is carried as the exact
//! text that the game wrote, so an update of the game that adds events or fields needs no
//! change here.
//!
//! # Sending the journal
//!
//! A commander's journal is sent as one *stream*: the lines of all their journal files,
//! numbered from 1 without gaps.
//!
//! 1. The collector gives each new line the next number of the stream and a digest that
//!    identifies it: a [`JournalRecord`]. It keeps the record on disk until the server
//!    has it.
//! 2. It sends its oldest unconfirmed records together, as a [`JournalBatch`].
//! 3. The server stores them, then answers with a [`BatchReceipt`] that says what
//!    became of each record.
//! 4. The collector drops the records that the receipt lists as `accepted` or
//!    `duplicates`. It sends those that the receipt does not mention again. If one was
//!    `rejected`, it stops until somebody tells it to try again.
//!
//! If a receipt gets lost, the collector sends the same records again and gets them
//! back as `duplicates`. So a record may be sent any number of times, and is stored
//! once.
//!
//! The server reads the records strictly in order. If a number is missing, because its
//! record was rejected or never arrived, everything after it is held back: later records
//! are stored, but the server does not learn from them yet.
//! [`BatchReceipt::processed_through`] shows this.
//!
//! ```
//! use edd_journal_protocol::{
//!     BatchReceipt, JournalBatch, JournalRecord, SCHEMA_VERSION, event_id,
//! };
//!
//! // The collector: the first line of a journal file, with its line ending.
//! let line = "{\"timestamp\":\"3311-02-03T04:05:06Z\",\"event\":\"Music\"}\r\n";
//! let record = JournalRecord {
//!     sequence: 1,
//!     file_id: "synthetic-file".into(),
//!     byte_offset: 0,
//!     raw_line: line.into(),
//!     event_id: event_id("synthetic-file", 0, line),
//! };
//! let batch = JournalBatch {
//!     schema_version: SCHEMA_VERSION,
//!     collector_id: "synthetic-collector".into(),
//!     stream_id: "synthetic-stream".into(),
//!     batch_id: "synthetic-batch".into(),
//!     records: vec![record],
//! };
//!
//! // The server: check that the line arrived as it was sent, store it, confirm it.
//! let received = &batch.records[0];
//! assert_eq!(received.expected_event_id(), received.event_id);
//! let receipt = BatchReceipt {
//!     schema_version: SCHEMA_VERSION,
//!     batch_id: batch.batch_id.clone(),
//!     accepted: vec![received.event_id.clone()],
//!     duplicates: vec![],
//!     rejected: vec![],
//!     received_through: 1,
//!     processed_through: 1,
//! };
//!
//! // The collector: nothing is left to send.
//! let is_confirmed = |id| receipt.accepted.contains(id) || receipt.duplicates.contains(id);
//! assert!(batch.records.iter().all(|record| is_confirmed(&record.event_id)));
//! ```
//!
//! # Sending companion files
//!
//! The game overwrites a companion file whenever its content changes, so there is
//! nothing to number. The collector sends each new version whole, as a
//! [`CompanionSnapshot`], and the server keeps the one that arrived last. (It also keeps
//! earlier markets and routes.) The collector does not look at a file again while a version
//! of it still waits to be sent. So versions can be missed, but the current one arrives in
//! the end.
//!
//! # Files that the server keeps
//!
//! Two modules describe files that the server writes for itself and that its backup
//! copies. They are here so that both can read them. The collector does not use them.
//!
//! - [`route_history`]: the routes that the commander plotted, and what the galaxy
//!   catalog knew about the systems on them at that time.
//! - [`expeditions`]: the commander's planned exploration trips.
//!
//! The *galaxy catalog* is the server's database of the known galaxy, the PostgreSQL schema
//! `galaxy`. It usually begins with a *dump*, a file with the systems that players have
//! reported, and is kept up to date with the reports that players publish. It is public,
//! while the two files are private.
//!
//! # What the messages contain
//!
//! Journals and companion files are private: they say where a commander is, and hold
//! chat messages. [`JournalBatch`], [`JournalRecord`] and [`CompanionSnapshot`] print
//! that content with `{:?}`, so do not write them to a log.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod expeditions;
pub mod route_history;

/// The version of the journal messages, sent as `schema_version`.
///
/// The server refuses a batch with another version, and the collector refuses such a
/// receipt. Raise it only for a change that the other side would misread.
pub const SCHEMA_VERSION: u32 = 1;
/// The longest journal line and the largest companion file that can be sent: 1 MiB.
///
/// Counted in bytes of the original text. The collector stops with an error at anything
/// longer, and sends nothing that comes after it.
pub const MAX_RECORD_BYTES: usize = 1024 * 1024;
/// The largest [`JournalBatch`], counted in bytes of its JSON: 4 MiB. The server refuses
/// a larger one.
pub const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
/// The most records in one [`JournalBatch`].
///
/// The server refuses a batch with more. The collector fills a batch until it reaches
/// this or [`MAX_BATCH_BYTES`], whichever comes first.
pub const MAX_BATCH_RECORDS: usize = 256;

/// The companion files that the collector sends by default.
///
/// - `Status.json`: what the commander is doing right now, such as flying or walking.
/// - `Cargo.json`: what is in the cargo hold.
/// - `Market.json`, `Outfitting.json`, `Shipyard.json`: what a station sells, from the last
///   time that the commander opened that screen.
/// - `ModulesInfo.json`: the modules of the current ship.
/// - `NavRoute.json`: the plotted route.
/// - `Backpack.json`, `ShipLocker.json`: items that the commander carries on foot, and has
///   stored.
/// - `FCMaterials.json`: what the bartender of a fleet carrier trades.
///
/// The collector can be told to send others too, for example one that a game update adds.
/// So a name that is missing here is not wrong: see [`valid_companion_name`].
pub const COMPANION_FILES: &[&str] = &[
	"Status.json",
	"Cargo.json",
	"Market.json",
	"Outfitting.json",
	"Shipyard.json",
	"ModulesInfo.json",
	"NavRoute.json",
	"Backpack.json",
	"ShipLocker.json",
	"FCMaterials.json",
];

/// Whether a companion file may have this name.
///
/// A name has at most 64 bytes and consists of ASCII letters, digits and underscores,
/// followed by `.json`. It can't contain a path, so it is safe to use as the name of
/// a file on the server. It need not be one of the [`COMPANION_FILES`].
///
/// ```
/// use edd_journal_protocol::valid_companion_name;
///
/// assert!(valid_companion_name("NavRoute.json"));
/// assert!(valid_companion_name("AddedByAnUpdate.json"));
/// assert!(!valid_companion_name("../NavRoute.json"));
/// ```
#[must_use]
pub fn valid_companion_name(name: &str) -> bool {
	name.len() <= 64
		&& name.strip_suffix(".json").is_some_and(|stem| {
			!stem.is_empty() && stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
		})
}

/// One version of a companion file, as the collector found it.
///
/// Snapshots are sent one by one, apart from the journal, and have no numbers. The server
/// takes the one that arrives last for the latest, and does not compare the times. If it
/// already has this content as the latest, it changes nothing.
///
/// Unlike the journal messages, a snapshot with an unknown field can't be deserialized.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CompanionSnapshot {
	/// The version of this message: always 1. It is counted apart from
	/// [`SCHEMA_VERSION`], which is for the journal.
	pub schema_version: u32,
	/// The collector that sent it: see [`JournalBatch::collector_id`].
	pub collector_id: String,
	/// The name of the file without its folder, such as `Cargo.json`.
	pub name: String,
	/// When the collector read the file, in Unix seconds by the clock of the gaming PC.
	/// That clock can be wrong. The game's own time is inside `content`.
	pub captured_at_unix: u64,
	/// The exact text of the file, including formatting and trailing whitespace.
	pub content: String,
	/// The SHA-256 digest of `content`, in lowercase hexadecimal.
	pub sha256: String,
}

impl CompanionSnapshot {
	/// Whether the snapshot is complete and can be stored.
	///
	/// It is if the version is 1, the name passes [`valid_companion_name`], the content
	/// is a JSON object of at most [`MAX_RECORD_BYTES`], and the digest matches. So a
	/// file of which the game had written only a part does not pass. It does not check
	/// who sent it: compare `collector_id` yourself.
	#[must_use]
	pub fn valid(&self) -> bool {
		self.schema_version == 1
			&& valid_companion_name(&self.name)
			&& self.content.len() <= MAX_RECORD_BYTES
			&& self.sha256 == format!("{:x}", Sha256::digest(self.content.as_bytes()))
			&& serde_json::from_str::<serde_json::Value>(&self.content).is_ok_and(|v| v.is_object())
	}
}

/// Journal records that are sent together.
///
/// The server answers with a [`BatchReceipt`], or refuses the whole batch and stores
/// nothing of it. It refuses if
///
/// - the collector is not the one that it expects,
/// - the stream is not the one that the commander's journal began with,
/// - the version is not [`SCHEMA_VERSION`],
/// - the stream or batch ID is empty or longer than 128 bytes, or
/// - the batch is larger than [`MAX_BATCH_RECORDS`] or [`MAX_BATCH_BYTES`].
///
/// All journal messages ignore unknown fields when they are deserialized.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalBatch {
	/// The version of the message: [`SCHEMA_VERSION`].
	pub schema_version: u32,
	/// Names the collector that sends it. The collector was given the name when it was set
	/// up, and the server has to know it.
	///
	/// One collector can send the journals of several commanders, so this does not say whose
	/// records these are. The HTTP request does.
	pub collector_id: String,
	/// The stream that the numbers in [`JournalRecord::sequence`] belong to: a random
	/// UUID that the collector stores beside its unsent records.
	///
	/// A collector that lost these files begins a new stream, and counts from 1 again. The
	/// server never joins it to the old one. It refuses the new stream, or takes it for the
	/// journal of another commander.
	pub stream_id: String,
	/// A new UUID for each attempt to send. The receipt repeats it, so that the
	/// collector can tell which batch was answered.
	pub batch_id: String,
	/// The oldest records that are not confirmed yet, in the order of their numbers.
	pub records: Vec<JournalRecord>,
}

/// One line of a journal file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JournalRecord {
	/// The number of the line in its stream. The first is 1, and the count goes on
	/// without gaps from one journal file to the next.
	pub sequence: u64,
	/// Identifies the journal file within the stream: 1 to 256 bytes.
	///
	/// The server only compares it, so any text will do that stays the same for a file and
	/// differs from that of every other file. It should not reveal the name or the
	/// folder. The Eddington collector uses a digest that includes a random UUID, and
	/// makes up a new one when it notices that the file was replaced or cut short.
	pub file_id: String,
	/// How many bytes of the file come before this line.
	pub byte_offset: u64,
	/// The exact line that the game wrote, including the `\n` or `\r\n` at its end.
	/// At most [`MAX_RECORD_BYTES`]. A line without an ending is not finished yet, and
	/// must not be sent.
	pub raw_line: String,
	/// Identifies the record: the result of [`event_id`] for the three fields above.
	pub event_id: String,
}

impl JournalRecord {
	/// Computes what [`event_id`](Self::event_id) has to be.
	///
	/// If the field differs, the record was damaged or put together wrongly.
	#[must_use]
	pub fn expected_event_id(&self) -> String {
		event_id(&self.file_id, self.byte_offset, &self.raw_line)
	}
}

/// Computes the ID of a journal line from its file, its place there and its text.
///
/// The arguments are the fields of [`JournalRecord`] with the same names. The same
/// arguments always give the same ID, which is how the server recognizes a record that was
/// sent before.
///
/// The ID is a SHA-256 digest in lowercase hexadecimal, of these bytes: the length of
/// `file_id` as a big-endian `u64`, `file_id`, `byte_offset` as a big-endian `u64`,
/// and `raw_line`.
#[must_use]
pub fn event_id(file_id: &str, byte_offset: u64, raw_line: &str) -> String {
	let mut hash = Sha256::new();
	hash.update((file_id.len() as u64).to_be_bytes());
	hash.update(file_id.as_bytes());
	hash.update(byte_offset.to_be_bytes());
	hash.update(raw_line.as_bytes());
	format!("{:x}", hash.finalize())
}

/// The server's answer to a [`JournalBatch`].
///
/// `accepted`, `duplicates` and `rejected` name records of the batch by their
/// [`event_id`](JournalRecord::event_id). One that is in none of them was not stored: send
/// it again. Unless a batch contains a record twice, none is in two of the lists.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchReceipt {
	/// The version of the message: [`SCHEMA_VERSION`].
	pub schema_version: u32,
	/// The [`JournalBatch::batch_id`] that this answers.
	pub batch_id: String,
	/// Records that were new. They are safely stored, so the collector can drop them.
	pub accepted: Vec<String>,
	/// Records that the server already had, with the same number and content. The
	/// collector can drop them too.
	pub duplicates: Vec<String>,
	/// Records that the server will not store. The others in the batch are not affected.
	pub rejected: Vec<RecordRejection>,
	/// The server has every record of the stream up to this number. It can have later
	/// ones too, with a gap before them.
	pub received_through: u64,
	/// The server has read every record up to this number to update what it knows about
	/// the commander. It is never above `received_through`. A record counts as read
	/// even if the server did not understand its event.
	pub processed_through: u64,
}

/// A journal record that the server refused.
///
/// Sending it again gives the same answer, except for `sequence_gap_too_large`, which goes
/// away when the missing records have arrived. So the collector keeps the record, and
/// neither reads nor sends anything more for this commander until somebody tells it to try
/// again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordRejection {
	/// The [`JournalRecord::event_id`] of the record.
	pub event_id: String,
	/// Why, as a fixed word. A newer server can send others.
	///
	/// - `sequence_must_start_at_one`: the number is 0.
	/// - `invalid_file_id`: `file_id` is empty or longer than 256 bytes.
	/// - `record_too_large`: the line is longer than [`MAX_RECORD_BYTES`].
	/// - `incomplete_line`: the line does not end with `\n`.
	/// - `multiple_lines`: there is a `\n` before the end.
	/// - `offset_overflow`: the end of the line has no offset that fits a `u64`.
	/// - `digest_mismatch`: `event_id` is not what [`event_id`] computes.
	/// - `sequence_conflict`: the number belongs to another record.
	/// - `sequence_content_conflict`: the number and ID are known, with other content.
	/// - `event_sequence_conflict`: the ID is known under another number.
	/// - `sequence_gap_too_large`: the number is more than 100,000 above what
	///   [`BatchReceipt::received_through`] was before this batch.
	pub reason: String,
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn opaque_line_preserves_future_fields_unsigned_ids_and_crlf() {
		let raw = "{\"event\":\"Future\",\"id\":18446744073709551615}\r\n";
		let record = JournalRecord {
			sequence: 1,
			file_id: "opaque-file".into(),
			byte_offset: 0,
			raw_line: raw.into(),
			event_id: event_id("opaque-file", 0, raw),
		};
		let decoded: JournalRecord =
			serde_json::from_slice(&serde_json::to_vec(&record).unwrap()).unwrap();
		assert_eq!(record, decoded);
		assert_eq!(record.raw_line.as_bytes(), raw.as_bytes());
	}

	#[test]
	fn identity_binds_file_offset_and_exact_content() {
		let id = event_id("a", 0, "{}\n");
		assert_ne!(id, event_id("a", 1, "{}\n"));
		assert_ne!(id, event_id("b", 0, "{}\n"));
		assert_ne!(id, event_id("a", 0, "{}\r\n"));
	}
}
