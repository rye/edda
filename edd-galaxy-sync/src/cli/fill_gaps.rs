use crate::{gaps, guard::ResourceGuard};
use anyhow::Result;

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Most UTC days to import in this run.
	#[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u8).range(1..=31))]
	max_days: u8,
	/// Earliest UTC archive day to consider in this run.
	#[arg(long)]
	from: Option<chrono::NaiveDate>,
	/// Free bytes that a download leaves on the volume of the root.
	#[arg(long, default_value_t = 10_737_418_240)]
	reserve_bytes: u64,
	/// Longest message to accept, in bytes, up to 256 MiB.
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
}

pub(super) async fn run(
	args: &Args,
	database_url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	let options = gaps::FillOptions {
		now: chrono::Utc::now(),
		max_days: args.max_days,
		from: args.from,
		after: None,
		reserve_bytes: args.reserve_bytes,
		max_record_bytes: args.max_record_bytes,
	};
	gaps::fill(guard, database_url, options).await
}
