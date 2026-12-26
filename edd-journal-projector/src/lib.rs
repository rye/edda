//! Opt-in private journal archive to PostgreSQL mirror.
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
	about = "Opt-in private journal archive to PostgreSQL raw-fact mirror (no live SSE dependency)"
)]
struct Args {
	#[arg(long, default_value = "edda-dev")]
	database: String,
	#[command(subcommand)]
	command: Command,
}

#[derive(Subcommand)]
enum Command {
	/// Apply only the private journal migration; never changes the public catalog.
	Migrate,
	/// Mirror an enrolled durable archive; defaults to one bounded-transaction pass.
	Project {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long, default_value_t = 256)]
		batch_size: usize,
		#[arg(long, default_value_t = 1_000_000)]
		max_index_records: usize,
		#[arg(long)]
		follow: bool,
		#[arg(long, default_value_t = 5)]
		poll_seconds: u64,
	},
	Status {
		#[arg(long)]
		collector_id: String,
		#[arg(long)]
		stream_id: String,
	},
}

/// Runs the journal projector command line.
/// `input` is the whole command line, including the program name.
///
/// # Errors
/// Returns an error if the selected command fails.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	ensure!(
		!["postgres", "template0", "template1"].contains(&args.database.as_str()),
		"use a dedicated Eddington database"
	);
	let options = PgConnectOptions::new()
		.database(&args.database)
		.application_name("edd-journal-projector");
	let mut db = PgConnection::connect_with(&options)
		.await
		.context("connect to dedicated Eddington database")?;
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
			ensure!((1..=256).contains(&batch_size), "batch size must be 1–256");
			ensure!(
				(1..=5_000_000).contains(&max_index_records),
				"index record limit must be 1–5,000,000"
			);
			ensure!(
				(1..=60).contains(&poll_seconds),
				"poll interval must be 1–60 seconds"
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
