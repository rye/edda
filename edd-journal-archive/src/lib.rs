//! The file format of the server's journal archive.
//!
//! When the Eddington server receives journal lines, it writes them to files before it
//! tells the collector that it has them. The folder with these files is the *archive*.
//! This crate defines what is in one archive file, and reads it with a limit on its size.
//! The lines themselves are [`JournalRecord`]s, which `edd-journal-protocol` explains.
//!
//! # The archive folder
//!
//! An archive holds one *stream*: the journal lines of one commander. It has two folders
//! with files, one for each [`ArtifactKind`]:
//!
//! - `batches/`: each file is an [`ArchiveBatch`], the new records of one request. The
//!   name is a random UUID, so it says nothing about the content.
//! - `records/`: each file is a single [`StoredRecord`], named after its number in the
//!   stream. This is the older layout. Such files are still read.
//!
//! A finished file is not changed afterwards. The records of a file need not follow each
//! other in the stream, and the names of the files in `batches/` do not give an order. To
//! read a whole archive in order, sort the records by [`JournalRecord::sequence`].
//!
//! The server stores each record only once. If a number is there twice and both records are
//! equal, with their time of arrival, one of them is enough. But for a commander without an
//! index in PostgreSQL, the server refuses to open the archive then. If the records differ,
//! the archive is damaged.
//!
//! Beside the two folders there are other files, which this crate knows nothing about.
//! The server, `edd-ingest-api`, writes most of them:
//!
//! - `enrollment.json` names the collector and the stream.
//! - `store.lock` is locked by the server, and by most tools, while they use the archive.
//! - `companion/` has the companion files, and what the server keeps from them, such as
//!   old markets.
//! - `processing.jsonl` is a log of how the server read each record, if the commander has
//!   no index in PostgreSQL.
//! - `.commander-authority`, and others that begin with `.commander-`, belong to
//!   `edd-commander`.
//! - `.restore-incomplete` is only in a restored backup that must not be used yet.
//!
//! # The crates that handle records
//!
//! A record goes from the gaming PC to the archive, and may be copied from there:
//!
//! 1. `edd-collector`, the program on the gaming PC, reads the line from the journal file.
//!    It keeps the record on its own disk until the server confirms it.
//! 2. The server, `edd-ingest-api`, receives the record and writes it to the archive in
//!    the format of this crate. Then it confirms the record. If the commander
//!    has an index in PostgreSQL, the server leaves the writing to `edd-commander`, which
//!    also indexes the file before the server confirms anything.
//! 3. `edd-commander-state` works out the state of the commander from the records. The
//!    server starts over with record 1 each time it starts. With an index,
//!    `edd-commander` also saves a part of the state there after each step, and that part
//!    goes on where it stopped. The operator's tools in `edd-runtime` use `edd-commander`
//!    too: to set up a commander, to check a backup, and to change to a newer parser.
//! 4. `edd-private-journal` can copy the records of an archive into PostgreSQL for
//!    queries. The command `eddington journal-projector` does this, and a backup checks
//!    the copy.
//!
//! The archive is what counts. What `edd-commander` and `edd-private-journal` keep in
//! PostgreSQL about a record can be made again from it.
//!
//! # What this crate leaves to its callers
//!
//! It does not open, create or lock files. After decoding, compare
//! [`ArchiveBatch::archive_version`] with [`ARCHIVE_VERSION`], and check each record:
//! `record_metadata` of `edd-commander` does that, and
//! [`JournalRecord::expected_event_id`] computes its digest again.
//!
//! ```
//! use edd_journal_archive::{
//!     ARCHIVE_VERSION, ArchiveBatch, DecodeMode, MAX_ARTIFACT_BYTES, StoredRecord, decode_batch,
//!     read_bytes,
//! };
//! use edd_journal_protocol::{JournalRecord, event_id};
//!
//! // The server received one line, and writes it to a file.
//! let line = "{\"timestamp\":\"3311-02-03T04:05:06Z\",\"event\":\"Music\"}\r\n";
//! let record = JournalRecord {
//!     sequence: 1,
//!     file_id: "synthetic-file".into(),
//!     byte_offset: 0,
//!     raw_line: line.into(),
//!     event_id: event_id("synthetic-file", 0, line),
//! };
//! let stored = StoredRecord { record, received_at_unix: 1_770_091_446 };
//! let file = serde_json::to_vec(&ArchiveBatch::new(vec![stored.clone()])?)?;
//!
//! // Later, somebody reads the file. Here the bytes stand in for an open file.
//! let bytes = read_bytes(&mut file.as_slice(), MAX_ARTIFACT_BYTES)?;
//! let batch = decode_batch(&bytes, DecodeMode::Strict)?;
//! assert_eq!(batch.archive_version, ARCHIVE_VERSION);
//! assert_eq!(batch.records, [stored]);
//! # Ok::<(), anyhow::Error>(())
//! ```
use anyhow::{Context, Result, ensure};
use edd_journal_protocol::{JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS};
use serde::{
	Deserialize, Deserializer, Serialize,
	de::{IgnoredAny, SeqAccess, Visitor},
};
use std::{fmt, io::Read, str::FromStr};

