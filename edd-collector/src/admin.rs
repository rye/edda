//! Explicit offline transport recovery; never edits source lines or sends requests.
use crate::Store;
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Parser)]
#[command(
	about = "Inspect a stopped collector's transport diagnostics or authorize an exact retained retry"
)]
struct Args {
	#[arg(long)]
	state_dir: PathBuf,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	/// Bounded rejection codes and counts only; no raw lines or journal paths.
	Status,
	/// Persistently stop capture and delivery until an explicit offline resume.
	Pause,
	/// Clear only the local pause; retained server rejection blocks still apply.
	Resume,
	/// After resolving the server issue, clear only the matching diagnostic block.
	RetryRejections {
		#[arg(long)]
		report_id: Uuid,
	},
}
/// Runs a `collector-admin` command, and prints its result as JSON.
///
/// # Errors
/// Returns configuration or operation errors from this command.
pub fn run_admin(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	let mut store = Store::open_existing(&args.state_dir)?;
	let value = match args.command {
		Command::Status => store.status(),
		Command::Pause => store.set_paused(true)?,
		Command::Resume => store.set_paused(false)?,
		Command::RetryRejections { report_id } => store.retry_rejections(report_id)?,
	};
	println!("{}", serde_json::to_string_pretty(&value)?);
	Ok(())
}
