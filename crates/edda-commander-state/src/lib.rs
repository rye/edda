//! Pure private journal reduction and checkpoint encoding. No SQL, filesystem
//! authority, runtime, HTTP or presentation policy belongs here.
pub const PARSER_VERSION: u32 = 1;
/// Existing authorities remain on their declared legacy parser until an
/// operator explicitly activates a rebuilt corrected generation.
pub const CORRECTED_PARSER_VERSION: u32 = 2;
pub const REDUCER_VERSION: u32 = 1;
pub fn require_supported_versions(parser: u32, reducer: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(parser, PARSER_VERSION | CORRECTED_PARSER_VERSION) && reducer == REDUCER_VERSION,
        "unsupported commander parser/reducer version; explicit compatible rebuild required"
    );
    Ok(())
}
mod checkpoint;
mod inventory;
mod reducer;
pub use checkpoint::{CheckpointBounds, decode_checkpoint, encode_checkpoint};
pub use edda_journal_archive::StoredRecord;
pub use inventory::{InventoryCategoryEvidence, InventoryEventKind, InventoryEvidence};
pub use reducer::{Location, Projection};
