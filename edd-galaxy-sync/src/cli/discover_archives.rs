use crate::{
	archives::{archive_probe, archive_url, order_archives},
	download,
};
use anyhow::{Context, Result, ensure};
use edd_eddn::storage::atomic;
use serde_json::json;
use std::path::PathBuf;

#[derive(clap::Args)]
pub(crate) struct Args {
	/// First UTC day, such as 2026-01-02.
	#[arg(long)]
	from: chrono::NaiveDate,
	/// The UTC day after the last one: at most 31 days after the first, and not later than
	/// today.
	#[arg(long)]
	until: chrono::NaiveDate,
	/// Kinds of messages to list, as the archive names its files, separated by commas.
	#[arg(
		long,
		value_delimiter = ',',
		default_values = edd_galaxy::projected_archive_families()
	)]
	pub(crate) families: Vec<String>,
	/// Where to write the list. The file must not exist yet.
	#[arg(long)]
	output: PathBuf,
}

pub(super) async fn run(args: &Args) -> Result<()> {
	ensure!(
		args.from < args.until && args.until - args.from <= chrono::Duration::days(31),
		"range must be 1..31 days (until exclusive)"
	);
	ensure!(
		args.until <= chrono::Utc::now().date_naive(),
		"only finalized dates before today; current-day gap remains partial"
	);
	ensure!(!args.output.exists(), "output already exists");
	let mut list = Vec::new();
	let mut day = args.from;
	while day < args.until {
		for family in &args.families {
			ensure!(
				family
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b == b'.'),
				"invalid archive family"
			);
			let a = download::discover(archive_probe(day, archive_url(day, family))).await?;
			list.push(a);
		}
		day = day.succ_opt().context("date overflow")?;
	}
	order_archives(&mut list)?;
	atomic(&args.output, &list)?;
	println!(
		"{}",
		json!({"artifacts":list.len(),"from":args.from,"until":args.until,"coverage":"partial: selected families only; current day excluded; archive availability is not delivery completeness"})
	);
	Ok(())
}
