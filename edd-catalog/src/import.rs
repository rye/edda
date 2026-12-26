//! Merging prepared public data into the catalog.
use anyhow::{Result, ensure};
pub use edd_domain::DetailTier;
use edd_domain::SystemAddress;
use std::collections::BTreeSet;
mod extract;
mod prepared;
mod receipt;
pub use extract::{
	BroadChunkKind, load_broad_chunk, load_extract, load_scoped_extract, reconcile_extract,
};
pub use receipt::{ImportCoverage, ImportReceipt};

/// The systems that a caller asked for, and the limits it set. The ingestion owner
/// freezes both before the import starts.
#[derive(Debug, Clone)]
pub struct ExtractSelection {
	pub systems: BTreeSet<SystemAddress>,
	pub tier: DetailTier,
	pub manifest_sha256: String,
	pub max_bytes: u64,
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
