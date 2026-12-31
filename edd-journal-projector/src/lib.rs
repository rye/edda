//! The command `eddington journal-projector`, which copies a journal archive to
//! PostgreSQL.
//!
//! The Eddington server keeps the journal lines of a commander in files, the archive.
//! This optional command copies them into tables, so that one can look into the journal
//! with SQL. The server does not need the copy. The crate `edd-private-journal` does the
//! work and explains the archive, the copy and how the two stay equal. This crate has
//! only the command line: [`run_cli`].
//!
//! | Command | What it does |
//! |---|---|
//! | `migrate` | Creates the tables, in the schema `edda_private`. Run it first. |
//! | `project` | Copies what is missing. With `--follow` it goes on until Ctrl+C. |
//! | `status` | Prints how far the copy of one stream is. |
//!
//! `project` needs `--archive-dir`, the directory of the commander's archive with the file
//! `enrollment.json`. It only reads the archive, so the server can keep running. `status`
//! needs `--collector-id` and `--stream-id`, which are in that file.
//!
//! Before the command, `--database` names the database. Host, login and password come
//! from the environment variables of PostgreSQL, such as `PGHOST`, and from the password
//! file. Use the same login for all commands: the one that runs `migrate` owns the tables,
//! and others can't read them unless you give them the right. It needs the right to create
//! a schema in the database. Each result is one line of JSON on standard output.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edd_private_journal::ArchiveIndex;
use sqlx::{
	Connection,
	postgres::{PgConnectOptions, PgConnection},
};
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(
	about = "Copy the journal of a commander from the server's archive to PostgreSQL, to look into it with SQL"
)]
struct Args {
	/// The PostgreSQL database for the copy, other than postgres, template0 and
	/// template1.
	#[arg(long, default_value = "edda-dev")]
	database: String,
	#[command(subcommand)]
	command: Command,
}

#[derive(Subcommand)]
enum Command {
	/// Create the tables of the copy. Nothing outside their own schema changes.
	Migrate,
	/// Copy the records that are missing: once, or repeatedly with --follow.
	Project {
		/// Directory of the commander's archive, with the file enrollment.json.
		#[arg(long)]
		archive_dir: PathBuf,
		/// Most records in one transaction: 1 to 256.
		#[arg(long, default_value_t = 256)]
		batch_size: usize,
		/// Stop if the archive has more records than this: 1 to 5,000,000.
		#[arg(long, default_value_t = 1_000_000)]
		max_index_records: usize,
		/// Look for new records again and again, until Ctrl+C.
		#[arg(long)]
		follow: bool,
		/// Seconds between two passes with --follow: 1 to 60.
		#[arg(long, default_value_t = 5)]
		poll_seconds: u64,
	},
	/// Print how far the copy of one stream is, without looking at the archive.
	Status {
		/// Collector ID from the archive's enrollment.json.
		#[arg(long)]
		collector_id: String,
		/// Stream ID from the archive's enrollment.json.
		#[arg(long)]
		stream_id: String,
	},
}

/// Runs the command line of `eddington journal-projector`.
///
/// `input` is the whole command line, including the name of the program. Invalid
/// arguments and `--help` print their message and end the process.
///
/// # Errors
/// Returns an error if a value is outside its limits, if the database can't be reached,
/// or if the command fails. With `--follow`, the first pass that fails ends the command.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	ensure!(
		!["postgres", "template0", "template1"].contains(&args.database.as_str()),
		"choose a database of your own for the copy, not postgres, template0 or template1"
	);
	let options = PgConnectOptions::new()
		.database(&args.database)
		.application_name("edd-journal-projector");
	let mut db = PgConnection::connect_with(&options)
		.await
		.context("cannot connect to the database for the copy")?;
	match args.command {
		Command::Migrate => {
			edd_private_journal::migrate(&mut db).await?;
			println!(
				"{}",
				serde_json::json!({"migration":1,"status":"applied","schema":"edda_private"})
			);
		}
		Command::Status {
			collector_id,
			stream_id,
		} => {
			println!(
				"{}",
				edd_private_journal::status(&mut db, &collector_id, &stream_id).await?
			);
		}
		Command::Project {
			archive_dir,
			batch_size,
			max_index_records,
			follow,
			poll_seconds,
		} => {
			ensure!(
				(1..=256).contains(&batch_size),
				"--batch-size must be 1 to 256"
			);
			ensure!(
				(1..=5_000_000).contains(&max_index_records),
				"--max-index-records must be 1 to 5,000,000"
			);
			ensure!(
				(1..=60).contains(&poll_seconds),
				"--poll-seconds must be 1 to 60"
			);
			// One listener for the whole loop, so that an interrupt during a pass
			// ends the loop after it.
			let interrupt = tokio::signal::ctrl_c();
			tokio::pin!(interrupt);
			loop {
				let mut archive = ArchiveIndex::scan(&archive_dir, max_index_records)?;
				let report =
					edd_private_journal::project_once(&mut db, &mut archive, batch_size).await?;
				println!("{}", serde_json::to_string(&report)?);
				if !follow {
					break;
				}
				tokio::select! {
					_ = &mut interrupt => break,
					() = tokio::time::sleep(Duration::from_secs(poll_seconds)) => {}
				}
			}
		}
	}
	Ok(())
}
