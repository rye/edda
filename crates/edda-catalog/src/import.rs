//! Frozen, bounded catalog admission supplied by the ingestion owner.
use anyhow::{Result, ensure};
pub use edda_domain::DetailTier;
use edda_domain::SystemAddress;
use std::collections::BTreeSet;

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
            (1..=100000).contains(&self.max_bodies),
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
