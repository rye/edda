use crate::{
	Artifact, BOOTSTRAP_PIN, ImportInterrupted, ImportMode, MonthMode, Patience, REBOOTSTRAP_PIN,
	ResourceGuard, archive_probe, archive_url, atomic, backfill, budget, catch_up_artifacts,
	check_import_interrupt, checkpoint, classify_history, compare_dump, configure_scope, coverage,
	db, download, drop_retained, explorer_tiles, follow_galaxy, footfall_replay, gaps,
	guarded_listen, import, import_hold, import_interrupted, import_signals, import_with_shutdown,
	init, interruptible_blocking, load, lock, maintenance, maintenance_coverage_status, old_galaxy,
	order_archives, parser, performance, replay, reporting, retention, retry_rejected, scope,
	shard_queue, spansh_chain, spool, status,
	store::{self, Store, intake},
	worker, write_timing,
};
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, parser::ValueSource};
use edda_eddn::retry;
use edda_galaxy::storage_limit::StorageLimit;
use edda_galaxy::write_timing::observe;
use serde_json::{Value, json};
use std::{
	fs::{self, File},
	io::BufReader,
	path::{Path, PathBuf},
	sync::atomic::Ordering,
	time::Duration,
};

#[derive(Parser)]
#[command(about = "Durable EDDN capture and independent complete-galaxy projection")]
pub(super) struct Cli {
	/// Shared TOML file for `listen` (overrides `EDDA_CONFIG`).
	#[arg(long, global = true, conflicts_with = "no_config")]
	config: Option<PathBuf>,
	/// Disable shared TOML settings for listen.
	#[arg(long, global = true)]
	no_config: bool,
	#[arg(long, default_value = ".edda/galaxy-sync")]
	root: PathBuf,
	#[arg(long, env = "DATABASE_URL", hide_env_values = true)]
	database_url: Option<String>,
	/// Free bytes to reserve on both volumes (default 10 GiB).
	#[arg(long)]
	pub(super) disk_reserve_bytes: Option<u64>,
	#[arg(long)]
	database_volume: Option<PathBuf>,
	/// Import telemetry volume measured on this host.
	#[arg(long, env = "EDDA_GALAXY_DATABASE_VOLUME_PATH")]
	database_volume_path: Option<PathBuf>,
	/// Detail heatmap center X, center Z and half extent in light years.
	#[arg(long, num_args = 3, allow_hyphen_values = true)]
	coverage_detail: Option<Vec<f64>>,
	/// Run Spansh imports without reading or populating replay proofs.
	#[arg(long, global = true)]
	pub(super) no_skip_replays: bool,
	#[command(subcommand)]
	pub(super) command: Command,
}
#[derive(Subcommand)]
pub(super) enum Command {
	/// Split one Spansh gzip publication into a durable shard queue.
	Split {
		/// Local gzip path or HTTPS URL.
		input: String,
		#[arg(long, requires = "input")]
		etag: Option<String>,
		#[arg(long, value_parser = ["full", "1month", "7days", "1day"])]
		tier: String,
		#[arg(long)]
		output: PathBuf,
		#[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=4))]
		compression_threads: u32,
		/// Free bytes to leave on the output volume.
		#[arg(long, default_value_t = 10 * 1024 * 1024 * 1024)]
		reserve_bytes: u64,
	},
	Init,
	Migrate,
	/// Walk retained galaxy chunks and checkpoint an extractor.
	Backfill(backfill::Options),
	/// Build and publish galaxy explorer tile generations.
	ExplorerTiles(explorer_tiles::Args),
	/// Report what a local Spansh dump would change, without importing it. Read-only.
	///
	/// Counts each fact that the dump reports for the first time as added,
	/// changed, already known or superseded by a newer value. Every located system
	/// is compared, whatever the scope of this root.
	CompareDump(compare_dump::Options),
	/// Explicitly use the fresh measured P4 ledger for this root's budget checks.
	BindLedger {
		#[arg(long)]
		ledger: PathBuf,
	},
	/// Persist the full compressed source anchor and additional retained filesystem paths.
	ConfigureBudget {
		#[arg(long)]
		manifest: PathBuf,
		#[arg(long)]
		include_path: Vec<PathBuf>,
		#[arg(long, default_value_t = 21_474_836_480)]
		margin_bytes: u64,
		/// Stable partial source filename; reserve its remaining pinned bytes.
		#[arg(long)]
		source_path: Option<PathBuf>,
		/// Maximum accounted bytes for this root (default 236990713146).
		#[arg(long, conflicts_with = "disk_floor_only")]
		ceiling_bytes: Option<u64>,
		/// Use the configured disk reserve on the sync and database volumes.
		#[arg(long)]
		disk_floor_only: bool,
	},
	/// Detailed heap/TOAST/index and retained filesystem accounting.
	StorageReport,

