//! What the operator can ask of `explorer-tiles`.
#[cfg(test)]
use super::state::Phase;
use clap::{Args as ClapArgs, Subcommand};
use edd_galaxy::explorer::{
	self, FORMAT,
	v3::{self, UnscannedCheck},
};
use std::path::PathBuf;

#[derive(ClapArgs)]
pub(crate) struct Args {
	#[command(subcommand)]
	pub(super) action: Action,
}

#[derive(Subcommand)]
pub(super) enum Action {
	/// Scan the stored systems, write one tile generation and publish it. Rerun to resume.
	Build(BuildOptions),
	/// Withdraw the current manifest of format 2 or 3 and restore its immediate predecessor.
	Rollback {
		#[arg(long)]
		from: i64,
		#[arg(long)]
		to: i64,
	},
	/// Report the scratch checkpoint and the stored generations.
	Status {
		/// Scratch directory (default ROOT/explorer-tiles).
		#[arg(long)]
		scratch: Option<PathBuf>,
	},
}

#[derive(ClapArgs, Clone)]
pub(crate) struct BuildOptions {
	/// Generation format. Formats 2 and 3 stop before publication by default.
	#[arg(long, default_value_t = FORMAT, value_parser = clap::value_parser!(i16).range(1..=3))]
	pub(super) format: i16,
	/// How format 3 finds systems without a scan. "bodies" looks up the bodies of each
	/// system without a reported total. "totals" reads nothing more, and takes systems
	/// with scans but no total for unscanned.
	#[arg(long, default_value = "bodies", value_parser = unscanned_check)]
	pub(super) unscanned_check: UnscannedCheck,
	/// Publish this exact staged generation after checking the reader.
	#[arg(long, requires = "confirm_compatible_reader", conflicts_with_all = ["restart", "dry_run"])]
	pub(super) publish_generation: Option<i64>,
	/// Confirm deployed readers negotiate formats and exclude withdrawn manifests.
	#[arg(long, requires = "publish_generation")]
	pub(super) confirm_compatible_reader: bool,
	#[cfg(test)]
	#[arg(skip)]
	pub(super) stop_before: Option<Phase>,
	/// Scratch directory for partitions and the checkpoint (default ROOT/explorer-tiles).
	#[arg(long)]
	pub(super) scratch: Option<PathBuf>,
	/// Heap blocks read per range transaction (8 KiB each by default).
	#[arg(long, default_value_t = 1024, value_parser = clap::value_parser!(u64).range(8..=131_072))]
	pub(super) range_blocks: u64,
	/// Delay after each range read and each tile write batch, in milliseconds.
	#[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(0..=10_000))]
	pub(super) delay_ms: u64,
	/// Maximum number of ranges this invocation reads; the build stays resumable.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	pub(super) limit_ranges: Option<u64>,
	/// Sample ranges spread across the heap and report rates and projections.
	/// Writes no scratch, tiles or generation. Reads 64 ranges unless limited.
	#[arg(long)]
	pub(super) dry_run: bool,
	/// Discard any unfinished build (its building generation and this scratch) first.
	#[arg(long, conflicts_with = "dry_run")]
	pub(super) restart: bool,
	/// Statement timeout for each range read, below the 30-second shutdown deadline.
	#[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u64).range(1..=25))]
	pub(super) statement_timeout_seconds: u64,
	/// Leaf capacity; only tests change it.
	#[arg(long, default_value_t = explorer::LEAF_CAP, hide = true)]
	pub(super) leaf_cap: usize,
	/// Stop after this many tile write batches, for interruption tests.
	#[arg(skip)]
	pub(super) stop_after_batches: Option<u64>,
}

impl BuildOptions {
	/// How the maintenance service builds: always in the newest format, whose readers came
	/// with the dashboard that asks. Short ranges and the pause leave room for live messages.
	pub(super) fn service(unscanned_check: UnscannedCheck) -> Self {
		Self {
			format: v3::FORMAT,
			unscanned_check,
			publish_generation: None,
			confirm_compatible_reader: false,
			#[cfg(test)]
			stop_before: None,
			scratch: None,
			range_blocks: 128,
			delay_ms: 50,
			limit_ranges: None,
			dry_run: false,
			restart: false,
			statement_timeout_seconds: 10,
			leaf_cap: explorer::LEAF_CAP,
			stop_after_batches: None,
		}
	}
}

fn unscanned_check(name: &str) -> Result<UnscannedCheck, String> {
	match name {
		"bodies" => Ok(UnscannedCheck::Bodies),
		"totals" => Ok(UnscannedCheck::Totals),
		_ => Err("expected bodies or totals".into()),
	}
}
