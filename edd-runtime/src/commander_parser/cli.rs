//! The commands of `eddington catalog runtime commander parser`.
use super::{
	PgConnection, Result, Uuid, Value, authorize, commander_plan_parser_upgrade,
	commander_setup_parser_upgrade, commander_upgrade_parser,
};
use anyhow::ensure;
use clap::Subcommand;
use serde::de::DeserializeOwned;
use std::{fs::File, io::Read, path::PathBuf};
/// A command for changing a commander to a newer parser.
///
/// Each is for an operator, while the server is stopped.
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Prepare the database for parser upgrades. Needed once, and again for a new parser.
	Setup {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Plan to make a finished generation the active one. It changes nothing.
	///
	/// Create the generation with "commander new-generation" and fill it with "commander
	/// rebuild" before. Save the printed plan in a file, for the upgrade command.
	Plan {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// The ID of the generation that should become active.
		#[arg(long)]
		generation_id: String,
	},
	/// Carry out a plan. If it is interrupted, run it again with the same plan.
	///
	/// Afterwards the server needs the new authority from the report in its settings.
	Upgrade {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// The file with the plan, as the plan command has printed it.
		#[arg(long)]
		plan_file: PathBuf,
	},
}
fn read<T: DeserializeOwned>(path: PathBuf) -> Result<T> {
	let mut bytes = Vec::new();
	File::open(path)?.take(16385).read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= 16384,
		"parser operator document exceeds16KiB"
	);
	Ok(serde_json::from_slice(&bytes)?)
}
/// Runs a command for a parser upgrade, and returns its report.
///
/// `db` is a connection of the operator without an open transaction. If the database
/// holds several commanders, choose one before with [`edd_commander::use_commander`].
///
/// # Errors
///
/// Returns an error if a file in the command cannot be read, is larger than 16 KiB or has
/// the wrong content, or if the function behind the command fails.
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	authorize(db).await?;
	match command {
		Command::Setup {
			archive_dir,
			limits_file,
		} => commander_setup_parser_upgrade(db, &archive_dir, &read(limits_file)?).await,
		Command::Plan {
			archive_dir,
			limits_file,
			generation_id,
		} => Ok(serde_json::to_value(
			commander_plan_parser_upgrade(
				db,
				&archive_dir,
				&read(limits_file)?,
				Uuid::parse_str(&generation_id)?,
			)
			.await?,
		)?),
		Command::Upgrade {
			archive_dir,
			limits_file,
			plan_file,
		} => Ok(serde_json::to_value(
			commander_upgrade_parser(db, &archive_dir, &read(limits_file)?, &read(plan_file)?)
				.await?,
		)?),
	}
}