/// The version of the batch format that this crate writes, stored as
/// [`ArchiveBatch::archive_version`].
///
/// Files with a single record have no version.
pub const ARCHIVE_VERSION: u32 = 1;
/// The largest archive file that can be read, in bytes: 8 MiB.
///
/// This is twice [`MAX_BATCH_BYTES`], because the stored form of a batch can be larger
/// than the message that brought it.
pub const MAX_ARTIFACT_BYTES: u64 = (MAX_BATCH_BYTES * 2) as u64;

/// A journal line as the archive keeps it: the record, and when it arrived.
///
/// The line is private, so do not write this or an [`ArchiveBatch`] to a log.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredRecord {
	/// The record exactly as the collector sent it.
	pub record: JournalRecord,
	/// When the server received the record, in Unix seconds by the server's clock.
	///
	/// The records of one request share it. The game's own time is in the journal line,
	/// and can be much earlier: the collector also sends old journals.
	pub received_at_unix: u64,
}

/// The content of a file in `batches/`: records that the server stored together.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveBatch {
	/// The version of the format. It is [`ARCHIVE_VERSION`] in a new batch, but decoding
	/// accepts any number, so check it.
	pub archive_version: u32,
	/// The records, in the order in which they were stored. They can have gaps between
	/// their numbers.
	///
	/// Decoding refuses more than [`MAX_BATCH_RECORDS`], but accepts an empty list.
	#[serde(deserialize_with = "records")]
	pub records: Vec<StoredRecord>,
}
impl ArchiveBatch {
	/// Creates a batch of the current version from some records.
	///
	/// # Errors
	///
	/// Returns an error if there are no records, or more than [`MAX_BATCH_RECORDS`].
	pub fn new(records: Vec<StoredRecord>) -> Result<Self> {
		ensure!(
			!records.is_empty() && records.len() <= MAX_BATCH_RECORDS,
			"invalid bounded archive batch record count"
		);
		Ok(Self {
			archive_version: ARCHIVE_VERSION,
			records,
		})
	}
}

/// Creates the JSON of an [`ArchiveBatch`] of the current version from borrowed records.
///
/// It decodes to the same batch as a serialized [`ArchiveBatch::new`]. The fields can be
/// in another order, because a JSON value has its own.
///
/// # Errors
///
/// Returns an error if there are no records, or more than [`MAX_BATCH_RECORDS`].
pub fn batch_value(records: &[StoredRecord]) -> Result<serde_json::Value> {
	ensure!(
		!records.is_empty() && records.len() <= MAX_BATCH_RECORDS,
		"invalid bounded archive batch record count"
	);
	Ok(serde_json::json!({"archive_version":ARCHIVE_VERSION,"records":records}))
}

fn records<'de, D: Deserializer<'de>>(
	input: D,
) -> std::result::Result<Vec<StoredRecord>, D::Error> {
	struct Records;
	impl<'de> Visitor<'de> for Records {
		type Value = Vec<StoredRecord>;
		fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
			write!(
				formatter,
				"at most {MAX_BATCH_RECORDS} stored journal records"
			)
		}
		fn visit_seq<A: SeqAccess<'de>>(
			self,
			mut seq: A,
		) -> std::result::Result<Self::Value, A::Error> {
			let mut output =
				Vec::with_capacity(seq.size_hint().unwrap_or(0).min(MAX_BATCH_RECORDS));
			loop {
				if output.len() == MAX_BATCH_RECORDS {
					return if seq.next_element::<IgnoredAny>()?.is_some() {
						Err(serde::de::Error::custom(
							"archive batch record count exceeds limit",
						))
					} else {
						Ok(output)
					};
				}
				match seq.next_element()? {
					Some(record) => output.push(record),
					None => return Ok(output),
				}
			}
		}
	}
	input.deserialize_seq(Records)
}