	ConfigureScope {
		/// Admit located systems across the galaxy.
		#[arg(long, conflicts_with_all = ["center_ly", "half_extent_ly"])]
		all: bool,
		#[arg(
			long,
			num_args = 3,
			allow_hyphen_values = true,
			required_unless_present = "all"
		)]
		center_ly: Vec<f64>,
		/// Box half extent in light-years (default: 500).
		#[arg(long, requires = "center_ly")]
		half_extent_ly: Option<f64>,
	},
	/// Choose the tables that messages, dumps and archives go to.
	///
	/// `typed` is the `galaxy` schema, `retained` the older `edda_galaxy` tables,
	/// which is the default. Stop `maintain`, the worker and imports first. After
	/// a change, `maintain` and the worker start with what the chosen tables do
	/// not have yet.
	ConfigureStore {
		store: Store,
	},
	/// Drop the retained tables, which only a backup can bring back.
	///
	/// Shows their sizes, when they were last read, and what is `missing` before
	/// they can be dropped. Drops them with `--apply`, if nothing is missing and
	/// the backup matches its checksum.
	DropRetained(drop_retained::Options),
	/// Re-read a completed artifact and check its original SHA256 receipt.
	Verify {
		#[arg(long)]
		manifest: PathBuf,
	},
	Adopt {
		#[arg(long)]
		manifest: PathBuf,
		#[arg(long)]
		input: PathBuf,
	},
	/// HEAD-only finalized `EDGalaxyData` daily archive discovery, no repeated polling.
	DiscoverArchives {
		#[arg(long)]
		from: chrono::NaiveDate,
		#[arg(long)]
		until: chrono::NaiveDate,
		#[arg(
			long,
			value_delimiter = ',',
			default_values = edda_galaxy::projected_archive_families()
		)]
		families: Vec<String>,
		#[arg(long)]
		output: PathBuf,
	},
	/// Let `maintain` keep running, but delay the import of its next dump.
	#[command(subcommand)]
	ImportHold(import_hold::Command),
	/// Foreground Spansh-only supervisor; refresh metadata on every cycle.
	Maintain {
		#[arg(long, default_value = "https://downloads.spansh.co.uk/galaxy.json.gz")]
		full_url: String,
		#[arg(
			long,
			default_value = "https://downloads.spansh.co.uk/galaxy_1day.json.gz"
		)]
		day_url: String,
		#[arg(
			long,
			default_value = "https://downloads.spansh.co.uk/galaxy_7days.json.gz"
		)]
		week_url: String,
		#[arg(
			long,
			default_value = "https://downloads.spansh.co.uk/galaxy_1month.json.gz"
		)]
		month_url: String,
		#[arg(long, default_value_t = 21600)]
		interval_seconds: u64,
		#[arg(long, default_value_t = 10737418240)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
		#[arg(long)]
		allow_full: bool,
		/// Start an empty chain from the 1month dump and accept the earlier gap.
		#[arg(long, value_enum, conflicts_with = "allow_full")]
		bootstrap: Option<Bootstrap>,
		/// Accept a gap and recover from one pinned 1month dump.
		#[arg(long, value_enum, conflicts_with_all = ["bootstrap", "allow_full"], requires = "once")]
		rebootstrap: Option<Bootstrap>,
		/// Number of completed rolling artifacts to retain per tier (at least 1).
		#[arg(
			long,
			default_value_t = 1,
			value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..)
		)]
		retain_completed_per_tier: usize,
		#[arg(long, hide = true)]
		allow_loopback_http: bool,
		/// Run one reconciliation cycle and fail explicitly on a cycle error.
		#[arg(long)]
		once: bool,
	},
	/// Read a bounded raw system JSONL sample and report sizing observations.
	SizeSample {
		#[arg(long)]
		input: PathBuf,
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	RetryRejected {
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Inspect HEAD metadata and publish an immutable pinned manifest (no body download).
	Inspect {
		#[arg(long)]
		url: String,
		#[arg(long)]
		kind: String,
		#[arg(long, default_value = "gzip")]
		encoding: String,
		#[arg(long)]
		coverage_start: chrono::DateTime<chrono::Utc>,
		#[arg(long)]
		coverage_end: chrono::DateTime<chrono::Utc>,
		#[arg(long)]
		output: PathBuf,
	},
	Status {
		/// Print only the Spansh chain for the configured scope.
		#[arg(long)]
		spansh_coverage: bool,
	},
	Preflight {
		#[arg(long)]
		required_bytes: u64,
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
	},
	Listen {
		#[arg(long, default_value = edda_eddn::DEFAULT_ENDPOINT)]
		endpoint: String,
		#[arg(long, default_value_t = edda_eddn::DEFAULT_QUEUE_BYTES)]
		queue_bytes: u64,
		#[arg(long, default_value_t = edda_eddn::DEFAULT_RESERVE_BYTES)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = edda_eddn::DEFAULT_MAX_RECORD_BYTES)]
		max_record_bytes: usize,
		/// Stop once storage has refused every attempt for this many seconds.
		/// Messages wait in memory meanwhile, and a crash loses them.
		#[arg(
			long,
			default_value_t = retry::DEFAULT_PATIENCE_SECONDS,
			value_parser = clap::value_parser!(u64).range(..=retry::MAX_PATIENCE_SECONDS)
		)]
		storage_retry_seconds: u64,
	},
	Worker {
		#[arg(long)]
		once: bool,
		#[arg(long)]
		replay_from: Option<u64>,
		/// Publish the ACK after this many completed records.
		#[arg(
			long,
			default_value_t = checkpoint::Policy::DEFAULT_RECORDS,
			value_parser = clap::value_parser!(u64).range(1..)
		)]
		checkpoint_records: u64,
		/// Publish the ACK after this many seconds of processing.
		#[arg(
			long,
			default_value_t = checkpoint::Policy::DEFAULT_INTERVAL_SECONDS,
			value_parser = clap::value_parser!(u64).range(1..)
		)]
		checkpoint_seconds: u64,
		/// Delete handled messages from the spool once they are this old (at least 3600).
		/// Above half the quota the oldest ones go earlier.
		#[arg(
			long,
			default_value_t = retention::DEFAULT_AGE_SECONDS,
			value_parser = clap::value_parser!(u64).range(retention::MIN_AGE_SECONDS..)
		)]
		retention_age_seconds: u64,
		/// The spool quota capture enforces; must match `listen --queue-bytes`.
		#[arg(
			long,
			default_value_t = edda_eddn::DEFAULT_QUEUE_BYTES,
			value_parser = clap::value_parser!(u64).range(1..)
		)]
		queue_bytes: u64,
		/// Never delete handled messages automatically.
		#[arg(long)]
		no_retention: bool,
		/// Stop once spool storage has refused every attempt for this many
		/// seconds. Nothing is acknowledged meanwhile.
		#[arg(
			long,
			default_value_t = retry::DEFAULT_PATIENCE_SECONDS,
			value_parser = clap::value_parser!(u64).range(..=retry::MAX_PATIENCE_SECONDS)
		)]
		storage_retry_seconds: u64,
	},
	Download {
		#[arg(long)]
		manifest: PathBuf,
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
	},
	Import {
		#[arg(long)]
		manifest: PathBuf,
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Import and retire verified Spansh shards from a local inbox.
	ImportShards(shard_queue::Args),
	/// Select the smallest newer rolling dump that extends continuous coverage.
	Reconcile {
		#[arg(long)]
		manifests: PathBuf,
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Explicit finite one-shot archive manifest list; never polls archives.
	CatchUp {
		#[arg(long)]
		manifests: PathBuf,
		#[arg(long)]
		from: chrono::DateTime<chrono::Utc>,
		#[arg(long)]
		until: chrono::DateTime<chrono::Utc>,
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Fill a bounded batch of recorded capture gaps from finalized daily archives.
	FillGaps {
		#[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u8).range(1..=31))]
		max_days: u8,
		/// Earliest UTC archive day to consider in this run.
		#[arg(long)]
		from: Option<chrono::NaiveDate>,
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Delete handled messages from the capture spool; a dry run unless `--apply`.
	///
	/// Messages whose outcome is held for replay (unsupported, deferred or
	/// rejected) or not recorded are reported and kept.
	Cleanup {
		/// Minimum message age; newer acknowledged messages are never deleted.
		#[arg(long, default_value_t = 86400)]
		older_than_seconds: u64,
		#[arg(long)]
		apply: bool,
		/// Most messages deleted in one run. Kept messages do not count.
		#[arg(long, default_value_t = 1000)]
		limit: usize,
		/// Also delete held messages, giving up their replay.
		#[arg(long)]
		discard_held: bool,
	},
	/// Record outcomes for messages acknowledged before outcomes were tracked;
	/// a dry run unless `--apply`.
	///
	/// Uses only the spool. A message whose past outcome cannot be derived from
	/// its content is held. Repeating or interrupting the command is safe.
	ClassifyHistory {
		/// First sequence to classify (default: the oldest retained message).
		#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
		from: Option<u64>,
		/// Last sequence to classify (default, and at most: the ACK).
		#[arg(long)]
		through: Option<u64>,
		#[arg(long)]
		apply: bool,
	},
	/// Project selected acknowledged messages again; a dry run unless `--apply`.
	///
	/// Selects held messages, or with `--include-projected` every matching one
	/// still in the spool. Can run beside the worker, retention and capture.
	/// Repeating or interrupting the command is safe; continue a limited or
	/// interrupted run with `--from` and the reported `next_sequence`.
	Replay(replay::Options),
	/// Keep the typed `galaxy` schema current from this root's messages and dumps.
	///
	/// Reads the capture spool and completed dump artifacts, and changes neither.
	/// It has its own position, so the worker and `maintain` do not notice it.
	/// Stop it at any time; it goes on where it stopped, as long as the spool
	/// still holds the messages.
	FollowGalaxy {
		/// Stop once everything that is there has been merged.
		#[arg(long)]
		once: bool,
	},
	/// Copy the facts that only the tables in use have, species and footfall, to
	/// the typed `galaxy` schema. Run it after the first load, and again once
	/// nothing writes to those tables any more. `drop-retained` asks for it.
	CopyToGalaxy,
	/// Read sampled systems from the tables in use and count what the typed
	/// `galaxy` schema has differently. Writes nothing.
	CompareGalaxy {
		#[arg(long, default_value_t = 1_000)]
		systems: u32,
		/// Sample only inhabited systems, which have stations and markets.
		#[arg(long)]
		inhabited: bool,
	},
	/// Fill the footfall projection from Scan messages acknowledged before it existed.
	///
	/// Reads the capture spool and writes only footfall rows. The ACK, the
	/// queue and entities stay unchanged, so it can run beside the worker and
	/// be repeated.
	ReplayFootfall {
		/// First sequence to read (default: the oldest retained message).
		#[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..))]
		from: u64,
		/// Last sequence to read (default, and at most: the current ACK).
		#[arg(long)]
		through: Option<u64>,
	},
	/// Mark bodies whose exobiology scans were stored before they counted as footfall evidence.
	///
	/// Reads stored species, not the capture spool, and writes only footfall
	/// rows. It can run beside the worker. Repeating or interrupting it is safe.
	ReplayOrganicFootfall {
		/// Start after this body, given as `SYSTEM_ADDRESS:BODY_ID`, such as the reported `last`.
		#[arg(long, value_parser = footfall_replay::body_key)]
		after: Option<edda_galaxy::organic::BodyKey>,
		/// Most bodies read in one run.
		#[arg(
			long,
			default_value_t = 1_000_000,
			value_parser = clap::value_parser!(u64).range(1..)
		)]
		limit: u64,
	},
	Purge {
		#[arg(long)]
		before: String,
		#[arg(long, default_value_t = 1000)]
		limit: i64,
		#[arg(long)]
		apply: bool,
	},
	/// Inspect or thin the import progress samples behind the dashboard.
	#[command(subcommand)]
	ImportProgress(ImportProgressCommand),
	/// Collect query performance once, or report what was found.
	#[command(subcommand)]
	Performance(PerformanceCommand),
	/// Repack shadowed system records and retire unreferenced chunks.
	#[command(alias = "compact-baseline")]
	CompactRecords {
		#[arg(long, default_value_t = 2)]
		limit: i64,
		#[arg(long)]
		apply: bool,
	},
}
#[derive(Subcommand)]
pub(super) enum ImportProgressCommand {
	/// Thin samples of complete and superseded imports; a dry run unless `--apply`.
	///
	/// Active and stopped imports keep every sample. A thinned import keeps its
	/// first and last samples and the newest sample in each of `--samples`
	/// equal time buckets between them. Repeating the command deletes nothing.
	Prune {
		/// Time buckets kept between the first and last sample of each pruned import.
		#[arg(long, default_value_t = crate::import_progress::DEFAULT_SAMPLES)]
		samples: i32,
		/// Most samples deleted in one run.
		#[arg(long, default_value_t = crate::import_progress::DEFAULT_LIMIT)]
		limit: i64,
		#[arg(long)]
		apply: bool,
	},
}
#[derive(Subcommand)]
pub(super) enum PerformanceCommand {
	/// Print the collector's state, open findings and top statements. Read-only.
	Report(performance::report::Options),
	/// Measure one window in the foreground, for hosts that do not run `maintain`.
	///
	/// Does nothing while another collector runs for the same database.
	Collect {
		/// Length of the window in seconds.
		#[arg(
			long,
			default_value_t = performance::WINDOW.as_secs(),
			value_parser = clap::value_parser!(u64).range(60..=3600)
		)]
		window_seconds: u64,
	},
}
#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum Bootstrap {
	Month,
}

