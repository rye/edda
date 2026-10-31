//! Game-schema-independent transport shared by the thin collector and server.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_RECORD_BYTES: usize = 1024 * 1024;
pub const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BATCH_RECORDS: usize = 256;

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

pub fn valid_companion_name(name: &str) -> bool {
    name.len() <= 64
        && name.ends_with(".json")
        && name.len() > 5
        && name[..name.len() - 5]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// A sampled file, separate from journal events and their ordered stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CompanionSnapshot {
    pub schema_version: u32,
    pub collector_id: String,
    pub name: String,
    pub captured_at_unix: u64,
    /// Exact UTF-8 file contents, including formatting and trailing whitespace.
    pub content: String,
    pub sha256: String,
}

impl CompanionSnapshot {
    pub fn valid(&self) -> bool {
        self.schema_version == 1
            && valid_companion_name(&self.name)
            && self.content.len() <= MAX_RECORD_BYTES
            && self.sha256 == format!("{:x}", Sha256::digest(self.content.as_bytes()))
            && serde_json::from_str::<serde_json::Value>(&self.content).is_ok_and(|v| v.is_object())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalBatch {
    pub schema_version: u32,
    pub collector_id: String,
    pub stream_id: String,
    pub batch_id: String,
    pub records: Vec<JournalRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JournalRecord {
    /// Starts at one; increases across all files in this enrolled stream.
    pub sequence: u64,
    /// Opaque stable file identity; never an absolute path.
    pub file_id: String,
    /// Byte offset of the first byte in the original journal file.
    pub byte_offset: u64,
    /// Exact UTF-8 source line, including its final newline (and CR if present).
    pub raw_line: String,
    /// SHA-256 of file identity, byte offset, and exact raw line.
    pub event_id: String,
}

impl JournalRecord {
    pub fn expected_event_id(&self) -> String {
        event_id(&self.file_id, self.byte_offset, &self.raw_line)
    }
}

pub fn event_id(file_id: &str, byte_offset: u64, raw_line: &str) -> String {
    let mut hash = Sha256::new();
    hash.update((file_id.len() as u64).to_be_bytes());
    hash.update(file_id.as_bytes());
    hash.update(byte_offset.to_be_bytes());
    hash.update(raw_line.as_bytes());
    format!("{:x}", hash.finalize())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchReceipt {
    pub schema_version: u32,
    pub batch_id: String,
    pub accepted: Vec<String>,
    pub duplicates: Vec<String>,
    pub rejected: Vec<RecordRejection>,
    /// Durable contiguous sequence, independent of parser support.
    pub received_through: u64,
    /// Contiguous transport records examined by the server parser/reducer.
    /// Consult projection completeness; examined does not mean understood.
    pub processed_through: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordRejection {
    pub event_id: String,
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
