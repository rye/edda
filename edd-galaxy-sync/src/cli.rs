mod catch_up;
mod cleanup;
mod configure_budget;
mod discover_archives;
mod fill_gaps;
mod inspect;
mod listen;
mod maintain;
mod preflight;
mod reconcile;
mod size_sample;
mod status;
mod worker;

use crate::{
	budget, coverage,
	database::{self, import_progress, schema},
	download::{self, Artifact},
	explorer_tiles, full_sync,
	guard::ResourceGuard,
	import, import_hold, init,
	interrupt::{
		ImportInterrupted, check_import_interrupt, import_interrupted, import_signals,
		interruptible_blocking,
	},
	performance,
	refusal::retry_rejected,
	replay, reporting,
	scope::{self, configure_scope},
};
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use edd_eddn::{spool, storage::load};
use serde_json::json;
use std::{
	path::{Path, PathBuf},
	time::Duration,
};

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
	/// What the options before the command say about disks and about reports of progress.
	///
	/// `dispatch` asks for it even if the command does not use it, so that a wrong option is
	/// always an error. Only `listen` ignores the options about reports.
	fn guard(&self) -> Result<ResourceGuard> {
		Ok(ResourceGuard {
			root: self.root.clone(),
			database_volume: self.database_volume.clone(),
			reserve: self
				.disk_reserve_bytes
				.unwrap_or_else(|| self.command.default_disk_reserve()),
			reporting: self.reporting()?,
			fence: None,
			hosted: false,
		})
	}

	fn reporting(&self) -> Result<reporting::Config> {
		if matches!(self.command, Command::Listen(_)) {
			// Capture imports nothing. A mistake in these options must not stop it.
			return Ok(reporting::Config::default());
		}
		let coverage_detail = self.coverage_detail()?;
		let database_volume_path = self
			.database_volume_path
			.clone()
			.or_else(|| {
				edd_config::environment("EDDINGTON_GALAXY_DATABASE_VOLUME_PATH").map(PathBuf::from)
			})
			.or_else(|| self.database_volume.clone());
		Ok(reporting::Config::new(
			database_volume_path,
			coverage_detail,
		))
	}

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
	ConfigureBudget(configure_budget::Args),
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
	Maintain(maintain::Args),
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
	Inspect(inspect::Args),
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
	FillGaps(fill_gaps::Args),
	/// Delete handled messages from the capture spool; a dry run unless `--apply`.
	///
	/// Messages whose outcome is held for replay (unsupported, deferred or
	/// rejected) or not recorded are reported and kept.
	Cleanup(cleanup::Args),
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
			Self::Maintain(_) | Self::Handoff { .. } | Self::FullSync { .. } => {
				"edd-spansh-maintain"
			}
			Self::Import { .. } | Self::Reconcile(_) => "edd-spansh-import",
			Self::CatchUp(_) => "edd-archive-catch-up",
			Self::FillGaps(_) => "edd-archive-fill-gaps",
			Self::ExplorerTiles(_) => "edd-explorer-tiles",
			Self::Replay(_) => "edd-eddn-replay",
			Self::Migrate { .. } => "edd-galaxy-migrate",
			Self::StorageReport | Self::Status(_) | Self::Preflight(_) => "edd-galaxy-status",
			Self::ImportProgress(_) => "edd-galaxy-cleanup",
			Self::Performance(_) => "edd-performance",
			// These do not connect today.
			Self::Init
			| Self::ImportHold(_)
			| Self::ConfigureBudget(_)
			| Self::ConfigureScope { .. }
			| Self::Verify { .. }
			| Self::Adopt { .. }
			| Self::DiscoverArchives(_)
			| Self::SizeSample(_)
			| Self::Inspect(_)
			| Self::Download { .. }
			| Self::Cleanup(_) => "edd-galaxy-sync",
		}
	}

	/// The free bytes to leave on the disks if `--disk-reserve-bytes` is not given.
	fn default_disk_reserve(&self) -> u64 {
		match self {
			// These load the whole galaxy, or finish loading it.
			Self::FullSync { .. } | Self::Handoff { .. } => 50 << 30,
			_ => 10 << 30,
		}
	}

	/// Whether the command can start only if the root already has a spool.
	///
	/// `init` and `full-sync` create it, and `import-progress` and `performance` use only
	/// the database. The other exceptions look for it themselves: `listen` and `worker`
	/// because they look again if storage refuses at first.
	fn needs_spool(&self) -> bool {
		!matches!(
			self,
			Self::Init
				| Self::FullSync { .. }
				| Self::ImportProgress(_)
				| Self::Performance(_)
				| Self::Handoff { .. }
				| Self::Listen(_)
				| Self::Worker(_)
		)
	}
}

