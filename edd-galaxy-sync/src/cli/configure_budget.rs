use crate::{budget, download::Artifact, guard::ResourceGuard};
use anyhow::Result;
use edd_eddn::storage::load;
use std::path::PathBuf;

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Manifest of a compressed full dump, as written by `inspect`.
	#[arg(long)]
	manifest: PathBuf,
	/// Further file or directory whose size counts, such as other sources or the WAL of
	/// PostgreSQL; repeatable. Leave out its table files, which are counted already.
	#[arg(long)]
	include_path: Vec<PathBuf>,
	/// Bytes to keep unused below the ceiling.
	#[arg(long, default_value_t = 21_474_836_480)]
	margin_bytes: u64,
	/// A full dump that is still being downloaded. The bytes that it lacks count as used.
	#[arg(long)]
	source_path: Option<PathBuf>,
	/// Most bytes that all of it may use together (default 236990713146).
	#[arg(long, conflicts_with = "disk_floor_only")]
	ceiling_bytes: Option<u64>,
	/// Set no ceiling, and only keep --disk-reserve-bytes free on the volumes of the root
	/// and the database. Needs --database-volume.
	#[arg(long)]
	pub(crate) disk_floor_only: bool,
}

/// Saves the limit in the root of `guard`. Later imports keep to it.
///
/// `disk_reserve_bytes` is the option as given. A limit that only keeps space free has no
/// default for it, so the reserve in `guard` would hide that it is missing.
pub(super) fn run(
	args: Args,
	disk_reserve_bytes: Option<u64>,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit =
		guard.storage_limit(args.ceiling_bytes, args.disk_floor_only, disk_reserve_bytes)?;
	let full_dump: Artifact = load(&args.manifest)?;
	budget::configure(
		&guard.root,
		&full_dump,
		args.include_path,
		args.margin_bytes,
		args.source_path,
		limit,
	)
}