/// What [`decode_batch`] does with a field that it does not know.
///
/// This is only about the fields beside `archive_version` and `records`. Unknown fields
/// inside a record are ignored in both modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeMode {
	/// Ignores the field.
	Compatible,
	/// Refuses the file. Use this if you must not overlook anything in it.
	Strict,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictBatch {
	archive_version: u32,
	#[serde(deserialize_with = "records")]
	records: Vec<StoredRecord>,
}

/// Reads a batch from the bytes of a file in `batches/`.
///
/// The version, the number of records and the records themselves still need checking; see
/// [`ArchiveBatch`].
///
/// # Errors
///
/// Returns an error if there are more than [`MAX_ARTIFACT_BYTES`] bytes or more than
/// [`MAX_BATCH_RECORDS`] records, if the bytes are not the JSON of a batch, or if `mode`
/// refuses a field.
pub fn decode_batch(bytes: &[u8], mode: DecodeMode) -> Result<ArchiveBatch> {
	ensure!(
		bytes.len() as u64 <= MAX_ARTIFACT_BYTES,
		"archive artifact exceeds byte limit"
	);
	Ok(match mode {
		DecodeMode::Compatible => serde_json::from_slice(bytes)?,
		DecodeMode::Strict => {
			let batch: StrictBatch = serde_json::from_slice(bytes)?;
			ArchiveBatch {
				archive_version: batch.archive_version,
				records: batch.records,
			}
		}
	})
}

/// Reads the only record from the bytes of a file in `records/`.
///
/// It does not check the record itself. Unknown fields are ignored.
///
/// # Errors
///
/// Returns an error if there are more than [`MAX_ARTIFACT_BYTES`] bytes, or if they are
/// not the JSON of a record.
pub fn decode_record(bytes: &[u8]) -> Result<StoredRecord> {
	ensure!(
		bytes.len() as u64 <= MAX_ARTIFACT_BYTES,
		"archive artifact exceeds byte limit"
	);
	Ok(serde_json::from_slice(bytes)?)
}

/// Reads everything from a reader, and stops with an error if it is more than
/// `max_bytes`.
///
/// Use it instead of asking for the size of a file first, since the file may grow in
/// between. Opening the right file, and checking its permissions and locks, is up to the
/// caller.
///
/// # Errors
///
/// Returns an error if `max_bytes` is 0 or above [`MAX_ARTIFACT_BYTES`], or if the reader
/// fails or returns more than `max_bytes`.
pub fn read_bytes(reader: &mut impl Read, max_bytes: u64) -> Result<Vec<u8>> {
	ensure!(
		(1..=MAX_ARTIFACT_BYTES).contains(&max_bytes),
		"invalid finite archive read bound"
	);
	let mut bytes = Vec::new();
	reader.take(max_bytes + 1).read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() as u64 <= max_bytes,
		"archive grew beyond bounded read limit"
	);
	Ok(bytes)
}

/// The two kinds of archive files, called *artifacts* in the database and in reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
	/// A file in `batches/` with one or more records that were stored together.
	Batch,
	/// A file in `records/` with a single record, from before there were batches.
	Legacy,
}

impl ArtifactKind {
	/// Both kinds, in the order in which a program should read their folders: the older
	/// one first.
	pub const ALL: [Self; 2] = [Self::Legacy, Self::Batch];

