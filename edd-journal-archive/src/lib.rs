//! Versioned private raw-archive values and bounded codecs. This crate performs
//! no filesystem mutation, SQL, game interpretation, enrollment or recovery.
use anyhow::{Context, Result, ensure};
use edd_journal_protocol::{JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS};
use serde::{
	Deserialize, Deserializer, Serialize,
	de::{IgnoredAny, SeqAccess, Visitor},
};
use std::{fmt, io::Read, str::FromStr};

pub const ARCHIVE_VERSION: u32 = 1;
pub const MAX_ARTIFACT_BYTES: u64 = (MAX_BATCH_BYTES * 2) as u64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredRecord {
	pub record: JournalRecord,
	pub received_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveBatch {
	pub archive_version: u32,
	#[serde(deserialize_with = "records")]
	pub records: Vec<StoredRecord>,
}
impl ArchiveBatch {
	/// Creates a batch of the current version from some records.
	///
	/// # Errors
	///
	/// Returns an error if there are no records, or more than a batch can hold.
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

/// The online writer historically encoded through JSON Value. Preserve its
/// canonical object ordering as well as the older direct-struct encoding.
///
/// # Errors
///
/// Returns an error if there are no records, or more than a batch can hold.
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

/// Preserve each reader's existing top-level extension-field policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeMode {
	Compatible,
	Strict,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictBatch {
	archive_version: u32,
	#[serde(deserialize_with = "records")]
	records: Vec<StoredRecord>,
}

/// Reads a batch from the bytes of an archive file.
///
/// # Errors
///
/// Returns an error if the input is malformed or violates the archive format or size limits.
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

/// Reads a single record from the bytes of an archive file.
///
/// # Errors
///
/// Returns an error if the input is malformed or violates the archive format or size limits.
pub fn decode_record(bytes: &[u8]) -> Result<StoredRecord> {
	ensure!(
		bytes.len() as u64 <= MAX_ARTIFACT_BYTES,
		"archive artifact exceeds byte limit"
	);
	Ok(serde_json::from_slice(bytes)?)
}

/// Callers retain control of file opening, permissions, locks and authority.
///
/// # Errors
///
/// Returns an error if `max_bytes` is 0 or above `MAX_ARTIFACT_BYTES`, or if the reader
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

/// How a file of the archive holds its records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
	/// Several records, received together.
	Batch,
	/// One record, as the archive stored them before batches.
	Legacy,
}

impl ArtifactKind {
	pub const ALL: [Self; 2] = [Self::Legacy, Self::Batch];

	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Batch => "batch",
			Self::Legacy => "legacy",
		}
	}

	/// The folder of the archive that has these files.
	#[must_use]
	pub const fn folder(self) -> &'static str {
		match self {
			Self::Batch => "batches",
			Self::Legacy => "records",
		}
	}

	/// Whether a file of this kind can have this key. Keys are filenames, never paths or
	/// folders that a caller selects.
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
