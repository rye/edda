//! One message read back from the spool.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};

/// One retained message.
pub struct Message {
	pub sequence: u64,
	pub payload: Vec<u8>,
	/// Unix seconds.
	pub captured_at: i64,
	/// SHA-256 of the payload.
	pub checksum: [u8; 32],
}

impl std::fmt::Debug for Message {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Message")
			.field("sequence", &self.sequence)
			.field("captured_at", &self.captured_at)
			.field("payload_len", &self.payload.len())
			.finish_non_exhaustive()
	}
}

impl Message {
	/// Check the payload of a message read by [`Reader::page`](super::Reader::page).
	///
	/// # Errors
	/// Returns an error if the payload does not have its recorded checksum.
	pub fn verify(&self) -> Result<()> {
		ensure!(
			Sha256::digest(&self.payload).as_slice() == self.checksum,
			"queue payload checksum mismatch at {}",
			self.sequence
		);
		Ok(())
	}
}
