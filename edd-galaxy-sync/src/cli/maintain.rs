use crate::{guard::ResourceGuard, interrupt::import_signals, maintenance};
use anyhow::Result;
use std::path::PathBuf;

#[derive(clap::Args)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is an independent switch of the command line"
)]
pub(crate) struct Args {
	/// Address of the dump of the whole galaxy. Used only with --allow-full.
	#[arg(long, default_value = "https://downloads.spansh.co.uk/galaxy.json.gz")]
	full_url: String,
	/// Address of the dump with the changes of one day.
	#[arg(
		long,
		default_value = "https://downloads.spansh.co.uk/galaxy_1day.json.gz"
	)]
	day_url: String,
	/// Address of the dump with the changes of 7 days.
	#[arg(
		long,
		default_value = "https://downloads.spansh.co.uk/galaxy_7days.json.gz"
	)]
	week_url: String,
	/// Address of the dump with the changes of 30 days.
	#[arg(
		long,
		default_value = "https://downloads.spansh.co.uk/galaxy_1month.json.gz"
	)]
	month_url: String,
	/// Seconds from the end of one look for new dumps to the next, from 3600 to 604800.
	#[arg(long, default_value_t = 21600)]
	interval_seconds: u64,
	/// Free bytes that a download leaves on the volume of the root.
	#[arg(long, default_value_t = 10737418240)]
	reserve_bytes: u64,
	/// Longest record of a dump to accept, in bytes, up to 256 MiB. One record is one
	/// system.
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
	/// Allow the download of the whole galaxy if no rolling dump continues what is
	/// already imported.
	#[arg(long)]
	allow_full: bool,
	/// Start an empty database with the dump of a month. Systems that did not change in
	/// that month are missing at first.
	#[arg(long, value_enum, conflicts_with = "allow_full")]
	bootstrap: Option<Bootstrap>,
	/// Go on with the dump of a month after a gap that no rolling dump covers, and accept
	/// the gap. Needs --once.
	#[arg(long, value_enum, conflicts_with_all = ["bootstrap", "allow_full"], requires = "once")]
	rebootstrap: Option<Bootstrap>,
	/// How many imported dumps to keep on disk of each kind: day, week and month. At
	/// least 1.
	#[arg(
		long,
		default_value_t = 1,
		value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..)
	)]
	retain_completed_per_tier: usize,
	/// After each dump cycle, fill recorded capture gaps from the public EDDN
	/// archives, one importable UTC day at a time. Off by default.
	#[arg(long)]
	pub(crate) fill_gaps: bool,
	/// Accept addresses on this computer without encryption, for tests.
	#[arg(long, hide = true)]
	allow_loopback_http: bool,
	/// Look for dumps and merge the waiting messages once, then end. A failure ends with
	/// an error.
	#[arg(long)]
	once: bool,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Bootstrap {
	Month,
}

/// Runs until a signal, or once with `--once`.
pub(super) async fn run(
	args: Args,
	root: PathBuf,
	database_url: Option<String>,
	guard: ResourceGuard,
) -> Result<()> {
	let settings = maintenance::Settings {
		root,
		full_url: args.full_url,
		day_url: args.day_url,
		week_url: args.week_url,
		month_url: args.month_url,
		interval_seconds: args.interval_seconds,
		reserve_bytes: args.reserve_bytes,
		max_record_bytes: args.max_record_bytes,
		allow_full: args.allow_full,
		bootstrap_month: args.bootstrap.is_some(),
		fill_gaps: args.fill_gaps,
		allow_loopback_http: args.allow_loopback_http,
		retain_completed_per_tier: args.retain_completed_per_tier,
	};
	let config = maintenance::Config::cli(
		settings,
		database_url,
		guard,
		args.once,
		args.rebootstrap.is_some(),
	);
	maintenance::run(config, import_signals()?).await
}
