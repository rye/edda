use crate::{
	Artifact, BOOTSTRAP_PIN, ImportInterrupted, ImportMode, MonthMode, Patience, REBOOTSTRAP_PIN,
	ResourceGuard, archive_probe, archive_url, atomic, budget, catch_up_artifacts,
	check_import_interrupt, checkpoint, configure_scope, coverage, db, download, explorer_tiles,
	gaps, guarded_listen, import, import_hold, import_interrupted, import_signals,
	import_with_shutdown, init, interruptible_blocking, load, lock, maintenance,
	maintenance_coverage_status, order_archives, parser, performance, replay, reporting, retention,
	retry_rejected, scope, spansh_chain, spool, status, store, worker, write_timing,
};
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, parser::ValueSource};
use edd_eddn::retry;
use edd_galaxy::storage_limit::StorageLimit;
use edd_galaxy::write_timing::observe;
use serde_json::{Value, json};
use std::{
	fs::{self, File},
	io::BufReader,
	path::PathBuf,
	time::Duration,
};

#[derive(Parser)]
#[command(about = "Durable EDDN capture and independent complete-galaxy projection")]
pub(super) struct Cli {
	/// Shared TOML file for `listen` (overrides `EDDINGTON_CONFIG`).
	#[arg(long, global = true, conflicts_with = "no_config")]
	config: Option<PathBuf>,
	/// Disable shared TOML settings for listen.
	#[arg(long, global = true)]
	no_config: bool,
	#[arg(long, default_value_os_t = PathBuf::from(edd_config::state_root(std::path::Path::new("."))).join("galaxy-sync"))]
	root: PathBuf,
	#[arg(long, env = "DATABASE_URL", hide_env_values = true)]
	database_url: Option<String>,
	/// Free bytes to reserve on both volumes (default 10 GiB).
	#[arg(long)]
	pub(super) disk_reserve_bytes: Option<u64>,
	#[arg(long)]
	database_volume: Option<PathBuf>,
	/// Import telemetry volume measured on this host.
	/// Overrides `EDDINGTON_GALAXY_DATABASE_VOLUME_PATH`.
	#[arg(long)]
	database_volume_path: Option<PathBuf>,
	/// Detail heatmap center X, center Z and half extent in light years.
	#[arg(long, num_args = 3, allow_hyphen_values = true)]
	coverage_detail: Option<Vec<f64>>,
	#[command(subcommand)]
	pub(super) command: Command,
}

impl Cli {
	fn coverage_detail(&self) -> Result<Option<coverage::Detail>> {
		// Clap counts the values of each occurrence, and collects those of all.
		let values = self.coverage_detail.as_deref().map(<[f64; 3]>::try_from);
		let values = values
			.transpose()
			.context("--coverage-detail needs three values and can be given only once")?;
		Ok(values.map(|[x, z, half_extent_ly]| coverage::Detail {
			x,
			z,
			half_extent_ly,
		}))
	}
}

#[derive(Subcommand)]
pub(super) enum Command {
	/// Capture EDDN, stream a full baseline into a fresh database and maintain it.
	/// Requires --database-volume. The first run downloads the entire Spansh galaxy.
	FullSync {
		/// After each dump cycle, fill recorded capture gaps from the public EDDN
		/// archives, one importable UTC day at a time. Off by default.
		#[arg(long)]
		fill_gaps: bool,
	},
	/// Finish an externally verified full load, then run maintenance alongside an existing listener.
	Handoff {
		/// Affirm verified EOF, no failed upstream pipes or rejects on any run, and this total count of unsampled batches.
		#[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
		verified_batches: i64,
		/// Drain queued messages and perform just one maintenance cycle.
		#[arg(long)]
		once: bool,
		/// After each dump cycle, fill recorded capture gaps from the public EDDN
		/// archives, one importable UTC day at a time. Off by default.
		#[arg(long)]
		fill_gaps: bool,
	},
	Init,
	Migrate,
	/// Build and publish galaxy explorer tile generations.
	ExplorerTiles(explorer_tiles::Args),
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