/// Reads the command line, checks what the command needs, and runs it.
///
/// The order of the checks decides which error is shown if several things are wrong.
async fn dispatch(input: Vec<std::ffi::OsString>) -> Result<()> {
	let matches = Cli::command().get_matches_from(input);
	let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
	edd_pg_session::set_default_application_name(cli.command.component());
	let guard = cli.guard()?;
	ensure!(
		!cli.command.needs_spool() || spool::exists(&cli.root)?,
		"there is no EDDN spool in {}; run `eddington galaxy init` for this root first",
		cli.root.display()
	);

	let root = cli.root.as_path();
	let url = cli.database_url.as_deref();
	match cli.command {
		// Set up
		Command::Init => initialize(root),
		Command::Migrate { dashboard_login } => migrate(url, dashboard_login.as_deref()).await,
		Command::ConfigureScope { .. } => collect_whole_galaxy(root),
		Command::ConfigureBudget(args) => {
			configure_budget::run(args, cli.disk_reserve_bytes, &guard)
		}
		Command::FullSync { fill_gaps } => {
			Box::pin(full_sync::run(guard, cli.database_url, fill_gaps)).await
		}
		Command::Handoff {
			verified_batches,
			once,
			fill_gaps,
		} => {
			Box::pin(full_sync::handoff(
				guard,
				cli.database_url,
				verified_batches,
				once,
				fill_gaps,
			))
			.await
		}

		// Keep the galaxy current
		Command::Maintain(args) => maintain::run(args, cli.root, cli.database_url, guard).await,
		Command::ImportHold(command) => import_hold::run(root, command),
		Command::Listen(args) => {
			let config_file = cli.config.as_deref();
			listen::run(
				args,
				&matches,
				cli.root,
				cli.database_url,
				config_file,
				cli.no_config,
			)
			.await
		}
		Command::Worker(args) => worker::run(&args, root, url, &guard).await,
		Command::Replay(options) => replay_messages(root, url, &options, &guard).await,
		Command::RetryRejected { max_record_bytes } => {
			retry_rejected(root, url, max_record_bytes, &guard).await
		}
		Command::Cleanup(args) => cleanup::run(&args, root),

		// Single files
		Command::Inspect(args) => inspect::run(args).await,
		Command::Download {
			manifest,
			reserve_bytes,
		} => download_file(root, &manifest, reserve_bytes).await,
		Command::Adopt { manifest, input } => adopt_file(cli.root, &manifest, input).await,
		Command::Verify { manifest } => verify_file(cli.root, &manifest).await,
		Command::Import {
			manifest,
			max_record_bytes,
		} => import_file(root, url, &manifest, max_record_bytes, &guard).await,
		Command::SizeSample(args) => size_sample::run(&args),

		// Lists of files
		Command::Reconcile(args) => reconcile::run(&args, root, url, &guard).await,
		Command::DiscoverArchives(args) => discover_archives::run(&args).await,
		Command::CatchUp(args) => catch_up::run(&args, root, url, &guard).await,
		Command::FillGaps(args) => fill_gaps::run(&args, url, &guard).await,

		// Reports and the dashboard
		Command::Status(args) => status::run(&args, root, url).await,
		Command::Preflight(args) => preflight::run(&args, root, url).await,
		Command::StorageReport => report_storage(root, url).await,
		Command::ExplorerTiles(args) => explorer_tiles::run(&args, root, url, &guard).await,
		Command::ImportProgress(ImportProgressCommand::Prune {
			samples,
			limit,
			apply,
		}) => prune_import_progress(url, samples, limit, apply).await,
		Command::Performance(PerformanceCommand::Report(options)) => {
			report_performance(url, &options).await
		}
		Command::Performance(PerformanceCommand::Collect { window_seconds }) => {
			collect_performance(url, Duration::from_secs(window_seconds)).await
		}
	}
}

fn initialize(root: &Path) -> Result<()> {
	init(root)?;
	println!("Initialized {}", root.display());
	Ok(())
}

