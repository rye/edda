//! What journal events say of a commander, without SQL, files, a runtime, HTTP or
//! presentation.
//!
//! - [`Commander`] is one tree of state. Events update it.
//! - [`Journal`] reads records in order into a commander and owns the position
//!   that all of it shares.
//! - [`Checkpoint`] is the saved part: a [`Progress`] and a [`Situation`].
//!   Everything else is read again from the records.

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
pub mod analyzed_organics;
pub mod body_scans;
mod checkpoint;
mod commander;
pub mod commander_profile;
pub mod community_goals;
pub mod construction;
pub mod crime_debts;
mod disposition;
pub mod engineers;
mod event;
pub mod event_support;
pub mod faction_reputation;
mod fields;
mod journal;
mod location;
mod materials;
pub mod missions;
pub mod owned_ships;
pub mod powerplay;
mod progress;
pub mod ranks;
mod reputation;
pub mod route_journal;
mod situation;
mod source;
pub mod technology_brokers;
pub mod trades;
pub mod unsold_data;
mod vehicle;
pub mod vouchers;
pub use checkpoint::{Checkpoint, CheckpointBounds};
pub use commander::Commander;
pub use disposition::Disposition;
pub use edd_journal_archive::StoredRecord;
pub use journal::{Journal, Reading};
pub use location::Location;
pub use materials::{
	MaterialCategory, MaterialDifference, MaterialEventKind, MaterialEvidence,
	MaterialReconciliation, Materials, ReconciliationStatus,
};
pub use progress::Progress;
pub use situation::Situation;
pub use source::{Evidence, Source};
pub use vehicle::Vehicle;
