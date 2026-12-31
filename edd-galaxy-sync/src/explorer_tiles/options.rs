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
	/// Build one generation of tiles from the stored systems and publish it. Run it again to
	/// resume. Needs --database-volume, except with --dry-run.
	Build(BuildOptions),
	/// Withdraw the current generation and restore its immediate predecessor.
	Rollback {
		/// Number of the generation that is published now.
		#[arg(long)]
		from: i64,
		/// Number of the generation before it, to publish again.
		#[arg(long)]
		to: i64,
	},
	/// List the generations that no build removes, with their sizes, and remove those that
	/// are named. The active one and the one that a rollback needs always stay.
	RemoveOld {
		/// Generations to remove, separated by commas. Without them, nothing is removed.
		#[arg(long, value_delimiter = ',')]
		generations: Vec<i64>,
		/// Delay after each deleted batch, in milliseconds.
		#[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(0..=10_000))]
		delay_ms: u64,
	},
	/// Print how far an unfinished build is, and the stored generations.
	Status {
		/// Scratch directory (default ROOT/explorer-tiles).
		#[arg(long)]
		scratch: Option<PathBuf>,
	},
}

#[derive(ClapArgs, Clone)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is a flag of the command line"
)]
pub(crate) struct BuildOptions {
	/// Format of the tiles. A build of format 2 or 3 stops before it publishes them, until
	/// --publish-generation is given.
	#[arg(long, default_value_t = FORMAT, value_parser = clap::value_parser!(i16).range(1..=3))]
	pub(super) format: i16,
	/// Publish a lower format than the active one, whose readers then lose what the
	/// higher format has. Without this, such a build is refused before it reads anything.
	#[arg(long)]
	pub(super) allow_lower_format: bool,
	/// How format 3 finds systems without a scan. "bodies" looks up the bodies of each
	/// system without a reported total. "totals" reads nothing more, and takes systems
	/// with scans but no total for unscanned.
	#[arg(long, default_value = "bodies", value_parser = unscanned_check)]
	pub(super) unscanned_check: UnscannedCheck,
	/// Publish the generation with this number, which an earlier build finished but did not
	/// publish.
	#[arg(long, requires = "confirm_compatible_reader", conflicts_with_all = ["restart", "dry_run"])]
	pub(super) publish_generation: Option<i64>,
	/// Confirm that every running dashboard can read the format of this generation.
	#[arg(long, requires = "publish_generation")]
	pub(super) confirm_compatible_reader: bool,
	#[cfg(test)]
	#[arg(skip)]
	pub(super) stop_before: Option<Phase>,
	/// Scratch directory for partitions and the checkpoint (default ROOT/explorer-tiles).
	#[arg(long)]
	pub(super) scratch: Option<PathBuf>,
	/// How many blocks of the system table to read at a time (8 KiB each). The default is 128 if bodies
	/// are looked up, because each system can then cost a read, and 1,024 otherwise.
	#[arg(long, value_parser = clap::value_parser!(u64).range(8..=131_072))]
	pub(super) range_blocks: Option<u64>,
	/// Rest after each range read, in percent of the time that it took.
	#[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(0..=1000))]
	pub(super) rest_percent: u32,
	/// Least delay after each range read and each tile write batch, in milliseconds.
	#[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(0..=10_000))]
	pub(super) delay_ms: u64,
	/// Stop after this many reads of blocks. Running the command again goes on.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	pub(super) limit_ranges: Option<u64>,
	/// Only estimate the time and space of a build, from samples across the system table.
	/// Writes nothing. Reads 64 samples unless --limit-ranges is given.
	#[arg(long)]
	pub(super) dry_run: bool,
	/// Discard any unfinished build first, instead of going on with it.
	#[arg(long, conflicts_with = "dry_run")]
	pub(super) restart: bool,
	/// Most seconds that one read may take. After that, fewer blocks are read at a time.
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
	/// with the dashboard that asks. The rests leave room for live messages.
	pub(super) fn service(unscanned_check: UnscannedCheck) -> Self {
		Self {
			format: v3::FORMAT,
			allow_lower_format: false,
			unscanned_check,
			publish_generation: None,
			confirm_compatible_reader: false,
			#[cfg(test)]
			stop_before: None,
			scratch: None,
			range_blocks: None,
			rest_percent: 50,
			delay_ms: 50,
			limit_ranges: None,
			dry_run: false,
			restart: false,
			statement_timeout_seconds: 10,
			leaf_cap: explorer::LEAF_CAP,
			stop_after_batches: None,
		}
	}

	pub(super) fn blocks(&self) -> u64 {
		let lookups = self.format == v3::FORMAT && self.unscanned_check == UnscannedCheck::Bodies;
		self.range_blocks
			.unwrap_or(if lookups { 128 } else { 1024 })
	}
}

/// The check for a value of `--unscanned-check`.
fn unscanned_check(name: &str) -> Result<UnscannedCheck, String> {
	match name {
		"bodies" => Ok(UnscannedCheck::Bodies),
		"totals" => Ok(UnscannedCheck::Totals),
		_ => Err("expected bodies or totals".into()),
	}
}