	/// Let this root collect the whole galaxy. Every import needs it.
	ConfigureScope {
		#[arg(long, required = true)]
		all: bool,
	},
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
			default_values = edd_galaxy::projected_archive_families()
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
		/// After each dump cycle, fill recorded capture gaps from the public EDDN
		/// archives, one importable UTC day at a time. Off by default.
		#[arg(long)]
		fill_gaps: bool,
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
		#[arg(long, default_value = edd_eddn::DEFAULT_ENDPOINT)]
		endpoint: String,
		#[arg(long, default_value_t = edd_eddn::DEFAULT_QUEUE_BYTES)]
		queue_bytes: u64,
		#[arg(long, default_value_t = edd_eddn::DEFAULT_RESERVE_BYTES)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = edd_eddn::DEFAULT_MAX_RECORD_BYTES)]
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
			default_value_t = edd_eddn::DEFAULT_QUEUE_BYTES,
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
	/// Project selected acknowledged messages again; a dry run unless `--apply`.
	///
	/// Selects held messages, or with `--include-projected` every matching one
	/// still in the spool. Can run beside the worker, retention and capture.
	/// Repeating or interrupting the command is safe; continue a limited or
	/// interrupted run with `--from` and the reported `next_sequence`.
	Replay(replay::Options),
	/// Inspect or thin the import progress samples behind the dashboard.
	#[command(subcommand)]
	ImportProgress(ImportProgressCommand),
	/// Collect query performance once, or report what was found.
	#[command(subcommand)]
	Performance(PerformanceCommand),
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
/// `input` is the whole command line, including the program name.
///
/// # Errors
/// Returns an error if the selected command fails.
pub async fn run(input: Vec<std::ffi::OsString>) -> Result<std::process::ExitCode> {
	match dispatch(input).await {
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
	/// The name this process's database sessions carry, so a query can be traced
	/// to the command that ran it.
	fn component(&self) -> &'static str {
		match self {
			Self::Worker { .. } => "edd-eddn-worker",
			Self::Listen { .. } => "edd-eddn-listen",
			Self::RetryRejected { .. } => "edd-eddn-retry",
			Self::Maintain { .. } | Self::Handoff { .. } | Self::FullSync { .. } => {
				"edd-spansh-maintain"
			}
			Self::Import { .. } | Self::Reconcile { .. } => "edd-spansh-import",
			Self::CatchUp { .. } => "edd-archive-catch-up",
			Self::FillGaps { .. } => "edd-archive-fill-gaps",
			Self::ExplorerTiles(_) => "edd-explorer-tiles",
			Self::Replay(_) => "edd-eddn-replay",
			Self::Migrate => "edd-galaxy-migrate",
			Self::StorageReport | Self::Status { .. } | Self::Preflight { .. } => {
				"edd-galaxy-status"
			}
			Self::ImportProgress(_) => "edd-galaxy-cleanup",
			Self::Performance(_) => "edd-performance",
			// These do not connect today.
			Self::Init
			| Self::ImportHold(_)
			| Self::ConfigureBudget { .. }
			| Self::ConfigureScope { .. }
			| Self::Verify { .. }
			| Self::Adopt { .. }
			| Self::DiscoverArchives { .. }
			| Self::SizeSample { .. }
			| Self::Inspect { .. }
			| Self::Download { .. }
			| Self::Cleanup { .. } => "edd-galaxy-sync",
		}
	}
}

#[expect(
	clippy::too_many_lines,
	reason = "the command dispatch keeps each CLI arm with its startup and exit ordering"
)]
async fn dispatch(input: Vec<std::ffi::OsString>) -> Result<()> {
	let matches = Cli::command().get_matches_from(input);
	let c = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
	edd_pg_session::set_default_application_name(c.command.component());
	if let Command::Listen {
		endpoint,
		queue_bytes,
		reserve_bytes,
		max_record_bytes,
		storage_retry_seconds,
	} = c.command
	{
		let (config, directory) = if c.no_config {
			None
		} else {
			edd_config::shared_application_table::<edd_eddn::Config>(
				"edd-galaxy-sync",
				"eddn",
				c.config.as_deref(),
			)?
		}
		.unwrap_or_default();
		let mut config = config.rebased(&directory);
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
	let coverage_detail = c.coverage_detail()?;
	let report_config = reporting::Config::new(
		c.database_volume_path
			.clone()
			.or_else(|| {
				edd_config::environment("EDDINGTON_GALAXY_DATABASE_VOLUME_PATH").map(PathBuf::from)
			})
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
	let guard = ResourceGuard {
		root: c.root.clone(),
		database_volume: c.database_volume.clone(),
		reserve: c.disk_reserve_bytes.unwrap_or(10_737_418_240),
		reporting: report_config,
		fence: None,
		hosted: false,
	};
	if let Command::FullSync { fill_gaps } = c.command {
		let mut guard = guard;
		guard.reserve = c.disk_reserve_bytes.unwrap_or(50 << 30);
		return Box::pin(crate::full_sync::run(guard, c.database_url, fill_gaps)).await;
	}
	if let Command::Handoff {
		verified_batches,
		once,
		fill_gaps,
	} = c.command
	{
		let mut guard = guard;
		guard.reserve = c.disk_reserve_bytes.unwrap_or(50 << 30);
		return Box::pin(crate::full_sync::handoff(
			guard,
			c.database_url,
			verified_batches,
			once,
			fill_gaps,
		))
		.await;
	}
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
	match c.command {
		Command::Init
		| Command::ImportProgress(_)
		| Command::Performance(_)
		| Command::Listen { .. }
		| Command::Handoff { .. }
		| Command::FullSync { .. } => {}
		Command::ImportHold(command) => import_hold::run(&c.root, command)?,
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
			report["scoped"] = json!(scope.is_some());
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
			parser::check_record_bound(max_record_bytes)?;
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
			fill_gaps,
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
						fill_gaps,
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
		Command::ConfigureScope { all: _ } => {
			let scope = configure_scope(&c.root)?;
			println!("{}", json!({"scope":scope,"scope_hash":scope.intake()}));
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
		Command::ExplorerTiles(args) => {
			explorer_tiles::run(&args, &c.root, c.database_url.as_deref(), &guard).await?;
		}
		Command::Migrate => {
			let mut db = db(c.database_url.as_deref()).await?;
			store::migrate(&mut db).await?;
		}
		Command::Status {
			spansh_coverage: true,
		} => {
			let scope = scope::Scope::load(&c.root)?;
			println!("{}", maintenance_coverage_status(&c.root, &scope.intake())?);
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
				let coverage = maintenance_coverage_status(&c.root, &scope.intake())?;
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
				println!("{}", store::status(connection).await?);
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
				json!({"scoped":scope.is_some(),"free_bytes":free,"required_bytes":required_bytes,"reserve_bytes":reserve_bytes,"admitted":free>=required_bytes.saturating_add(reserve_bytes)&&floor.is_ok(),"budget_mode":limit.mode(),"hard_budget_bytes":limit.ceiling_bytes,"database_capacity":"measure PostgreSQL volume separately; expansion depends on data/indexes"})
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
			let state = spansh_chain::State::load(&c.root, &scope.intake())?;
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
					now: chrono::Utc::now(),
					max_days,
					from,
					after: None,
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
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn coverage_detail_takes_three_values_once() -> Result<()> {
		let parse = |occurrences: usize| {
			let detail = ["--coverage-detail", "-1", "2", "3"].repeat(occurrences);
			Cli::try_parse_from([&["sync"], &*detail, &["init"]].concat())
		};
		assert!(parse(0)?.coverage_detail()?.is_none());
		let detail = parse(1)?.coverage_detail()?.context("a detail")?;
		assert_eq!((detail.x, detail.z, detail.half_extent_ly), (-1., 2., 3.));
		let error = parse(2)?.coverage_detail().unwrap_err();
		assert!(error.to_string().contains("only once"));
		Ok(())
	}
}
