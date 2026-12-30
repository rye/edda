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
	/// The state directory of the collector: the same as its --state-dir. If a paired
	/// collector sends several commanders, the others have their own inside it, in the
	/// folder "commanders".
	#[arg(long)]
	state_dir: PathBuf,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	/// Show what waits to be sent and why the server refused a record, if it did. Shows
	/// no journal lines.
	Status,
	/// Keep the collector from reading and sending until you resume it, even if it is
	/// started again. Nothing is lost.
	Pause,
	/// End the pause. Then start the collector again. If the server has refused a record,
	/// you also need retry-rejections.
	Resume,
	/// Let the collector send refused records again. First solve the problem that
	/// "status" shows, otherwise they are refused again.
	RetryRejections {
		/// The ID of the refusal: "id" under "rejection" in the output of "status".
		#[arg(long)]
		report_id: Uuid,
	},
}
/// Runs a `collector-admin` command and prints its result as JSON.
///
/// `input` is the whole command line, including the program name. The collector must be
/// stopped, since only one program can use a state directory. If it sends several
/// commanders, each has a [state directory](crate#the-state-directory) of their own, and
/// a command is for one of them. The commands are those of [`Store::status`],
/// [`Store::set_paused`] and [`Store::retry_rejections`].
///
/// Wrong arguments and `--help` end the whole process.
///
/// # Errors
///
/// Returns an error if the state directory has no saved state or is in use, or if the
/// command fails.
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
