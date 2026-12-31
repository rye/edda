//! Merging prepared public data into the catalog.
use anyhow::{Result, ensure};
use edd_domain::{DetailTier, SystemAddress};
use std::collections::BTreeSet;
mod extract;
mod prepared;
mod receipt;
pub use extract::{
	BroadChunkKind, load_broad_chunk, load_extract, load_scoped_extract, reconcile_extract,
};
pub use receipt::{ImportCoverage, ImportReceipt};

/// Which systems of an extract to import, and the limits for it.
///
/// An import fails if a limit is exceeded or a system is missing. It never imports a
/// part.
#[derive(Debug, Clone)]
pub struct ExtractSelection {
	/// The systems, from 1 to 64. The extract must have all of them.
	///
	/// The extract itself can't have more than 64 systems either.
	pub systems: BTreeSet<SystemAddress>,
	/// The most detail to import. What the extract has beyond that is left out.
	pub tier: DetailTier,
	/// The SHA-256 digest of the bytes of `manifest.json`, in 64 hex digits.
	///
	/// It ensures that the extract is still the one that the caller chose.
	pub manifest_sha256: String,
	/// The most bytes that `systems.jsonl` may have, up to 64 MiB.
	pub max_bytes: u64,
	/// The most bodies that the extract may have, up to 100,000.
	///
	/// Bodies of systems that are not selected count too.
	pub max_bodies: u64,
}
impl ExtractSelection {
	pub(crate) fn validate(&self) -> Result<()> {
		ensure!(
			!self.systems.is_empty() && self.systems.len() <= 64,
			"import scope must contain 1..64 systems"
		);
		ensure!(
			(1..=64 * 1024 * 1024).contains(&self.max_bytes),
			"import byte budget must be 1..64 MiB"
		);
		ensure!(
			(1..=100_000).contains(&self.max_bodies),
			"import body budget must be 1..100000"
		);
		ensure!(
			self.manifest_sha256.len() == 64
				&& self.manifest_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
			"invalid frozen manifest digest"
		);
		Ok(())
	}
}