/// Brings the schemas up to date. `dashboard_login` may then also serve the dashboard.
async fn migrate(database_url: Option<&str>, dashboard_login: Option<&str>) -> Result<()> {
	let mut db = database::connect(database_url).await?;
	schema::migrate(&mut db).await?;
	if let Some(login) = dashboard_login {
		edd_galaxy::grant_dashboard(&mut db, login).await?;
	}
	Ok(())
}

fn collect_whole_galaxy(root: &Path) -> Result<()> {
	let scope = configure_scope(root)?;
	println!("{}", json!({"scope":scope,"scope_hash":scope.intake()}));
	Ok(())
}

async fn replay_messages(
	root: &Path,
	database_url: Option<&str>,
	options: &replay::Options,
	guard: &ResourceGuard,
) -> Result<()> {
	let shutdown = import_signals()?;
	let summary = Box::pin(replay::run(root, database_url, options, guard, shutdown)).await?;
	// It says where to go on, so an interrupted run prints it too.
	println!("{}", summary.report());
	if summary.interrupted {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}

async fn download_file(root: &Path, manifest: &Path, reserve_bytes: u64) -> Result<()> {
	let artifact = load(manifest)?;
	let path = download::fetch(root, &artifact, reserve_bytes, false, import_signals()?).await?;
	println!("{}", path.display());
	Ok(())
}

async fn adopt_file(root: PathBuf, manifest: &Path, input: PathBuf) -> Result<()> {
	let artifact: Artifact = load(manifest)?;
	let path = interruptible_blocking(import_signals()?, move |stop| {
		download::adopt_with_check(&root, &artifact, &input, || check_import_interrupt(stop))
	})
	.await?;
	println!("{}", path.display());
	Ok(())
}

/// Reads the whole file again, even if an earlier check of it is on record.
async fn verify_file(root: PathBuf, manifest: &Path) -> Result<()> {
	let artifact: Artifact = load(manifest)?;
	let id = artifact.id();
	interruptible_blocking(import_signals()?, move |stop| {
		download::verified_with_check(&root, &artifact, true, || check_import_interrupt(stop))
	})
	.await?;
	println!("Verified {id}");
	Ok(())
}

async fn import_file(
	root: &Path,
	database_url: Option<&str>,
	manifest: &Path,
	max_record_bytes: usize,
	guard: &ResourceGuard,
) -> Result<()> {
	let artifact = load(manifest)?;
	import::run(root, database_url, &artifact, max_record_bytes, guard).await?;
	Ok(())
}

async fn report_storage(root: &Path, database_url: Option<&str>) -> Result<()> {
	let scope = scope::Scope::load_optional(root)?;
	let mut report = budget::report(root, database_url).await?;
	report["scoped"] = json!(scope.is_some());
	println!("{report}");
	Ok(())
}

async fn prune_import_progress(
	database_url: Option<&str>,
	samples: i32,
	limit: i64,
	apply: bool,
) -> Result<()> {
	let mut db = database::connect(database_url).await?;
	let report = import_progress::prune(&mut db, samples, limit, apply).await?;
	println!("{report}");
	Ok(())
}

async fn report_performance(
	database_url: Option<&str>,
	options: &performance::report::Options,
) -> Result<()> {
	let mut db = database::connect(database_url).await?;
	performance::report::run(&mut db, options).await
}

/// Measures for the time of `window`. A signal ends it without a result.
async fn collect_performance(database_url: Option<&str>, window: Duration) -> Result<()> {
	let summary = tokio::select! {
		signal = import_signals()? => {
			signal?;
			return Err(ImportInterrupted.into());
		}
		summary = performance::collect(database_url, window) => summary?,
	};
	println!("{summary}");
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
	fn only_loading_the_whole_galaxy_keeps_more_of_the_disk_free() -> Result<()> {
		let reserve = |arguments: &[&str]| -> Result<u64> {
			let cli = Cli::try_parse_from([&["sync"], arguments].concat())?;
			Ok(cli.guard()?.reserve)
		};
		let handoff = ["handoff", "--verified-batches", "1"];
		assert_eq!(reserve(&["full-sync"])?, 53_687_091_200);
		assert_eq!(reserve(&handoff)?, 53_687_091_200);
		assert_eq!(reserve(&["maintain"])?, 10_737_418_240);
		assert_eq!(reserve(&["worker"])?, 10_737_418_240);
		let given = ["--disk-reserve-bytes", "7"];
		assert_eq!(reserve(&[&given[..], &handoff].concat())?, 7);
		assert_eq!(reserve(&[&given[..], &["maintain"]].concat())?, 7);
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
