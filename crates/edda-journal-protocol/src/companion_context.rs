//! Private context references for a staged v2 transport. Validation here proves
//! wire/binding shape only; the server must verify the retained journal authority.
use super::{CompanionSnapshot, JournalRecord};
use serde::{Deserialize, Serialize};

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
	pub fn valid(&self) -> bool {
		sequence(self.sequence) && digest(&self.event_id)
	}
	/// Equality with a journal record is not enrollment/contiguity verification.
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
	pub fn mapping_supported(&self) -> bool {
		self.mapping_revision == MARKET_CONTEXT_MAPPING_REVISION
	}
	/// A well-formed attachment still has no authority until server verification.
	pub fn valid_for(&self, snapshot: &CompanionSnapshot) -> bool {
		if !snapshot.valid() || snapshot.name != "Market.json" {
			return false;
		}
		#[derive(Deserialize)]
		struct Identity {
			#[serde(rename = "MarketID")]
			market_id: serde_json::Value,
			timestamp: String,
			event: String,
		}
		let Ok(raw) = serde_json::from_str::<Identity>(&snapshot.content) else {
			return false;
		};
		let raw_id = raw
			.market_id
			.as_u64()
			.or_else(|| raw.market_id.as_str().and_then(game_id));
		self.mapping_revision > 0
			&& identifier(&self.stream_id)
			&& digest(&self.snapshot_sha256)
			&& self.snapshot_sha256 == snapshot.sha256
			&& game_id(&self.market_id).is_some_and(|id| Some(id) == raw_id)
			&& !self.original_timestamp.is_empty()
			&& self.original_timestamp.len() <= 64
			&& raw.timestamp == self.original_timestamp
			&& raw.event == "Market"
			&& self.fileheader.valid()
			&& self.market_event.valid()
			&& self.fileheader.sequence < self.market_event.sequence
			&& sequence(self.captured_through)
			&& self.market_event.sequence <= self.captured_through
			&& serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_MARKET_CONTEXT_BYTES)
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
	pub fn valid(&self) -> bool {
		self.schema_version == 2
			&& self.snapshot.valid()
			&& self.snapshot.name == "Market.json"
			&& identifier(&self.snapshot.collector_id)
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
	pub fn snapshot(&self) -> &CompanionSnapshot {
		match self {
			Self::V1(snapshot) => snapshot,
			Self::V2(upload) => &upload.snapshot,
		}
	}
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