/// Why `listen` ended. Supervisors read the end of its log, and look there for
/// SQLite's "database is locked" to learn that another process blocks the queue.
#[derive(Debug)]
struct CaptureStopped;

impl std::fmt::Display for CaptureStopped {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("EDDN capture stopped")
	}
}

/// Runs the galaxy sync command-line application.
///
/// # Errors
/// Returns an error if the selected command fails.
pub async fn run() -> Result<std::process::ExitCode> {
	match dispatch().await {
		Ok(()) => Ok(std::process::ExitCode::SUCCESS),
		Err(error) if error.is::<CaptureStopped>() => {
			// One last line, which a backtrace or list of causes is not.
			eprintln!("Error: {}", format!("{error:#}").replace('\n', " "));
			Ok(std::process::ExitCode::FAILURE)
		}
		Err(error) if import_interrupted(&error) => {
			eprintln!("{error:#}");
			Ok(std::process::ExitCode::from(130))
		}
		Err(error) if error.is::<performance::report::FindingsPresent>() => {
			eprintln!("{error:#}");
			Ok(std::process::ExitCode::from(
				performance::report::FINDINGS_EXIT,
			))
		}
		Err(error) => Err(error),
	}
}

impl Command {
	/// Whether this has nothing to do without the retained tables. Commands that
	/// depend on the root's choice of tables look for themselves.
	fn needs_retained(&self) -> bool {
		matches!(
			self,
			Self::Backfill(_)
				| Self::ImportShards(_)
				| Self::ReplayFootfall { .. }
				| Self::ReplayOrganicFootfall { .. }
				| Self::Purge { .. }
				| Self::CompactRecords { .. }
				| Self::CopyToGalaxy
				| Self::CompareGalaxy { .. }
		)
	}

