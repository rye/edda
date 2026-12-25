//! Stores reports about the galaxy in the `galaxy` schema of PostgreSQL.
//!
//! docs/design/GALAXY-STORAGE.md describes the tables. [`Writer`] merges reports
//! from any source and in any order. [`load`] fills an empty store many times
//! faster.
pub mod baseline;
mod cli;
mod compare;
mod contribution;
mod copy;
mod descriptions;
mod finish;
mod held;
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
pub use compare::Difference;
pub use contribution::{Changes, Contribution};
pub use descriptions::description;
pub use finish::finish_load;
pub use load::{Disk, Loaded, after_load, load, load_pinned};
pub use schema::{create_indexes, create_tables, install, is_ready};
use sqlx::PgConnection;
use std::io::BufRead;
pub use thin::{DAYS_KEPT, thin_history};
pub use values::fill_values;
pub use writer::{Outcome, Writer, Written};

/// The tables that reports are written to.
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
