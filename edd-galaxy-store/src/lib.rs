//! Creates and fills the PostgreSQL schema `galaxy`, the public catalog of the galaxy.
//!
//! The catalog has what players reported about systems, bodies, stations and markets of
//! the game. `edd-galaxy-model` reads the reports from a dump or a message, and this
//! crate stores them. The searches in the catalog are in `edd-galaxy-search`. The *material
//! catalog*, the schema `edda_catalog`, is another store. The documentation of the program
//! `eddington` explains both.
//!
//! # Setting up a store
//!
//! There are two ways:
//!
//! - **Empty, then live reports:** [`install`] creates what is missing of the schema with
//!   its indexes. The store can take reports right after it.
//! - **From a dump of the whole galaxy:** this is many times faster than merging the
//!   dump. Call [`create_tables`], then [`load()`], then [`finish_load`], which builds
//!   the indexes. All three can be called again after an interruption, the second one
//!   with the same dump.
//!
//! [`is_ready`] says whether a store can take reports.
//!
//! # After an update of the program
//!
//! Call [`install`] once, also for a store that came from a dump. It applies the changes
//! that the new version needs, adds the new terms of the model and builds the indexes that
//! are missing. Then call [`fill_values`]. It computes the stored estimates of what the scan
//! and the map of a body sell for, with `edd-exploration-scoring`. Mostly they are up to date,
//! and it has little to do. Only bodies worth more than 300,000 credits have one.
//!
//! A load has to be finished by the version that began it. [`finish_load`] refuses tables
//! that lack a change.
//!
//! # Merging reports
//!
//! A [`Writer`] merges reports into a store that is ready. They may come from any source,
//! in any order and more than once. Groups of facts have times of their own, and an older
//! report does not replace newer facts.
//!
//! - [`Writer::lines`] takes records of a dump or messages as text. [`Writer::each`] also
//!   says what became of each, and [`Writer::each_measured`] what they added.
//! - [`Writer::messages`] and [`Writer::reports`] take what somebody has read already.
//! - [`Writer::compare`] merges nothing. It says what the reports know and the store does
//!   not.
//!
//! One writer merges at a time in a database. Others wait for it.
//!
//! A message can be about a system or station that the store does not have yet. The
//! methods that take text hold such a message for up to 7 days, and merge it once the
//! place is stored. If more than 100,000 are held, the oldest ones are deleted. The
//! caller need not send a held message again: `edd-galaxy-sync` records it as applied. In
//! `edd-eddn`, *held* means something else: a message that could not be used.
//!
//! ```no_run
//! use edd_galaxy_model::eddn;
//! use edd_galaxy_store::{Outcome, Writer, install};
//! use sqlx::{Connection, PgConnection};
//!
//! # async fn merge(url: &str, lines: &[Vec<u8>]) -> anyhow::Result<()> {
//! let mut db = PgConnection::connect(url).await?;
//! install(&mut db).await?;
//! let mut writer = Writer::new(db).await?;
//! let (written, outcomes) = writer.each(lines, eddn::read).await?;
//! let unreadable = outcomes.iter().filter(|one| matches!(one, Outcome::Unreadable(_)));
//! println!("{} reports merged, {} lines unreadable", written.reports, unreadable.count());
//! # Ok(())
//! # }
//! ```
//!
//! # Upkeep
//!
//! The store keeps the changes of population, influence and prices. [`thin_history`]
//! deletes most of the old ones of influence and prices.
//!
//! [`run_cli`] offers these steps on a command line. The module [`baseline`] is for a
//! program that loads a dump in a way that can be verified afterwards.
//!
//! [`finish_load`] and [`fill_values`] print their progress to standard error. The loads
//! and the writers print each record there that they cannot read or store.
//!
//! This crate does not download anything. `docs/design/GALAXY-STORAGE.md` in the
//! repository describes the tables and the rules of the merge.
pub mod baseline;
mod cli;
mod contribution;
mod copy;
mod descriptions;
mod finish;
mod load;
mod merge;
mod names;
mod rows;
mod schema;
mod thin;
mod values;
mod writer;

use anyhow::{Context, Result};
pub use cli::run_cli;
pub use contribution::{Changes, Contribution};
pub use descriptions::description;
pub use finish::finish_load;
pub use load::{Disk, LoadOptions, Loaded, after_load, load, load_pinned};
pub use schema::{create_indexes, create_tables, install, is_ready};
use sqlx::PgConnection;
use std::io::BufRead;
pub use thin::{DAYS_KEPT, thin_history};
pub use values::fill_values;
pub use writer::{Difference, Outcome, Writer, Written};

/// The names of the tables that reports are written to, without the schema.
pub fn tables() -> impl Iterator<Item = &'static str> {
	rows::Table::ALL
		.into_iter()
		.filter(|table| table.is_stored())
		.map(rows::Table::name)
}

/// The next records of a dump, which is one array with a record on each line. It
/// also reads files with only the records. An empty list means the end.
///
/// # Errors
/// Returns an error if the input cannot be read.
pub fn dump_lines(input: &mut impl BufRead, count: usize) -> std::io::Result<Vec<Vec<u8>>> {
	let mut lines = Vec::with_capacity(count);
	while lines.len() < count {
		let mut line = Vec::new();
		if input.read_until(b'\n', &mut line)? == 0 {
			break;
		}
		let text = record(&line);
		if !text.is_empty() {
			lines.push(text.to_vec());
		}
	}
	Ok(lines)
}

/// The record on a line of a dump, or nothing for the brackets around all.
fn record(line: &[u8]) -> &[u8] {
	let line = line.trim_ascii();
	match line.strip_suffix(b",").unwrap_or(line) {
		b"[" | b"]" => &[],
		record => record,
	}
}

/// Sends rows to a table, named with its columns, and empties them.
async fn send(db: &mut PgConnection, table: &str, rows: &mut copy::Rows) -> Result<()> {
	if rows.count == 0 {
		return Ok(());
	}
	let mut copy = db
		.copy_in_raw(&format!("COPY {table} FROM STDIN (FORMAT binary)"))
		.await
		.with_context(|| format!("failed to copy to {table}"))?;
	copy.send(rows.take()).await?;
	copy.finish()
		.await
		.with_context(|| format!("failed to copy to {table}"))?;
	Ok(())
}