	/// The name this process's database sessions carry, so a query can be traced
	/// to the command that ran it.
	fn component(&self) -> &'static str {
		match self {
			Self::Worker { .. } => "edda-eddn-worker",
			Self::Listen { .. } => "edda-eddn-listen",
			Self::RetryRejected { .. } => "edda-eddn-retry",
			Self::Maintain { .. } => "edda-spansh-maintain",
			Self::Import { .. } | Self::Reconcile { .. } => "edda-spansh-import",
			Self::ImportShards(_) => "edda-spansh-shards",
			Self::CatchUp { .. } => "edda-archive-catch-up",
			Self::FillGaps { .. } => "edda-archive-fill-gaps",
			Self::Backfill(options) => options.component(),
			Self::ExplorerTiles(_) => "edda-explorer-tiles",
			Self::ReplayFootfall { .. } | Self::ReplayOrganicFootfall { .. } => {
				"edda-footfall-replay"
			}
			Self::FollowGalaxy { .. } => "edda-galaxy-follow",
			Self::CopyToGalaxy | Self::CompareGalaxy { .. } => "edda-galaxy-compare",
			Self::Replay(_) => "edda-eddn-replay",
			Self::Migrate => "edda-galaxy-migrate",
			Self::StorageReport
			| Self::Status { .. }
			| Self::Preflight { .. }
			| Self::ConfigureStore { .. }
			| Self::DropRetained(_)
			| Self::BindLedger { .. } => "edda-galaxy-status",
			Self::ImportProgress(_) | Self::Purge { .. } | Self::CompactRecords { .. } => {
				"edda-galaxy-cleanup"
			}
			Self::Performance(_) => "edda-performance",
			Self::CompareDump(_) => "edda-spansh-compare",
			// These do not connect today.
			Self::Split { .. }
			| Self::Init
			| Self::ImportHold(_)
			| Self::ClassifyHistory { .. }
			| Self::ConfigureBudget { .. }
			| Self::ConfigureScope { .. }
			| Self::Verify { .. }
			| Self::Adopt { .. }
			| Self::DiscoverArchives { .. }
			| Self::SizeSample { .. }
			| Self::Inspect { .. }
			| Self::Download { .. }
			| Self::Cleanup { .. } => "edda-galaxy-sync",
		}
	}
}

