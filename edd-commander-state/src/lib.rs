//! Pure private journal reduction and checkpoint encoding. No SQL, filesystem
//! authority, runtime, HTTP or presentation policy belongs here.
/// The first parser, and the default where no version is chosen.
/// [`MATERIAL_SPEND_PARSER_VERSION`] is the latest.
pub const LEGACY_PARSER_VERSION: u32 = 1;
/// Existing authorities remain on their declared legacy parser until an
/// operator explicitly activates a rebuilt corrected generation.
pub const CORRECTED_PARSER_VERSION: u32 = 2;
/// Expanded event classification and material consumption/rewards.
pub const EXPANDED_PARSER_VERSION: u32 = 3;
/// Recognizes more material-neutral journal events without changing parser 3.
pub const MATERIAL_NEUTRAL_PARSER_VERSION: u32 = 4;
/// Applies material spending at engineers, research goals and technology
/// brokers, and recognizes two more kinds, without changing parser 4.
pub const MATERIAL_SPEND_PARSER_VERSION: u32 = 5;
pub const REDUCER_VERSION: u32 = 1;
/// Versions understood by this binary. SQL authorities additionally require
/// explicit versioned migration/setup before admitting new parser generations.
///
/// # Errors
///
/// Returns an error if the requested parser and reducer combination is unsupported.
pub fn require_supported_versions(parser: u32, reducer: u32) -> anyhow::Result<()> {
	anyhow::ensure!(
		matches!(
			parser,
			LEGACY_PARSER_VERSION
				| CORRECTED_PARSER_VERSION
				| EXPANDED_PARSER_VERSION
				| MATERIAL_NEUTRAL_PARSER_VERSION
				| MATERIAL_SPEND_PARSER_VERSION
		) && reducer == REDUCER_VERSION,
		"unsupported commander parser/reducer version; explicit compatible rebuild required"
	);
	Ok(())
}
pub mod body_scans;
mod checkpoint;
pub mod community_goals;
pub mod event_support;
mod expanded_events;
mod inventory;
pub mod missions;
pub mod owned_ships;
pub mod powerplay;
pub mod ranks;
mod reconciliation;
mod reducer;
pub mod route_journal;
pub mod unsold_data;
pub use checkpoint::{CheckpointBounds, decode_checkpoint, encode_checkpoint};
pub use edd_journal_archive::StoredRecord;
pub use inventory::{InventoryCategoryEvidence, InventoryEventKind, InventoryEvidence};
pub use reducer::{Location, Projection};

pub use reconciliation::{InventoryReconciliation, MaterialDifference, ReconciliationStatus};
