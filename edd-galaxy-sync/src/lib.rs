//! Brings the published reports about the galaxy into the PostgreSQL schema `galaxy`, and
//! keeps it current.
//!
//! There are three sources:
//!
//! - *Dumps* of Spansh, a website that collects what players' programs report. A dump is a
//!   large compressed file with one JSON record for each system. The *full* dump has all
//!   reported systems. The *rolling* dumps have the systems that changed in the last day, week
//!   or month.
//! - *Live messages* of EDDN, a network that passes such reports on as they happen.
//! - *Daily archives*, public files with the EDDN messages of one UTC day. They replace live
//!   messages that this installation missed.
//!
//! [`maintenance`] does this work in a service, and `eddington galaxy` does it on a command
//! line. Both use the same files and tables. Other crates can only run the whole maintenance.
//! The single steps, such as one import, are commands of `eddington galaxy`.
//!
//! # From a source to the schema `galaxy`
//!
//! | Step | Dump or archive | Live message |
//! | --- | --- | --- |
//! | Get it | This crate downloads the file into the *root*, a directory of its own. | `edd-eddn` receives it and writes it to the *spool*, a queue in the root. |
//! | Read it | This crate unpacks the file and splits it into records. `edd-galaxy-model` reads each of them. | This crate takes it from the spool. `edd-galaxy-model` reads it. |
//! | Merge it | `edd-galaxy-store` writes it to the tables. | The same. |
//! | Record it | This crate notes how far the import is, and what the dumps cover. | This crate notes the last message that is done with, the *ACK*. |
//!
//! The state of these steps that others can read, for example the progress of an import, is
//! in the schema `edda_galaxy`. `edd-galaxy` defines it. The searches in the schema `galaxy`
//! are in `edd-galaxy-search`.
//!
//! The sources overlap, and a report can arrive late. Each group of facts has a time of its
//! own, and an older report does not replace newer facts. `edd-galaxy-store` has the rules.
//!
//! # Which dump comes next
//!
//! An empty store can start with a full dump or with the dump of a month. After that, a
//! rolling dump can be imported if it begins no later than the last one ended. `maintenance`
//! picks the smallest one that does. If none does, there is a gap, and it reports an error.
//! There are two ways to go on:
//!
//! - **Accept the gap** with `eddington galaxy maintain --rebootstrap month --once`. It imports
//!   the dump of a month. Changes from the time of the gap are missing until something
//!   reports those systems again.
//! - **Import a full dump.** Maintenance does it by itself if it is allowed to download one.
//!
//! The crates `edd-ingestion`, `edd-importer` and `edd-prepared-source` are not part of this.
//! They are for imports into another schema, `edda_catalog`.
//!
//! # What can be resumed
//!
//! - **Download:** the received part of a file stays in the root, and the next attempt asks
//!   for the rest. If the source has replaced the file meanwhile, the download has to start
//!   again with the new one.
//! - **Import:** a checkpoint in the root says how many records are merged. After a restart,
//!   the file is unpacked from its beginning, and those records are skipped. Records after
//!   the last checkpoint are merged again, which changes nothing.
//! - **Live messages:** merging goes on after the ACK. Messages wait in the spool meanwhile,
//!   up to its quota.
//! - **Archives:** each file is recorded once it is merged, and is not imported a second
//!   time.
//! - **First load with `full-sync`:** this is different, because it keeps no file. Each batch
//!   of records is recorded in the database. After a restart, the download begins again, and
//!   the recorded batches are skipped. It has to be the same dump.
//!
//! # What the person who runs it provides
//!
//! - A PostgreSQL database, and a login that may create schemas in it. `migrate` creates both
//!   schemas. Imports do not change the structure of the tables.
//! - A directory for the root on a disk that stays. `init` prepares it, and
//!   `configure-scope --all` allows imports. A root always collects all systems. The command
//!   only confirms it.
//! - Room on the disk for the compressed dumps and the spool, and for the database. A full
//!   dump alone is more than 100 GB. Work stops before less than the configured reserve is
//!   free.
//! - A limit for the root and the tables together, if the default does not fit. Imports are
//!   refused above about 237 GB, of which 20 GiB are a margin. `configure-budget` sets another
//!   limit, or only a reserve of free space, as `full-sync` does.
//! - Access to the network, for Spansh, EDDN and the archives.
//! - A program that captures live messages all the time: `listen`, or a service that has
//!   `edd-eddn` in it. A message that nobody captured is missing until a dump or an archive
//!   has it. `full-sync` captures by itself.
//!
//! # Setting it up
//!
//! These are the steps for a new store that starts with the dump of a month. Every command
//! follows `eddington galaxy --root ROOT`, and those that need the database read
//! `DATABASE_URL`.
//!
//! 1. `init`
//! 2. `configure-scope --all`
//! 3. `migrate`
//! 4. `listen`, which keeps running
//! 5. `maintain --bootstrap month`, which also keeps running
//!
//! `full-sync` does all of it in one command, but starts with the full dump.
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

/// The counts of a published galaxy map, for a report about it.
///
/// `manifest` is the JSON manifest that is stored with each generation of the map. The result
/// is an object with these fields:
///
/// - `systems`: how many systems are on the map.
/// - `tiles`: how many tiles it has.
/// - `payload_bytes`: the size of the tiles.
/// - `left_out`: how many stored systems are not on the map, because their position or
///   address cannot be used.
/// - `unscanned`: how many systems count as unscanned. It is null if the manifest does not
///   say, as in formats 1 and 2.
///
/// All of them are JSON numbers, although the manifest has large ones as text. Any of the
/// other counts is 0 if the manifest has no usable number for it.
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