	/// The name of the kind in the database and in JSON: `batch` or `legacy`.
	///
	/// It is not the name of the folder, which [`ArtifactKind::folder`] gives.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Batch => "batch",
			Self::Legacy => "legacy",
		}
	}

	/// The folder of the archive that has these files: `batches` or `records`.
	#[must_use]
	pub const fn folder(self) -> &'static str {
		match self {
			Self::Batch => "batches",
			Self::Legacy => "records",
		}
	}

	/// Whether `key` is a possible file name for this kind. It does not look for the
	/// file.
	///
	/// A batch is named after a UUID in lowercase, and a single record after its number
	/// with 20 digits. Both end in `.json`. A path is never valid, so a key from
	/// elsewhere cannot lead out of the folder.
	#[must_use]
	pub fn is_valid_key(self, key: &str) -> bool {
		let Some(stem) = key.strip_suffix(".json") else {
			return false;
		};
		match self {
			Self::Legacy => {
				stem.len() == 20
					&& stem.bytes().all(|b| b.is_ascii_digit())
					&& stem.parse::<u64>().is_ok_and(|n| n > 0)
			}
			Self::Batch => {
				stem.len() == 36
					&& stem.bytes().enumerate().all(|(n, b)| {
						if [8, 13, 18, 23].contains(&n) {
							b == b'-'
						} else {
							b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
						}
					})
			}
		}
	}
}

impl FromStr for ArtifactKind {
	type Err = anyhow::Error;

	fn from_str(kind: &str) -> Result<Self> {
		let mut kinds = Self::ALL.into_iter();
		kinds
			.find(|known| known.as_str() == kind)
			.context("unsupported raw artifact kind")
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn stored() -> StoredRecord {
		let raw_line =
			"{\"event\":\"Unknown\",\"SystemAddress\":18446744073709551615}\r\n".to_owned();
		let file_id = "opaque\0file".to_owned();
		let byte_offset = u64::MAX - raw_line.len() as u64;
		StoredRecord {
			record: JournalRecord {
				sequence: u64::MAX,
				event_id: edd_journal_protocol::event_id(&file_id, byte_offset, &raw_line),
				file_id,
				byte_offset,
				raw_line,
			},
			received_at_unix: u64::MAX,
		}
	}
	#[test]
	fn record_and_batch_bytes_keep_opaque_values_and_existing_layout() -> Result<()> {
		let record = stored();
		let bytes = serde_json::to_vec(&record)?;
		assert_eq!(
			String::from_utf8(bytes.clone())?,
			format!(
				"{{\"record\":{},\"received_at_unix\":{}}}",
				serde_json::to_string(&record.record)?,
				record.received_at_unix
			)
		);
		assert_eq!(decode_record(&bytes)?, record);
		let batch = ArchiveBatch {
			archive_version: ARCHIVE_VERSION,
			records: vec![record.clone()],
		};
		let bytes = serde_json::to_vec(&batch)?;
		for mode in [DecodeMode::Compatible, DecodeMode::Strict] {
			assert_eq!(decode_batch(&bytes, mode)?.records, vec![record.clone()]);
		}
		assert_eq!(
			serde_json::to_value(&batch)?,
			serde_json::json!({"archive_version":1,"records":[record]})
		);
		assert_eq!(batch_value(&batch.records)?, serde_json::to_value(&batch)?);
		Ok(())
	}
	#[test]
	fn bounded_codec_preserves_extension_policy_and_refuses_excess_records() -> Result<()> {
		let mut value = serde_json::json!({"archive_version":1,"records":[],"extension":true});
		decode_batch(&serde_json::to_vec(&value)?, DecodeMode::Compatible).unwrap();
		decode_batch(&serde_json::to_vec(&value)?, DecodeMode::Strict).unwrap_err();
		value.as_object_mut().unwrap().remove("extension");
		value["records"] = serde_json::to_value(vec![stored(); MAX_BATCH_RECORDS + 1])?;
		decode_batch(&serde_json::to_vec(&value)?, DecodeMode::Compatible).unwrap_err();
		read_bytes(&mut &b"12345"[..], 4).unwrap_err();
		assert_eq!(read_bytes(&mut &b"1234"[..], 4)?, b"1234");
		Ok(())
	}
	#[test]
	fn locators_are_canonical_and_cannot_select_paths() {
		assert!(ArtifactKind::Legacy.is_valid_key("00000000000000000001.json"));
		assert!(ArtifactKind::Batch.is_valid_key("00112233-4455-6677-8899-aabbccddeeff.json"));
		for key in [
			"../00000000000000000001.json",
			"/a.json",
			"00000000000000000000.json",
			"00112233-4455-6677-8899-AABBCCDDEEFF.json",
		] {
			assert!(!ArtifactKind::Batch.is_valid_key(key));
			assert!(!ArtifactKind::Legacy.is_valid_key(key));
		}
	}
}
