//! Private context references for a staged v2 transport. Validation here proves
//! wire/binding shape only; the server must verify the retained journal authority.
use super::{CompanionSnapshot, JournalRecord};
use serde::{Deserialize, Serialize};

#[cfg(test)]
thread_local! {
	static IDENTITY_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub const MARKET_CONTEXT_MAPPING_REVISION: u32 = 1;
pub const MAX_MARKET_CONTEXT_BYTES: usize = 16 * 1024;

fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn identifier(value: &str) -> bool {
	!value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}
fn sequence(value: u64) -> bool {
	value > 0
}
fn game_id(value: &str) -> Option<u64> {
	value
		.parse::<u64>()
		.ok()
		.filter(|id| id.to_string() == value)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalReference {
	pub sequence: u64,
	pub event_id: String,
}
impl JournalReference {
	#[must_use]
	pub fn valid(&self) -> bool {
		sequence(self.sequence) && digest(&self.event_id)
	}
	/// Equality with a journal record is not enrollment/contiguity verification.
	#[must_use]
	pub fn matches(&self, record: &JournalRecord) -> bool {
		self.valid()
			&& self.sequence == record.sequence
			&& self.event_id == record.event_id
			&& record.expected_event_id() == record.event_id
	}
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketContextAttachmentV2 {
	pub mapping_revision: u32,
	pub stream_id: String,
	pub snapshot_sha256: String,
	/// Canonical decimal u64; no signed conversion or transport number encoding.
	pub market_id: String,
	/// Exact timestamp spelling inside the original Market.json, not receipt time.
	pub original_timestamp: String,
	pub fileheader: JournalReference,
	pub market_event: JournalReference,
	pub captured_through: u64,
}
impl MarketContextAttachmentV2 {
	/// Unsupported positive revisions can be durably captured but never normalized
	/// through this revision's verifier.
	#[must_use]
	pub fn mapping_supported(&self) -> bool {
		self.mapping_revision == MARKET_CONTEXT_MAPPING_REVISION
	}
	fn metadata_admitted(&self) -> bool {
		self.mapping_revision > 0
			&& identifier(&self.stream_id)
			&& digest(&self.snapshot_sha256)
			&& self.market_id.len() <= 20
			&& game_id(&self.market_id).is_some()
			&& !self.original_timestamp.is_empty()
			&& self.original_timestamp.len() <= 64
			&& self.fileheader.valid()
			&& self.market_event.valid()
			&& self.fileheader.sequence < self.market_event.sequence
			&& sequence(self.captured_through)
			&& self.market_event.sequence <= self.captured_through
			&& serde_json::to_writer(MetadataSize(MAX_MARKET_CONTEXT_BYTES), self).is_ok()
	}
	/// A well-formed attachment still has no authority until server verification.
	#[must_use]
	pub fn valid_for(&self, snapshot: &CompanionSnapshot) -> bool {
		#[derive(Deserialize)]
		struct Identity {
			#[serde(rename = "MarketID")]
			market_id: serde_json::Value,
			timestamp: String,
			event: String,
		}
		// Admit all metadata before even the v1 raw JSON validity parser runs.
		if !self.metadata_admitted() || snapshot.name != "Market.json" || !snapshot.valid() {
			return false;
		}
		#[cfg(test)]
		IDENTITY_DECODES.with(|count| count.set(count.get() + 1));
		let Ok(raw) = serde_json::from_str::<Identity>(&snapshot.content) else {
			return false;
		};
		let raw_id = raw
			.market_id
			.as_u64()
			.or_else(|| raw.market_id.as_str().and_then(game_id));
		self.snapshot_sha256 == snapshot.sha256
			&& game_id(&self.market_id).is_some_and(|id| Some(id) == raw_id)
			&& raw.timestamp == self.original_timestamp
			&& raw.event == "Market"
	}
}

// Count encoded bytes while serializing; never allocate an unbounded Vec merely
// to reject oversized metadata. Field-length checks precede this bounded writer.
struct MetadataSize(usize);
impl std::io::Write for MetadataSize {
	fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
		if bytes.len() > self.0 {
			return Err(std::io::Error::other("market context metadata limit"));
		}
		self.0 -= bytes.len();
		Ok(bytes.len())
	}
	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanionUploadV2 {
	pub schema_version: u32,
	/// Existing v1 snapshot is preserved verbatim, including capture clock/content.
	pub snapshot: CompanionSnapshot,
	/// None means captured without proof, never permission to invent a location.
	pub observation_context: Option<MarketContextAttachmentV2>,
}
impl CompanionUploadV2 {
	#[must_use]
	pub fn valid(&self) -> bool {
		self.schema_version == 2
			&& self.snapshot.name == "Market.json"
			&& identifier(&self.snapshot.collector_id)
			&& self
				.observation_context
				.as_ref()
				.is_none_or(MarketContextAttachmentV2::metadata_admitted)
			&& self.snapshot.valid()
			&& self
				.observation_context
				.as_ref()
				.is_none_or(|proof| proof.valid_for(&self.snapshot))
	}
}

/// Additive dual decoder. Existing v1 serialization and validation are unchanged.
/// No API route or collector starts using v2 merely by compiling these types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CompanionUpload {
	V2(CompanionUploadV2),
	V1(CompanionSnapshot),
}
impl CompanionUpload {
	#[must_use]
	pub fn snapshot(&self) -> &CompanionSnapshot {
		match self {
			Self::V1(snapshot) => snapshot,
			Self::V2(upload) => &upload.snapshot,
		}
	}
	#[must_use]
	pub fn valid(&self) -> bool {
		match self {
			Self::V1(snapshot) => snapshot.valid(),
			Self::V2(upload) => upload.valid(),
		}
	}
}

#[cfg(test)]
#[path = "companion_context_tests.rs"]
mod tests;
