use anyhow::{Result, ensure};
use edd_eddn::retention;
use std::path::Path;

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Minimum message age; newer acknowledged messages are never deleted.
	#[arg(long, default_value_t = 86400)]
	older_than_seconds: u64,
	/// Delete the messages. Without it they are only counted.
	#[arg(long)]
	apply: bool,
	/// Most messages deleted in one run. Kept messages do not count.
	#[arg(long, default_value_t = 1000)]
	limit: usize,
	/// Also delete held messages, giving up their replay.
	#[arg(long)]
	discard_held: bool,
}

/// Deletes the messages, or only counts them without `--apply`, and prints the counts.
pub(super) fn run(args: &Args, root: &Path) -> Result<()> {
	ensure!(
		(1..=100_000).contains(&args.limit),
		"--limit must be from 1 to 100000"
	);
	let report = retention::cleanup(
		root,
		&retention::Cleanup {
			older_than_seconds: args.older_than_seconds,
			limit: args.limit,
			apply: args.apply,
			discard_held: args.discard_held,
		},
	)?;
	println!("{}", serde_json::to_string(&report)?);
	Ok(())
}
