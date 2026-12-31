mod catch_up;
mod discover_archives;
mod listen;
mod preflight;
mod reconcile;
mod size_sample;
mod status;
mod worker;

use crate::{
	artifact_kind::ArtifactKind,
	budget, coverage,
	database::{self, import_progress, schema},
	download::{self, Artifact},
	encoding::Encoding,
	explorer_tiles, gaps,
	guard::ResourceGuard,
	import, import_hold, init,
	interrupt::{
		ImportInterrupted, check_import_interrupt, import_interrupted, import_signals,
		interruptible_blocking,
	},
	maintenance, performance,
	refusal::retry_rejected,
	replay, reporting,
	scope::{self, configure_scope},
};
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use edd_eddn::{
	retention, spool,
	storage::{atomic, load},
};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(
	about = "Keep a database of the whole galaxy: import Spansh dumps, and capture and merge live EDDN messages"
)]
pub(super) struct Cli {
	/// Shared TOML file with settings for `listen`. Overrides `EDDINGTON_CONFIG`.
	#[arg(long, global = true, conflicts_with = "no_config")]
	config: Option<PathBuf>,
	/// Do not read the shared TOML file, so that `listen` uses only its options.
	#[arg(long, global = true)]
	no_config: bool,
	/// Directory with the EDDN spool, the downloaded files and the checkpoints. `init`
	/// prepares it.
	#[arg(long, default_value_os_t = PathBuf::from(edd_config::state_root(std::path::Path::new("."))).join("galaxy-sync"))]
	root: PathBuf,
	/// PostgreSQL connection string. The login has to be able to write the galaxy tables, and
	/// for `migrate` to create schemas.
	#[arg(long, env = "DATABASE_URL", hide_env_values = true)]
	database_url: Option<String>,
	/// Free bytes to leave on the volume of the root, and on that of --database-volume if
	/// given. The default is 10 GiB, and 50 GiB for `full-sync` and `handoff`.
	#[arg(long)]
	pub(super) disk_reserve_bytes: Option<u64>,
	/// A directory on the volume of the PostgreSQL data, if it is on this host. Work stops
	/// before its free space falls below the reserve.
	#[arg(long)]
	database_volume: Option<PathBuf>,
	/// A directory on the volume whose free space the dashboard shows for the database
	/// during an import. The default is --database-volume. Overrides
	/// `EDDINGTON_GALAXY_DATABASE_VOLUME_PATH`.
	#[arg(long)]
	database_volume_path: Option<PathBuf>,
	/// Show the systems of an import around a place also in a finer grid on the dashboard.
	/// The values are X and Z of its center, and half its width, up to 500, in light years.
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
	/// Set up a new galaxy database from the dump of the whole galaxy: capture EDDN, load the
	/// dump into a fresh database, then maintain it. Requires --database-volume. The first run
	/// downloads the entire Spansh galaxy.
	FullSync {
		/// After each dump cycle, fill recorded capture gaps from the public EDDN
		/// archives, one importable UTC day at a time. Off by default.
		#[arg(long)]
		fill_gaps: bool,
	},
	/// Finish a dump of the whole galaxy that `eddington galaxy-store load` has loaded, then
	/// do what `maintain` does. `listen` has to run on the same root already.
	Handoff {
		/// How many batches the load stored: `skipped` and `batches` of its last run together.
		/// Giving it confirms that the dump was read to its end without a sample, and that no
		/// run rejected a record or had an input that failed.
		#[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
		verified_batches: i64,
		/// Merge the waiting messages and look for new dumps once, then end.
		#[arg(long)]
		once: bool,
		/// After each dump cycle, fill recorded capture gaps from the public EDDN
		/// archives, one importable UTC day at a time. Off by default.
		#[arg(long)]
		fill_gaps: bool,
	},
	/// Prepare the root: create its directories and the EDDN spool. Existing data stays.
	Init,
	/// Create the galaxy schemas, or add what is new. Services can keep running.
	Migrate {
		/// Also let this PostgreSQL login serve the dashboard's reports and ask for Spansh
		/// dumps. The API then refuses galaxy searches with this login, unless its settings
		/// have `galaxy_allow_privileged_login`.
		#[arg(long)]
		dashboard_login: Option<String>,
	},
	/// Build, publish and remove the tiles of the galaxy map on the dashboard.
	ExplorerTiles(explorer_tiles::Args),
	/// Limit the disk space that the root and the galaxy tables may use together.
	ConfigureBudget {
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
		disk_floor_only: bool,
	},
	/// Print how much disk space the database tables and the files of the root use.
	StorageReport,

