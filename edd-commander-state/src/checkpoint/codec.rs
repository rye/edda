//! Checksums detect corruption. They do not authenticate arbitrary checkpoint
//! semantics supplied by the trusted private reducer/write authority.
use super::{Checkpoint, CheckpointBounds};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};

impl Checkpoint {
	/// The bytes to save: JSON.
	///
	/// Compute their SHA-256 digest and keep it beside them. [`decode`](Self::decode) asks
	/// for it.
	///
	/// # Errors
	///
	/// Returns an error if `bounds` is not valid, or if the state is larger than it
	/// allows or contradicts itself. The checkpoint stays as it is.
	pub fn encode(&self, bounds: &CheckpointBounds) -> Result<Vec<u8>> {
		self.ensure_within(bounds)?;
		let mut output = CappedOutput {
			bytes: Vec::with_capacity(bounds.max_bytes as usize),
			limit: bounds.max_bytes as usize,
		};
		serde_json::to_writer(&mut output, self).map_err(|error| {
			anyhow::anyhow!(
				"normalized checkpoint serialization/capacity refused; raw replay input retained: {error}"
			)
		})?;
		Ok(output.bytes)
	}

	/// Loads a checkpoint from the bytes that [`encode`](Self::encode) gave.
	///
	/// `expected_sha256` is the digest of the bytes in lowercase hexadecimal. It shows
	/// damage, but it does not prove who wrote the bytes. The parser version in them can
	/// be one that this program does not support: check it with
	/// [`require_supported_versions`](crate::require_supported_versions).
	///
	/// What `edd-exploration` knows about footfalls in the current visit is not saved. So
	/// `ExplorationState::footfalls` finds nothing after loading, until the next arrival.
	///
	/// # Errors
	///
	/// Returns an error if `bounds` is not valid, the digest differs, the bytes are not a
	/// checkpoint, or the state is larger than `bounds` allows or contradicts itself.
	/// Most fields that this program does not know are an error, too.
	pub fn decode(bytes: &[u8], expected_sha256: &str, bounds: &CheckpointBounds) -> Result<Self> {
		bounds.validate()?;
		ensure!(
			bytes.len() <= bounds.max_bytes as usize,
			"checkpoint byte limit exceeded"
		);
		ensure!(
			format!("{:x}", Sha256::digest(bytes)) == expected_sha256,
			"checkpoint checksum mismatch"
		);
		let checkpoint: Self = serde_json::from_slice(bytes)?;
		checkpoint.ensure_within(bounds)?;
		Ok(checkpoint)
	}
}

struct CappedOutput {
	bytes: Vec<u8>,
	limit: usize,
}

impl std::io::Write for CappedOutput {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		if buf.len() > self.limit.saturating_sub(self.bytes.len()) {
			return Err(std::io::Error::other(
				"normalized checkpoint byte capacity reached",
			));
		}
		self.bytes.extend_from_slice(buf);
		Ok(buf.len())
	}
	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}
