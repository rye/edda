//! What the operator can ask of `explorer-tiles`.
#[cfg(test)]
use super::state::Phase;
use clap::{Args as ClapArgs, Subcommand};
use edd_galaxy::explorer::{self, FORMAT};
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
	/// Withdraw the current format-2 manifest and restore its immediate predecessor.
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
	/// Generation format. Format 2 stops before publication by default.
	#[arg(long, default_value_t = FORMAT, value_parser = clap::value_parser!(i16).range(1..=2))]
	pub(super) format: i16,
	/// Publish this exact staged format-2 generation after checking the reader.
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