	/// Let this root collect the whole galaxy. Every import needs it.
	ConfigureScope {
		/// Collect all systems. There is no other choice, and the option confirms it.
		#[arg(long, required = true)]
		all: bool,
	},
	/// Read a downloaded file again and check that it still has the SHA-256 sum recorded for
	/// it.
	Verify {
		/// Manifest of the file, as written by `inspect`.
		#[arg(long)]
		manifest: PathBuf,
	},
	/// Use a file that was downloaded in another way. It is linked into the root, not copied,
	/// so it has to be on the same file system.
	Adopt {
		/// Manifest of the file, as written by `inspect`.
		#[arg(long)]
		manifest: PathBuf,
		/// The downloaded file.
		#[arg(long)]
		input: PathBuf,
	},
	/// Write a list of the daily EDDN archives in a range of days, for `catch-up`. Asks only
	/// for their sizes and versions.
	DiscoverArchives(discover_archives::Args),
	/// Let `maintain` keep running, but delay the import of its next dump.
	#[command(subcommand)]
	ImportHold(import_hold::Command),
	/// Keep the galaxy database current: import new Spansh dumps at an interval and merge the
	/// captured EDDN messages. Runs until it is stopped. Capture needs `listen` beside it.
	Maintain {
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
		fill_gaps: bool,
		/// Accept addresses on this computer without encryption, for tests.
		#[arg(long, hide = true)]
		allow_loopback_http: bool,
		/// Look for dumps and merge the waiting messages once, then end. A failure ends with
		/// an error.
		#[arg(long)]
		once: bool,
	},
	/// Count the systems, bodies and stations in a small sample of a dump, and measure its
	/// records.
	SizeSample(size_sample::Args),
	/// Try the captured messages again that could not be unpacked and were kept in the root,
	/// for example because they were too long. Merge those that can be read now. Stop
	/// `maintain` and `worker` first.
	RetryRejected {
		/// Longest message to accept, in bytes, up to 256 MiB.
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Ask a server for the size and version of a file, and write a manifest that pins both.
	/// The file itself is not downloaded. `download` and `import` need the manifest.
	Inspect {
		/// Address of the file. It has to begin with https.
		#[arg(long)]
		url: String,
		/// What the file holds.
		#[arg(long)]
		kind: ArtifactKind,
		/// How the file is compressed.
		#[arg(long, default_value = "gzip")]
		encoding: Encoding,
		/// Start of the time that the file covers, such as 2026-01-02T00:00:00Z. For a day,
		/// week or month dump, it is computed from the end instead.
		#[arg(long)]
		coverage_start: chrono::DateTime<chrono::Utc>,
		/// End of the time that the file covers, such as 2026-01-03T00:00:00Z. For a dump, the
		/// server's time of the last change is used instead.
		#[arg(long)]
		coverage_end: chrono::DateTime<chrono::Utc>,
		/// Where to write the manifest. The file must not exist yet.
		#[arg(long)]
		output: PathBuf,
	},
	/// Print the state of the root: the spool, the imports and what the dumps cover. With a
	/// database, also its state.
	Status(status::Args),
	/// Check that the volume of the root has enough free space for planned work.
	Preflight(preflight::Args),
	/// Capture live EDDN messages into the spool until stopped. `maintain` or `worker` merges
	/// them.
	Listen(listen::Args),
	/// Merge the captured EDDN messages into the database. Not needed beside `maintain`, which
	/// does the same.
	Worker(worker::Args),
	/// Download the file of a manifest into the root. Run it again to resume.
	Download {
		/// Manifest of the file, as written by `inspect`.
		#[arg(long)]
		manifest: PathBuf,
		/// Free bytes to leave on the volume of the root.
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
	},
	/// Import a downloaded dump or archive into the database. Run it again to resume.
	Import {
		/// Manifest of the file, as written by `inspect`.
		#[arg(long)]
		manifest: PathBuf,
		/// Longest record to accept, in bytes, up to 256 MiB.
		#[arg(long, default_value_t = 16_777_216)]
		max_record_bytes: usize,
	},
	/// Download and import the smallest dump of a list that continues what is already
	/// imported.
	Reconcile(reconcile::Args),
	/// Import a list of daily EDDN archives, once. Capture has to run on the same root.
	CatchUp(catch_up::Args),
	/// Import the daily EDDN archives of days on which capture missed messages.
	FillGaps {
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
	},
	/// Delete handled messages from the capture spool; a dry run unless `--apply`.
	///
	/// Messages whose outcome is held for replay (unsupported, deferred or
	/// rejected) or not recorded are reported and kept.
	Cleanup {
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
	},
	/// Merge messages of the spool again that the worker has already tried; a dry run unless
	/// `--apply`.
	///
	/// Selects held messages, which could not be merged so far, or with
	/// `--include-projected` every matching one still in the spool. Can run beside the worker, retention and capture.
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
		#[arg(long, default_value_t = import_progress::DEFAULT_SAMPLES)]
		samples: i32,
		/// Most samples deleted in one run.
		#[arg(long, default_value_t = import_progress::DEFAULT_LIMIT)]
		limit: i64,
		/// Delete the samples. Without it they are only counted.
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

/// Runs the galaxy sync command-line application.
/// `input` is the whole command line, including the program name.
///
/// # Errors
/// Returns an error if the selected command fails.
pub async fn run(input: Vec<std::ffi::OsString>) -> Result<std::process::ExitCode> {
	match dispatch(input).await {
		Ok(()) => Ok(std::process::ExitCode::SUCCESS),
		Err(error) if error.is::<listen::CaptureStopped>() => {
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
			Self::Worker(_) => "edd-eddn-worker",
			Self::Listen(_) => "edd-eddn-listen",
			Self::RetryRejected { .. } => "edd-eddn-retry",
			Self::Maintain { .. } | Self::Handoff { .. } | Self::FullSync { .. } => {
				"edd-spansh-maintain"
			}
			Self::Import { .. } | Self::Reconcile(_) => "edd-spansh-import",
			Self::CatchUp(_) => "edd-archive-catch-up",
			Self::FillGaps { .. } => "edd-archive-fill-gaps",
			Self::ExplorerTiles(_) => "edd-explorer-tiles",
			Self::Replay(_) => "edd-eddn-replay",
			Self::Migrate { .. } => "edd-galaxy-migrate",
			Self::StorageReport | Self::Status(_) | Self::Preflight(_) => "edd-galaxy-status",
			Self::ImportProgress(_) => "edd-galaxy-cleanup",
			Self::Performance(_) => "edd-performance",
			// These do not connect today.
			Self::Init
			| Self::ImportHold(_)
			| Self::ConfigureBudget { .. }
			| Self::ConfigureScope { .. }
			| Self::Verify { .. }
			| Self::Adopt { .. }
			| Self::DiscoverArchives(_)
			| Self::SizeSample(_)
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
	if let Command::Listen(args) = c.command {
		let config_file = c.config.as_deref();
		return listen::run(
			args,
			&matches,
			c.root,
			c.database_url,
			config_file,
			c.no_config,
		)
		.await;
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
		let report = import_progress::prune(
			&mut database::connect(c.database_url.as_deref()).await?,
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
				let mut db = database::connect(c.database_url.as_deref()).await?;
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
		println!("Initialized {}", c.root.display());
		return Ok(());
	}
	// The worker looks for itself, and again if storage refuses at first.
	ensure!(
		matches!(c.command, Command::Worker(_)) || spool::exists(&c.root)?,
		"there is no EDDN spool in {}; run `eddington galaxy init` for this root first",
		c.root.display()
	);
	match c.command {
		Command::Init
		| Command::ImportProgress(_)
		| Command::Performance(_)
		| Command::Listen(_)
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
			ensure!(
				!output.exists(),
				"{} already exists; choose another --output",
				output.display()
			);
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
		Command::SizeSample(args) => size_sample::run(&args)?,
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
		Command::DiscoverArchives(args) => discover_archives::run(&args).await?,
		Command::ConfigureScope { .. } => {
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
			println!("Verified {id}");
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
		Command::Migrate { dashboard_login } => {
			let mut db = database::connect(c.database_url.as_deref()).await?;
			schema::migrate(&mut db).await?;
			if let Some(login) = dashboard_login {
				edd_galaxy::grant_dashboard(&mut db, &login).await?;
			}
		}
		Command::Status(args) => status::run(&args, &c.root, c.database_url.as_deref()).await?,
		Command::Preflight(args) => {
			preflight::run(&args, &c.root, c.database_url.as_deref()).await?;
		}
		Command::Worker(args) => {
			worker::run(&args, &c.root, c.database_url.as_deref(), &guard).await?;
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
			import::run(
				&c.root,
				c.database_url.as_deref(),
				&load(&manifest)?,
				max_record_bytes,
				&guard,
			)
			.await?;
		}
		Command::Reconcile(args) => {
			reconcile::run(&args, &c.root, c.database_url.as_deref(), &guard).await?;
		}
		Command::CatchUp(args) => {
			catch_up::run(&args, &c.root, c.database_url.as_deref(), &guard).await?;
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
			ensure!(
				(1..=100_000).contains(&limit),
				"--limit must be from 1 to 100000"
			);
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
			let summary = Box::pin(replay::run(
				&c.root,
				c.database_url.as_deref(),
				&options,
				&guard,
				import_signals()?,
			))
			.await?;
			println!("{}", summary.report());
			if summary.interrupted {
				return Err(ImportInterrupted.into());
			}
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::checkpoint;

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

	#[test]
	fn archive_family_defaults_match_projector() {
		let cli = Cli::try_parse_from([
			"edd-galaxy-sync",
			"discover-archives",
			"--from",
			"2026-12-01",
			"--until",
			"2026-12-02",
			"--output",
			"archives.json",
		])
		.unwrap();
		let Command::DiscoverArchives(args) = cli.command else {
			panic!("expected archive discovery");
		};
		let families = args.families;
		assert_eq!(
			families,
			edd_galaxy::projected_archive_families().collect::<Vec<_>>()
		);
		for family in [
			"Location",
			"SAASignalsFound",
			"CarrierJump",
			"FSSSignalDiscovered",
			"ApproachSettlement",
			"NavBeaconScan",
			"NavRoute",
			"DockingGranted",
			"DockingDenied",
			"ScanOrganic",
			"FCMaterials",
		] {
			assert!(families.contains(&format!("Journal.{family}")));
		}
		for family in [
			"Commodity",
			"Outfitting",
			"Outfitting3",
			"Shipyard",
			"CAPI.FCMaterials",
		] {
			assert_eq!(families.iter().filter(|f| *f == family).count(), 1);
		}
	}

	#[test]
	fn worker_checkpoint_flags_default_to_the_policy_and_override_it() {
		let parse = |extra: &[&str]| {
			let cli = Cli::try_parse_from(["edd-galaxy-sync", "worker"].iter().chain(extra))?;
			let Command::Worker(args) = cli.command else {
				panic!("expected worker");
			};
			Ok::<_, clap::Error>((args.checkpoint_records, args.checkpoint_seconds))
		};
		let defaults = checkpoint::Policy::default();
		assert_eq!(
			parse(&[]).unwrap(),
			(defaults.records, defaults.interval.as_secs())
		);
		assert_eq!(parse(&[]).unwrap(), (2_000, 10));
		assert_eq!(
			parse(&["--checkpoint-records", "50", "--checkpoint-seconds", "3"]).unwrap(),
			(50, 3)
		);
		parse(&["--checkpoint-records", "0"]).unwrap_err();
		parse(&["--checkpoint-seconds", "0"]).unwrap_err();
	}
}