#[expect(
	clippy::too_many_lines,
	reason = "the command dispatch keeps each CLI arm with its startup and exit ordering"
)]
async fn dispatch() -> Result<()> {
	let matches = Cli::command().get_matches();
	let c = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
	edda_pg_session::set_default_application_name(c.command.component());
	if let Command::Listen {
		endpoint,
		queue_bytes,
		reserve_bytes,
		max_record_bytes,
		storage_retry_seconds,
	} = c.command
	{
		let (mut config, directory) = if c.no_config {
			None
		} else {
			edda_config::shared_application_table::<edda_eddn::Config>(
				"edda-galaxy-sync",
				"eddn",
				c.config.as_deref(),
			)?
		}
		.unwrap_or_default();
		config.rebase(&directory);
		let listen = matches
			.subcommand_matches("listen")
			.expect("listen subcommand");
		let explicit = |name| listen.value_source(name) == Some(ValueSource::CommandLine);
		if matches.value_source("root") == Some(ValueSource::CommandLine)
			|| config.spool_root.as_os_str().is_empty()
		{
			config.spool_root = c.root;
		}
		if explicit("endpoint") {
			config.endpoint = endpoint;
		}
		if explicit("queue_bytes") {
			config.queue_bytes = queue_bytes;
		}
		if explicit("reserve_bytes") {
			config.reserve_bytes = reserve_bytes;
		}
		if explicit("max_record_bytes") {
			config.max_record_bytes = max_record_bytes;
		}
		if explicit("storage_retry_seconds") {
			config.storage_retry_seconds = storage_retry_seconds;
		}
		return guarded_listen(c.database_url, config)
			.await
			.context(CaptureStopped);
	}
	if let Command::Split {
		input,
		etag,
		tier,
		output,
		compression_threads,
		reserve_bytes,
	} = c.command
	{
		use crate::split::{Input, split_with_check};
		let policy = edda_config::galaxy_shard_policy(Path::new("."), &tier)?;
		let input = if input.contains("://") {
			Input::Https {
				url: input.parse()?,
				etag: etag.context("HTTPS input requires --etag")?,
			}
		} else {
			ensure!(etag.is_none(), "--etag requires an HTTPS URL");
			Input::Local(input.into())
		};
		let manifest = interruptible_blocking(import_signals()?, move |stop| {
			split_with_check(
				&input,
				&output,
				&tier,
				policy,
				compression_threads,
				reserve_bytes,
				|| {
					if stop.load(Ordering::Relaxed) {
						return Err(std::io::Error::other(ImportInterrupted));
					}
					Ok(())
				},
			)
		})
		.await?;
		println!("published {} shards", manifest.shards.len());
		return Ok(());
	}
	let coverage_detail = c.coverage_detail.as_deref().map(|values| {
		let [x, z, half_extent_ly] =
			<[f64; 3]>::try_from(values).expect("clap requires three values");
		coverage::Detail {
			x,
			z,
			half_extent_ly,
		}
	});
	let report_config = reporting::Config::new(
		c.database_volume_path
			.clone()
			.or_else(|| c.database_volume.clone()),
		coverage_detail,
	);
	if let Command::ImportProgress(ImportProgressCommand::Prune {
		samples,
		limit,
		apply,
	}) = c.command
	{
		// Telemetry maintenance needs only the database, not a spool root.
		let report = crate::import_progress::prune(
			&mut db(c.database_url.as_deref()).await?,
			samples,
			limit,
			apply,
		)
		.await?;
		println!("{report}");
		return Ok(());
	}
	if let Command::Performance(command) = &c.command {
		// Like telemetry maintenance, this needs only the database.
		match command {
			PerformanceCommand::Report(options) => {
				let mut db = db(c.database_url.as_deref()).await?;
				performance::report::run(&mut db, options).await?;
			}
			PerformanceCommand::Collect { window_seconds } => {
				let window = Duration::from_secs(*window_seconds);
				let summary = tokio::select! {
					signal = import_signals()? => {
						signal?;
						return Err(ImportInterrupted.into());
					}
					summary = performance::collect(c.database_url.as_deref(), window) => summary?,
				};
				println!("{summary}");
			}
		}
		return Ok(());
	}
	if let Command::CompareDump(options) = c.command {
		// This reads a local file and the database, not a spool root.
		return compare_dump::run(c.database_url.as_deref(), options).await;
	}
	let guard = ResourceGuard {
		no_skip_replays: c.no_skip_replays,
		root: c.root.clone(),
		database_volume: c.database_volume.clone(),
		reserve: c.disk_reserve_bytes.unwrap_or(10_737_418_240),
		reporting: report_config,
		fence: None,
		hosted: false,
	};
	if matches!(c.command, Command::Init) {
		init(&c.root)?;
		println!("initialized {}", c.root.display());
		return Ok(());
	}
	// The worker looks for itself, and again if storage refuses at first.
	ensure!(
		matches!(c.command, Command::Worker { .. }) || spool::exists(&c.root)?,
		"run init first"
	);
	if c.command.needs_retained() {
		edda_galaxy::ensure_retained(&mut db(c.database_url.as_deref()).await?).await?;
	}
	match c.command {
		Command::Init
		| Command::ImportProgress(_)
		| Command::Performance(_)
		| Command::CompareDump(_)
		| Command::Listen { .. }
		| Command::Split { .. } => {}
		Command::ImportHold(command) => import_hold::run(&c.root, command)?,
		Command::BindLedger { ledger } => budget::bind_ledger(&c.root, &ledger)?,
		Command::ConfigureBudget {
			manifest,
			include_path,
			margin_bytes,
			source_path,
			ceiling_bytes,
			disk_floor_only,
		} => {
			let limit =
				guard.storage_limit(ceiling_bytes, disk_floor_only, c.disk_reserve_bytes)?;
			let a: Artifact = load(&manifest)?;
			budget::configure(&c.root, &a, include_path, margin_bytes, source_path, limit)?;
		}
		Command::StorageReport => {
			let scope = scope::Scope::load_optional(&c.root)?;
			let mut report = budget::report(&c.root, c.database_url.as_deref()).await?;
			report["scope_form"] = json!(scope.as_ref().map(scope::Scope::form));
			println!("{report}");
		}

		Command::Inspect {
			url,
			kind,
			encoding,
			coverage_start,
			coverage_end,
			output,
		} => {
			ensure!(!output.exists(), "manifest output already exists");
			let a = download::discover(Artifact {
				url,
				kind,
				encoding,
				coverage_start,
				coverage_end,
				bytes: 1,
				etag: "\"probe\"".into(),
				sha256: None,
			})
			.await?;
			atomic(&output, &a)?;
			println!("{}", serde_json::to_string_pretty(&a)?);
		}
		Command::RetryRejected { max_record_bytes } => {
			retry_rejected(&c.root, c.database_url.as_deref(), max_record_bytes, &guard).await?;
		}
		Command::SizeSample {
			input,
			max_record_bytes,
		} => {
			ensure!(
				(1..=256 * 1024 * 1024).contains(&max_record_bytes),
				"invalid record bound"
			);
			let mut systems = 0u64;
			let mut bodies = 0u64;
			let mut stations = 0u64;
			let mut largest = 0usize;
			let bytes = input.metadata()?.len();
			parser::lines(
				&mut BufReader::new(File::open(input)?),
				max_record_bytes,
				|_, v| {
					systems += 1;
					bodies += v["bodies"].as_array().map_or(0, |a| a.len() as u64);
					stations += v["stations"].as_array().map_or(0, |a| a.len() as u64);
					largest = largest.max(serde_json::to_vec(&v)?.len());
					Ok(())
				},
			)?;
			println!(
				"{}",
				json!({"systems":systems,"bodies":bodies,"stations":stations,"raw_bytes":bytes,"largest_record_bytes":largest,"database_expansion":"not inferred: measure a representative isolated import including indexes/WAL"})
			);
		}
		Command::Maintain {
			full_url,
			day_url,
			week_url,
			month_url,
			interval_seconds,
			reserve_bytes,
			max_record_bytes,
			allow_full,
			bootstrap,
			rebootstrap,
			retain_completed_per_tier,
			allow_loopback_http,
			once,
		} => {
			maintenance::run(
				maintenance::Config::cli(
					maintenance::Settings {
						root: c.root,
						full_url,
						day_url,
						week_url,
						month_url,
						interval_seconds,
						reserve_bytes,
						max_record_bytes,
						allow_full,
						bootstrap_month: bootstrap.is_some(),
						allow_loopback_http,
						retain_completed_per_tier,
					},
					c.database_url,
					guard,
					once,
					rebootstrap.is_some(),
				),
				import_signals()?,
			)
			.await?;
		}
		Command::DiscoverArchives {
			from,
			until,
			families,
			output,
		} => {
			ensure!(
				from < until && until - from <= chrono::Duration::days(31),
				"range must be 1..31 days (until exclusive)"
			);
			ensure!(
				until <= chrono::Utc::now().date_naive(),
				"only finalized dates before today; current-day gap remains partial"
			);
			ensure!(!output.exists(), "output already exists");
			let mut list = Vec::new();
			let mut day = from;
			while day < until {
				for family in &families {
					ensure!(
						family
							.bytes()
							.all(|b| b.is_ascii_alphanumeric() || b == b'.'),
						"invalid archive family"
					);
					let a =
						download::discover(archive_probe(day, archive_url(day, family))).await?;
					list.push(a);
				}
				day = day.succ_opt().context("date overflow")?;
			}
			order_archives(&mut list)?;
			atomic(&output, &list)?;
			println!(
				"{}",
				json!({"artifacts":list.len(),"from":from,"until":until,"coverage":"partial: selected families only; current day excluded; archive availability is not delivery completeness"})
			);
		}
		Command::ConfigureScope {
			all,
			center_ly,
			half_extent_ly,
		} => {
			let requested = if all {
				scope::Scope::All { all: true }
			} else {
				scope::Scope::Box {
					center_ly: center_ly
						.try_into()
						.map_err(|_| anyhow::anyhow!("three center coordinates required"))?,
					half_extent_ly: half_extent_ly.unwrap_or(500.),
				}
			};
			let s = configure_scope(&c.root, requested)?;
			let mut report = json!({"scope_hash":s.id(),"scope_form":s.form()});
			if let scope::Scope::Box { half_extent_ly, .. } = s {
				report["half_extent_ly"] = json!(half_extent_ly);
				report["center"] = json!("stored in private operational scope.json");
			}
			println!("{report}");
		}
		Command::ConfigureStore { store } => {
			let mut db = db(c.database_url.as_deref()).await?;
			println!("{}", store::configure(&c.root, store, &mut db).await?);
		}
		Command::DropRetained(options) => {
			let mut db = db(c.database_url.as_deref()).await?;
			println!("{}", drop_retained::run(&c.root, &mut db, &options).await?);
		}
		Command::Verify { manifest } => {
			let a: Artifact = load(&manifest)?;
			let id = a.id();
			interruptible_blocking(import_signals()?, move |stop| {
				download::verified_with_check(&c.root, &a, true, || check_import_interrupt(stop))
			})
			.await?;
			println!("verified {id}");
		}
		Command::Adopt { manifest, input } => {
			let a: Artifact = load(&manifest)?;
			let path = interruptible_blocking(import_signals()?, move |stop| {
				download::adopt_with_check(&c.root, &a, &input, || check_import_interrupt(stop))
			})
			.await?;
			println!("{}", path.display());
		}
		Command::Backfill(options) => {
			backfill::run(&options, c.database_url.as_deref(), &guard).await?;
		}
		Command::ExplorerTiles(args) => {
			explorer_tiles::run(&args, &c.root, c.database_url.as_deref(), &guard).await?;
		}
		Command::Migrate => {
			let mut db = db(c.database_url.as_deref()).await?;
			edda_galaxy::migrate(&mut db).await?;
			store::migrate(&c.root, &mut db).await?;
		}
		Command::Status {
			spansh_coverage: true,
		} => {
			let scope = scope::Scope::load(&c.root)?;
			let intake = intake(&c.root, &scope)?;
			println!("{}", maintenance_coverage_status(&c.root, &intake)?);
		}
		Command::Status {
			spansh_coverage: false,
		} => {
			status::print_local(&c.root)?;
			if (spansh_chain::State::exists(&c.root)?
				|| c.root.join(BOOTSTRAP_PIN).try_exists()?
				|| c.root.join(REBOOTSTRAP_PIN).try_exists()?)
				&& let Some(scope) = scope::Scope::load_optional(&c.root)?
			{
				let intake = intake(&c.root, &scope)?;
				let coverage = maintenance_coverage_status(&c.root, &intake)?;
				println!("{}", json!({"spansh_coverage":coverage}));
			}
			let mut connection = if c.database_url.is_some() {
				Some(db(c.database_url.as_deref()).await?)
			} else {
				None
			};
			if let Some(report) = gaps::status(&c.root, connection.as_mut()).await? {
				println!("{report}");
			}
			if let Some(connection) = connection.as_mut() {
				println!("{}", store::status(&c.root, connection).await?);
				if Store::load(&c.root)? == Store::Retained
					&& !edda_galaxy::is_retained_dropped(connection).await?
				{
					println!("{}", edda_galaxy::status(connection).await?);
					println!(
						"{}",
						json!({"backfill": edda_galaxy::backfill::progress(connection).await?})
					);
				}
			}
		}
		Command::Preflight {
			required_bytes,
			reserve_bytes,
		} => {
			let scope = scope::Scope::load_optional(&c.root)?;
			let limit = StorageLimit::load(&c.root)?;
			let free = fs2::available_space(&c.root)?;
			let memory = std::process::Command::new("sysctl")
				.args(["-n", "hw.memsize"])
				.output()
				.ok()
				.filter(|o| o.status.success())
				.and_then(|o| String::from_utf8(o.stdout).ok())
				.and_then(|s| s.trim().parse::<u64>().ok());
			println!(
				"{}",
				json!({"physical_memory_bytes":memory,"linux_meminfo":fs::read_to_string("/proc/meminfo").ok(),"measured_at":chrono::Utc::now()})
			);
			if c.database_url.is_some() {
				let mut connection = db(c.database_url.as_deref()).await?;
				let bytes: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
					.fetch_one(&mut connection)
					.await?;
				println!("{}", json!({"postgres_database_bytes":bytes}));
			}

			let floor = limit.check_floor(&c.root);
			println!(
				"{}",
				json!({"scope_form":scope.as_ref().map(scope::Scope::form),"free_bytes":free,"required_bytes":required_bytes,"reserve_bytes":reserve_bytes,"admitted":free>=required_bytes.saturating_add(reserve_bytes)&&floor.is_ok(),"budget_mode":limit.mode(),"hard_budget_bytes":limit.ceiling_bytes,"database_capacity":"measure PostgreSQL volume separately; expansion depends on data/indexes"})
			);
			floor?;
			ensure!(
				free >= required_bytes.saturating_add(reserve_bytes),
				"resource admission failed"
			);
		}
		Command::Worker {
			once,
			replay_from,
			checkpoint_records,
			checkpoint_seconds,
			retention_age_seconds,
			queue_bytes,
			no_retention,
			storage_retry_seconds,
		} => {
			// A finite drain leaves deletion to the long-running worker.
			let retention = (!once && !no_retention).then_some(retention::Policy {
				age_seconds: retention_age_seconds,
				quota_bytes: queue_bytes,
			});
			let (observer, publisher) =
				write_timing::start(&c.root, c.database_url.as_deref(), "eddn", None);
			let result = observe(
				observer,
				worker(
					&c.root,
					c.database_url.as_deref(),
					once,
					replay_from,
					checkpoint::Policy {
						records: checkpoint_records,
						interval: Duration::from_secs(checkpoint_seconds),
					},
					retention,
					&guard,
					Patience::new(
						Duration::from_secs(storage_retry_seconds),
						tokio::signal::ctrl_c(),
					),
				),
			)
			.await;
			publisher.finish().await;
			result?;
		}
		Command::Download {
			manifest,
			reserve_bytes,
		} => {
			let a = load(&manifest)?;
			println!(
				"{}",
				download::fetch(&c.root, &a, reserve_bytes, false, import_signals()?)
					.await?
					.display()
			);
		}
		Command::Import {
			manifest,
			max_record_bytes,
		} => {
			import(
				&c.root,
				c.database_url.as_deref(),
				&load(&manifest)?,
				max_record_bytes,
				&guard,
			)
			.await?;
		}
		Command::ImportShards(args) => {
			store::require_retained(&c.root, "import-shards")?;
			shard_queue::run(c.database_url.as_deref(), &guard, args).await?;
		}
		Command::Reconcile {
			manifests,
			reserve_bytes,
			max_record_bytes,
		} => {
			let _guard = lock(&c.root, "reconcile.lock")?;
			let templates: Vec<Artifact> = load(&manifests)?;
			let mut list = Vec::new();
			for a in templates {
				let a = download::discover(a).await?;
				atomic(
					&c.root
						.join("artifacts")
						.join(format!("{}.discovered.json", a.id())),
					&a,
				)?;
				list.push(a);
			}
			let scope = scope::Scope::load(&c.root)?;
			let state = spansh_chain::State::load(&c.root, &intake(&c.root, &scope)?)?;
			if let Some(a) =
				spansh_chain::select(&list, &state.generations, false, MonthMode::Normal)?
			{
				let shutdown = import_signals()?;
				tokio::pin!(shutdown);
				download::fetch(&c.root, a, reserve_bytes, false, &mut shutdown).await?;
				import_with_shutdown(
					&c.root,
					c.database_url.as_deref(),
					a,
					max_record_bytes,
					&guard,
					ImportMode::Local {
						month_mode: MonthMode::Normal,
					},
					&mut shutdown,
				)
				.await?;
			} else {
				println!("no newer snapshot");
			}
		}
		Command::CatchUp {
			manifests,
			from,
			until,
			reserve_bytes,
			max_record_bytes,
		} => {
			ensure!(
				from < until && until - from <= chrono::Duration::days(31),
				"explicit archive range must be 1..31 days"
			);
			// Exclusive lock proves a capture process currently owns the queue.
			ensure!(
				lock(&c.root, "capture.lock").is_err() && c.root.join("listener.json").exists(),
				"start listener before archive catch-up"
			);
			let mut list: Vec<Artifact> = load(&manifests)?;
			order_archives(&mut list)?;
			ensure!(!list.is_empty(), "empty archive list");
			for a in &list {
				ensure!(
					a.kind == "archive" && a.coverage_start >= from && a.coverage_end <= until,
					"archive outside selected range"
				);
				a.validate(false)?;
			}
			let plan = json!({"from":from,"until":until,"artifacts":list});
			let ledger = c.root.join("catch-up-plan.json");
			if ledger.exists() {
				ensure!(
					{
						let old = load::<Value>(&ledger)?;
						old["from"] == plan["from"]
							&& old["until"] == plan["until"]
							&& old["artifacts"].as_array().is_some_and(|rows| {
								rows.iter()
									.all(|a| plan["artifacts"].as_array().unwrap().contains(a))
							})
					},
					"one-time catch-up already pinned to another range/list"
				);
			}
			atomic(&ledger, &plan)?;
			let shutdown = import_signals()?;
			tokio::pin!(shutdown);
			catch_up_artifacts(&list, async |a| {
				download::fetch(&c.root, a, reserve_bytes, false, &mut shutdown).await?;
				import_with_shutdown(
					&c.root,
					c.database_url.as_deref(),
					a,
					max_record_bytes,
					&guard,
					ImportMode::Local {
						month_mode: MonthMode::Normal,
					},
					&mut shutdown,
				)
				.await
				.map(|(interrupted, _)| interrupted)
			})
			.await?;
			let available_until = list.iter().map(|a| a.coverage_end).max();
			let listener: Value = load(&c.root.join("listener.json"))?;
			let state = json!({"requested_from":from,"requested_until":until,"processed_artifacts":list.len(),"available_until":available_until,"listener":listener,"coverage":"partial selected finalized archives; unfilled range after available_until to listener start/current day; source delivery and family completeness not guaranteed"});
			atomic(&c.root.join("catch-up-state.json"), &state)?;
			println!("{state}");
		}
		Command::FillGaps {
			max_days,
			from,
			reserve_bytes,
			max_record_bytes,
		} => {
			gaps::fill(
				&guard,
				c.database_url.as_deref(),
				gaps::FillOptions {
					max_days,
					from,
					reserve_bytes,
					max_record_bytes,
				},
			)
			.await?;
		}
		Command::Cleanup {
			apply,
			limit,
			older_than_seconds,
			discard_held,
		} => {
			ensure!((1..=100_000).contains(&limit), "limit must be 1..100000");
			let report = retention::cleanup(
				&c.root,
				&retention::Cleanup {
					older_than_seconds,
					limit,
					apply,
					discard_held,
				},
			)?;
			println!("{}", serde_json::to_string(&report)?);
		}
		Command::ClassifyHistory {
			from,
			through,
			apply,
		} => {
			println!("{}", classify_history::run(&c.root, from, through, apply)?);
		}
		Command::Replay(options) => {
			let (report, interrupted) = Box::pin(replay::run(
				&c.root,
				c.database_url.as_deref(),
				&options,
				&guard,
				import_signals()?,
			))
			.await?;
			println!("{report}");
			if interrupted {
				return Err(ImportInterrupted.into());
			}
		}
		Command::FollowGalaxy { once } => {
			follow_galaxy::run(&c.root, c.database_url.as_deref(), once, &guard).await?;
		}
		Command::CopyToGalaxy => {
			println!("{}", old_galaxy::copy(c.database_url.as_deref()).await?);
		}
		Command::CompareGalaxy { systems, inhabited } => {
			let url = c.database_url.as_deref();
			let found = old_galaxy::compare(url, systems, inhabited).await?;
			println!("{}", serde_json::to_string_pretty(&found)?);
		}
		Command::ReplayFootfall { from, through } => {
			let url = c.database_url.as_deref();
			let report =
				footfall_replay::replay_footfall(&c.root, url, from, through, &guard).await?;
			println!("{report}");
		}
		Command::ReplayOrganicFootfall { after, limit } => {
			let url = c.database_url.as_deref();
			let report =
				footfall_replay::replay_organic_footfall(&c.root, url, after, limit, &guard)
					.await?;
			println!("{report}");
		}
		Command::Purge {
			before,
			limit,
			apply,
		} => {
			ensure!((1..=100_000).contains(&limit), "limit must be 1..100000");
			println!(
				"{}",
				edda_galaxy::purge_superseded(
					&mut db(c.database_url.as_deref()).await?,
					&before,
					limit,
					!apply
				)
				.await?
			);
		}
		Command::CompactRecords { limit, apply } => {
			guard.check(&StorageLimit::load(&c.root)?)?;
			let mut connection = db(c.database_url.as_deref()).await?;
			budget::Monitor::load(&c.root)?
				.check(&mut connection)
				.await?;
			println!(
				"{}",
				edda_galaxy::compact_records(&mut connection, limit, !apply).await?
			);
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn compaction_accepts_its_earlier_name() {
		for name in ["compact-records", "compact-baseline"] {
			let cli = Cli::try_parse_from(["edda-galaxy-sync", name, "--limit", "3"]).unwrap();
			assert!(matches!(
				cli.command,
				Command::CompactRecords {
					limit: 3,
					apply: false
				}
			));
		}
		let mut command = Cli::command();
		let help = command.render_long_help().to_string();
		assert!(help.contains("compact-records"));
		assert!(!help.contains("compact-baseline"));
	}
}
