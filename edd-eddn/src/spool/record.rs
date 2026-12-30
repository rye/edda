//! One message as the spool stores it.
use anyhow::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Record {
	payload: Vec<u8>,
	checksum: [u8; 32],
	pub captured_at: chrono::DateTime<chrono::Utc>,
}

impl std::fmt::Debug for Record {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Record")
			.field("captured_at", &self.captured_at)
			.field("payload_len", &self.payload.len())
			.finish_non_exhaustive()
	}
}

impl Record {
	/// Encodes a message as the queue stores it, with its checksum.
	///
	/// # Errors
	/// Returns an error if the record cannot be encoded or the timestamp precedes the Unix epoch.
	pub fn encode(value: &Value, received_at: SystemTime) -> Result<Self> {
		received_at.duration_since(UNIX_EPOCH)?;
		let mut payload = serde_json::to_vec(value)?;
		payload.push(b'\n');
		Ok(Self {
			checksum: Sha256::digest(&payload).into(),
			payload,
			captured_at: received_at.into(),
		})
	}

	/// The encoded JSON line stored in SQLite and covered by the checksum.
	#[must_use]
	pub fn payload(&self) -> &[u8] {
		&self.payload
	}

	#[must_use]
	pub fn checksum(&self) -> &[u8; 32] {
		&self.checksum
	}

	/// Unix timestamp in seconds at receive time.
	#[must_use]
	pub fn captured_at(&self) -> i64 {
		self.captured_at.timestamp()
	}

	#[must_use]
	pub fn payload_len(&self) -> usize {
		self.payload.len()
	}
}
