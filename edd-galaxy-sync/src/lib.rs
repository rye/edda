//! Galaxy ingestion, Spansh preparation, and scheduled dump maintenance.
pub mod eddn_status;
pub mod maintenance;

mod archives;
mod artifact_kind;
mod budget;
mod capture;
mod capture_history;
mod checkpoint;
mod cli;
mod contribution;
mod coverage;
mod database;
mod download;
mod eddn_outcomes;
mod encoding;
mod explorer_coverage;
mod explorer_tiles;
mod full_sync;
mod gaps;
mod guard;
mod import;
mod import_hold;
mod input;
mod interrupt;
mod live;
mod memory;
mod month_pin;
mod observations;
mod parser;
mod patience;
mod performance;
mod projection;
mod refusal;
mod replay;
mod reporting;
mod retirement;
mod scope;
mod spansh_chain;
mod status;
mod typed_import;
mod work_lock;
mod worker;
mod write_timing;

#[cfg(test)]
mod patience_tests;
#[cfg(test)]
mod postgres_tests;
#[cfg(test)]
mod spool_tests;
#[cfg(test)]
mod typed_tests;

#[doc(hidden)]
pub use cli::run as run_cli;
pub use performance::report::SQL as PERFORMANCE_REPORT_SQL;

use anyhow::Result;
use std::{fs, path::Path};

/// The counts of a published map, for its report: `systems`, `tiles`, `payload_bytes`,
/// `left_out` and `unscanned`, which is null before format 3.
#[must_use]
pub fn map_numbers(manifest: &serde_json::Value) -> serde_json::Value {
	serde_json::json!(explorer_tiles::service::Numbers::of_manifest(manifest))
}

/// Creates the directories and the queue of a sync root.
fn init(root: &Path) -> Result<()> {
	fs::create_dir_all(root)?;
	edd_eddn::spool::initialize(root)?;
	fs::create_dir_all(root.join("artifacts"))?;
	fs::create_dir_all(root.join("quarantine"))?;
	fs::create_dir_all(root.join("imports"))?;
	fs::create_dir_all(root.join("quarantine"))?;
	fs::create_dir_all(root.join("rejected"))?;
	Ok(())
}
