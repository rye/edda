//! Versioned private raw-archive values and bounded codecs. This crate performs
//! no filesystem mutation, SQL, game interpretation, enrollment or recovery.
use anyhow::{Result, ensure};
use edda_journal_protocol::{JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{IgnoredAny, SeqAccess, Visitor},
};
use std::{fmt, io::Read};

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
#[derive(Debug, Clone, Copy)]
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

pub fn decode_record(bytes: &[u8]) -> Result<StoredRecord> {
    ensure!(
        bytes.len() as u64 <= MAX_ARTIFACT_BYTES,
        "archive artifact exceeds byte limit"
    );
    Ok(serde_json::from_slice(bytes)?)
}

/// Callers retain control of file opening, permissions, locks and authority.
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

/// Archive locators are filenames, never paths or caller-selected directories.
pub fn valid_artifact_key(kind: &str, key: &str) -> bool {
    let Some(stem) = key.strip_suffix(".json") else {
        return false;
    };
    match kind {
        "legacy" => {
            stem.len() == 20
                && stem.bytes().all(|b| b.is_ascii_digit())
                && stem.parse::<u64>().is_ok_and(|n| n > 0)
        }
        "batch" => {
            stem.len() == 36
                && stem.bytes().enumerate().all(|(n, b)| {
                    if [8, 13, 18, 23].contains(&n) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                    }
                })
        }
        _ => false,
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
                event_id: edda_journal_protocol::event_id(&file_id, byte_offset, &raw_line),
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
        assert!(decode_batch(&serde_json::to_vec(&value)?, DecodeMode::Compatible).is_ok());
        assert!(decode_batch(&serde_json::to_vec(&value)?, DecodeMode::Strict).is_err());
        value.as_object_mut().unwrap().remove("extension");
        value["records"] = serde_json::to_value(vec![stored(); MAX_BATCH_RECORDS + 1])?;
        assert!(decode_batch(&serde_json::to_vec(&value)?, DecodeMode::Compatible).is_err());
        assert!(read_bytes(&mut &b"12345"[..], 4).is_err());
        assert_eq!(read_bytes(&mut &b"1234"[..], 4)?, b"1234");
        Ok(())
    }
    #[test]
    fn locators_are_canonical_and_cannot_select_paths() {
        assert!(valid_artifact_key("legacy", "00000000000000000001.json"));
        assert!(valid_artifact_key(
            "batch",
            "00112233-4455-6677-8899-aabbccddeeff.json"
        ));
        for key in [
            "../00000000000000000001.json",
            "/a.json",
            "00000000000000000000.json",
            "00112233-4455-6677-8899-AABBCCDDEEFF.json",
        ] {
            assert!(!valid_artifact_key("batch", key));
            assert!(!valid_artifact_key("legacy", key));
        }
    }
}
