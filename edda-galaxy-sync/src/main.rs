mod budget;
mod checkpoint;
mod chunks;
mod coverage;
mod db_retry;
mod download;
mod gaps;
mod parser;
#[cfg(test)]
mod parser_tests;
mod reporting;
mod retirement;
mod scope;
mod shard_queue;
mod spansh;
mod spansh_chain;
mod status;
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, parser::ValueSource};
use download::Artifact;
use edda_eddn::{spool, storage};
use edda_galaxy::storage_limit::{self, CONFIG_FILE, DiskFloor, StorageLimit, check_space};
use edda_galaxy::write_timing::{Phase, observe, observe_blocking, record, tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spansh_chain::MonthMode;
use sqlx::Connection;
use std::{
	cell::{Cell, RefCell},
	fs::{self, File},
	io::{BufReader, Read},
	path::{Path, PathBuf},
	sync::Arc,
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};
use storage::{atomic, load, lock};

mod backfill;
mod write_timing;
#[derive(Parser)]
#[command(about = "Durable EDDN capture and independent complete-galaxy projection")]
struct Cli {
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
	disk_reserve_bytes: Option<u64>,
	#[arg(long)]
	database_volume: Option<PathBuf>,
	/// Import telemetry volume measured on this host.
	#[arg(long, env = "EDDA_GALAXY_DATABASE_VOLUME_PATH")]
	database_volume_path: Option<PathBuf>,
	/// Detail heatmap center X, center Z and half extent in light years.
	#[arg(long, num_args = 3, allow_hyphen_values = true)]
	coverage_detail: Option<Vec<f64>>,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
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
	/// Aggregate the retained galaxy store and publish one coverage snapshot.
	CoverageSnapshot {
		#[arg(long, default_value_t = 3600)]
		statement_timeout_seconds: u64,
	},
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
	},
	Worker {
		#[arg(long)]
		once: bool,
		#[arg(long)]
		replay_from: Option<u64>,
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
	Cleanup {
		/// Minimum queue file age; cleanup never deletes newer acknowledged records.
		#[arg(long, default_value_t = 86400)]
		older_than_seconds: u64,
		#[arg(long)]
		apply: bool,
		#[arg(long, default_value_t = 1000)]
		limit: usize,
	},
	Purge {
		#[arg(long)]
		before: String,
		#[arg(long, default_value_t = 1000)]
		limit: i64,
		#[arg(long)]
		apply: bool,
	},
	/// Repack shadowed baseline members and retire unreferenced chunks.
	CompactBaseline {
		#[arg(long, default_value_t = 2)]
		limit: i64,
		#[arg(long)]
		apply: bool,
	},
}
#[derive(Clone, Copy, clap::ValueEnum)]
enum Bootstrap {
	Month,
}

#[derive(Clone, Copy)]
struct MaintenancePolicy {
	allow_full: bool,
	retain_completed_per_tier: usize,
	month_mode: MonthMode,
	loopback: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Progress {
	#[serde(default)]
	scope_hash: String,
	#[serde(default)]
	selected: u64,
	#[serde(default)]
	deferred: u64,
	#[serde(default)]
	outside: u64,
	#[serde(default)]
	skipped_future_patches: u64,
	#[serde(default)]
	observed_data_cutoff: Option<chrono::DateTime<chrono::Utc>>,
	#[serde(default)]
	observation_scan_start: Option<u64>,
	#[serde(default)]
	month_observations: Option<spansh_chain::MonthObservations>,
	#[serde(default)]
	dropped_older_fields: u64,
	ordinal: u64,
	complete: bool,
}
impl Progress {
	fn load(path: &Path, scope_hash: &str) -> Result<Self> {
		let mut progress: Self = if path.try_exists()? {
			load(path)?
		} else {
			Self::default()
		};
		if progress.scope_hash.is_empty() && progress.ordinal == 0 {
			progress.scope_hash = scope_hash.into();
		}
		ensure!(
			progress.scope_hash == scope_hash,
			"scope changed; checkpoint cannot resume"
		);
		Ok(progress)
	}
}
fn configure_scope(root: &Path, scope: scope::Scope) -> Result<scope::Scope> {
	scope.validate()?;
	let _guard = lock(root, "scope.lock")?;
	if let Some(stored) = scope::Scope::load_optional(root)? {
		ensure!(
			stored == scope,
			"scope is immutable; use a new root for a different scope"
		);
		return Ok(stored);
	}
	atomic(&root.join("scope.json"), &scope)?;
	Ok(scope)
}
fn init(root: &Path) -> Result<()> {
	fs::create_dir_all(root)?;
	spool::initialize(root)?;
	fs::create_dir_all(root.join("artifacts"))?;
	fs::create_dir_all(root.join("quarantine"))?;
	fs::create_dir_all(root.join("imports"))?;
	fs::create_dir_all(root.join("quarantine"))?;
	fs::create_dir_all(root.join("rejected"))?;
	Ok(())
}
async fn db(url: Option<&str>) -> Result<sqlx::PgConnection> {
	sqlx::PgConnection::connect(url.context("--database-url or DATABASE_URL required")?)
		.await
		.map_err(Into::into)
}
async fn guarded_listen(url: Option<String>, config: edda_eddn::Config) -> Result<()> {
	let mut signals = edda_eddn::ShutdownSignals::new()?;
	let root = config.spool_root.clone();
	let measured = budget::ledger_configured(&root)?;
	let limit = StorageLimit::load(&root)?;
	ensure!(
		!measured || url.is_some(),
		"bound ledger requires an explicit database for capture admission"
	);
	let needs_budget = limit.disk_floor.is_some()
		|| (url.is_some() && (measured || root.join(CONFIG_FILE).exists()));
	let open = {
		let (max, reserve) = (config.queue_bytes, config.reserve_bytes);
		move |lock: &spool::CaptureLock| spool::Queue::open_locked(lock, max, reserve)
	};
	edda_eddn::Listener::new(config)?
		.with_admission(move |admit| async move {
			let reader = async {
				let _ = admit.send(());
				std::future::pending().await
			};
			if needs_budget {
				budgeted_capture(&root, url.as_deref(), Duration::from_secs(30), reader).await
			} else {
				reader.await
			}
		})
		.run(open, async move || signals.recv().await)
		.await
}
async fn budgeted_capture(
	root: &Path,
	url: Option<&str>,
	interval: Duration,
	reader: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
	let initial = budget::background_check(root, url).await?;
	let measured_mode = budget::ledger_configured(root)?;
	let monitor = async {
		let mut delay = budget::next_delay(&initial, interval);
		let mut expires = initial["ledger_remaining_ms"]
			.as_u64()
			.map(|ms| tokio::time::Instant::now() + Duration::from_millis(ms));
		loop {
			tokio::time::sleep(delay).await;
			ensure!(
				budget::ledger_configured(root)? == measured_mode,
				"capture budget mode changed; explicit operator restart required"
			);
			match budget::refresh_before_expiry(expires, budget::background_check(root, url)).await
			{
				Ok(r) => {
					ensure!(
						r["mode"] == initial["mode"] && r["budget_mode"] == initial["budget_mode"],
						"capture budget mode changed during admission; operator restart required"
					);
					delay = budget::next_delay(&r, interval);
					expires = r["ledger_remaining_ms"]
						.as_u64()
						.map(|ms| tokio::time::Instant::now() + Duration::from_millis(ms));
					eprintln!("capture budget: {r}");
				}
				Err(e) => {
					return Err(e).context("combined budget");
				}
			}
		}
	};
	// The caller owns the capture lifecycle after admission.
	tokio::select! { r = reader => r, r = monitor => r }
}
async fn worker(
	root: &Path,
	url: Option<&str>,
	once: bool,
	replay: Option<u64>,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit = StorageLimit::load(root)?;
	guard.check(&limit)?;
	let scope = scope::Scope::load(root).context("configure-scope required before projection")?;
	let _guard = lock(root, "worker.lock")?;
	let queue = spool::Reader::open(root)?;
	let mut connection = db(url).await?;
	let mut budget = budget::Monitor::load(root)?;
	budget.check(&mut connection).await?;
	let mut ack = storage::ack(root)?;
	if let Some(n) = replay {
		ensure!(n > 0, "replay starts at sequence 1");
		ensure!(
			queue.contains(n)?,
			"replay start unavailable (possibly cleaned)"
		);
		ack = n - 1;
		atomic(&root.join("ack.json"), &ack)?;
	}
	let mut checkpoint = checkpoint::Worker::new(root, scope.id(), ack);
	let interrupted = tokio::signal::ctrl_c();
	tokio::pin!(interrupted);
	loop {
		guard.check(&limit)?;
		let through = queue.latest()?.max(ack);
		while ack < through {
			tokio::select! {
				biased;
				_ = &mut interrupted => {
					checkpoint.flush()?;
					ensure!(!once, "finite replay interrupted before its watermark; durable checkpoint retained");
					return Ok(());
				},
				() = std::future::ready(()) => {}
			}
			checkpoint.flush_if_due()?;
			let n = ack.checked_add(1).context("queue sequence overflow")?;
			let raw = queue.raw(n)?;
			guard.check(&limit)?;
			budget.check(&mut connection).await?;
			let start = Instant::now();
			let parsed = serde_json::from_slice::<Value>(&raw);
			record(Phase::Decode, start, &parsed, |_| 0);
			let schema = parsed.as_ref().ok().map(|v| v["$schemaRef"].clone());
			let outcome = match parsed {
				Ok(v) => scope::ingest(&mut connection, &scope, &v, "eddn-live").await,
				Err(e) => Err(e.into()),
			};
			let report = match outcome {
				Ok(r) => json!({"sequence":n,"schema":schema,"report":r}),
				Err(e) => {
					if e.downcast_ref::<sqlx::Error>().is_some() {
						return Err(e);
					}
					let report = json!({"sequence":n,"classification":"rejected","error":format!("{e:#}"),"schema":schema});
					queue.quarantine(root, n, &raw, &report)?;
					report
				}
			};
			println!("{}", serde_json::to_string(&report)?);
			// Commits/quarantine precede publication. A crash replays at most the
			// unpublished batch through canonical deduplication; raw capture is
			// unchanged. No ACK can cover an unprocessed or failed record.
			checkpoint.completed(n, report)?;
			ack = n;
		}
		tick();
		checkpoint.flush()?;
		if once {
			break;
		}
		tokio::select! { _=&mut interrupted=>break, ()=tokio::time::sleep(Duration::from_secs(1))=>{} }
	}
	Ok(())
}

async fn import(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
) -> Result<bool> {
	import_with_shutdown(
		root,
		url,
		a,
		bound,
		guard,
		ImportMode::Local {
			month_mode: MonthMode::Normal,
		},
		import_signals()?,
	)
	.await
	.map(|(interrupted, _)| interrupted)
}

#[cfg(unix)]
fn import_signals() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
	use tokio::signal::unix::{SignalKind, signal};
	let mut interrupt = signal(SignalKind::interrupt())?;
	let mut terminate = signal(SignalKind::terminate())?;
	Ok(async move {
		tokio::select! {
			_ = interrupt.recv() => {}
			_ = terminate.recv() => {}
		}
		Ok(())
	})
}

#[cfg(not(unix))]
fn import_signals() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
	Ok(tokio::signal::ctrl_c())
}

async fn import_with_shutdown(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
	mode: ImportMode<'_>,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(bool, ArchiveImport)> {
	let stop = Arc::new(AtomicBool::new(false));
	// Boxed so callers' futures stay small (clippy::large_futures).
	let work = Box::pin(import_verified(
		root,
		url,
		a,
		bound,
		guard,
		mode,
		Arc::clone(&stop),
	));
	finish_import(work, &stop, shutdown).await
}

async fn finish_import<T>(
	work: impl Future<Output = Result<T>>,
	stop: &AtomicBool,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(bool, T)> {
	finish_work(work, stop, shutdown, "Import").await
}

async fn interruptible_blocking<T: Send + 'static>(
	shutdown: impl Future<Output = std::io::Result<()>>,
	task: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
) -> Result<T> {
	let stop = Arc::new(AtomicBool::new(false));
	let worker_stop = Arc::clone(&stop);
	let work = async { tokio::task::spawn_blocking(move || task(&worker_stop)).await? };
	let (stopped, value) = finish_work(work, &stop, shutdown, "Artifact operation").await?;
	if stopped {
		return Err(ImportInterrupted.into());
	}
	Ok(value)
}

async fn finish_work<T>(
	work: impl Future<Output = Result<T>>,
	stop: &AtomicBool,
	shutdown: impl Future<Output = std::io::Result<()>>,
	operation: &str,
) -> Result<(bool, T)> {
	const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(30);
	tokio::pin!(work);
	tokio::select! {
		biased;
		signal = shutdown => {
			signal?;
			stop.store(true, Ordering::Relaxed);
			eprintln!("{operation} shutdown requested; waiting for active work");
			if let Ok(result) = tokio::time::timeout(SHUTDOWN_DEADLINE, work).await {
				result.map(|outcome| (true, outcome))
			} else {
				eprintln!("{operation} shutdown timed out after 30 seconds; resume from the last published checkpoint");
				// Dropping the runtime would wait for the blocking worker.
				std::process::exit(124);
			}
		}
		result = &mut work => result.map(|outcome| (false, outcome)),
	}
}

enum ImportMode<'a> {
	Local { month_mode: MonthMode },
	Gap { artifact_root: &'a Path },
}

#[derive(Default)]
struct ArchiveImport {
	duplicates: u64,
	deferred: u64,
}

// Gap imports rely on the database receipt and replay at most the unreceipted
// daily file. A checkpoint in a sync root is not evidence about another database.
#[expect(
	clippy::too_many_lines,
	reason = "the same import lock spans parser checkpoints and coverage publication"
)]
async fn import_verified(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
	mode: ImportMode<'_>,
	stop: Arc<AtomicBool>,
) -> Result<ArchiveImport> {
	let local_checkpoint = matches!(mode, ImportMode::Local { .. });
	let month_mode = match mode {
		ImportMode::Local { month_mode } => month_mode,
		ImportMode::Gap { .. } => MonthMode::Normal,
	};
	let limit = StorageLimit::load(root)?;
	guard.check(&limit)?;
	a.validate(true)?;
	ensure!(
		matches!(
			a.kind.as_str(),
			"full" | "day" | "week" | "month" | "archive"
		),
		"unsupported artifact kind"
	);
	let _guard = lock(root, "import.lock")?;
	let scope = scope::Scope::load(root).context("configure-scope required before import")?;
	let scope_hash = scope.id();
	if matches!(month_mode, MonthMode::Rebootstrap) {
		let state = spansh_chain::State::load(root, &scope_hash)?;
		if !state
			.generations
			.iter()
			.any(|generation| generation.complete && generation.artifact == a.id())
		{
			spansh_chain::select(
				std::slice::from_ref(a),
				&state.generations,
				false,
				month_mode,
			)?;
		}
	}
	let artifact_root = match mode {
		ImportMode::Local { .. } => root,
		ImportMode::Gap { artifact_root } => artifact_root,
	}
	.to_path_buf();
	let candidate = a.clone();
	let hash_stop = Arc::clone(&stop);
	let artifact = tokio::task::spawn_blocking(move || {
		download::verified_with_check(&artifact_root, &candidate, false, || {
			check_import_interrupt(&hash_stop)
		})
	})
	.await??;
	check_import_interrupt(&stop)?;
	let progress_path = root
		.join("imports")
		.join(format!("{}-{scope_hash}.json", a.id()));
	let mut progress = if local_checkpoint {
		Progress::load(&progress_path, &scope_hash)?
	} else {
		Progress {
			scope_hash: scope_hash.clone(),
			..Progress::default()
		}
	};
	if progress.complete {
		if a.kind == "archive" && archive_commodity(a)? && progress.deferred > 0 {
			// Journals may now locate systems that were unknown on an earlier pass.
			progress = Progress {
				scope_hash,
				..Progress::default()
			};
		} else {
			if a.kind != "archive" {
				spansh_chain::record(root, a, &progress, month_mode)?;
			}
			return Ok(ArchiveImport::default());
		}
	}
	budget::ensure_import(root, a)?;
	let mut connection = db(url).await?;
	let mut budget = budget::Monitor::load(root)?;
	budget.check(&mut connection).await?;
	if a.kind != "archive" {
		spansh_chain::record(root, a, &progress, month_mode)?;
	}
	let handle = tokio::runtime::Handle::current();
	let coverage_source = a.clone();
	let identity = a.id();
	let kind = a.kind.clone();
	let encoding = a.encoding.clone();
	let guard = guard.clone();
	let detail = coverage::detail(
		&serde_json::to_value(&scope)?,
		guard.reporting.coverage_detail,
	)?;
	let mut reporting = reporting::Import::open(
		root,
		url,
		guard.reporting.clone(),
		identity.clone(),
		a.bytes,
		detail,
		&progress,
	)
	.await;
	check_import_interrupt(&stop)?;
	let (observer, publisher) = write_timing::start(root, url, "import");
	let (observer, spansh_setup) = if kind == "archive" {
		(observer, None)
	} else {
		let preparation = spansh::Preparation::from_env()?;
		let pool = spansh::prefetch_pool(
			url.context("--database-url or DATABASE_URL required")?
				.parse()?,
			preparation,
		);
		let (writer, parser) = write_timing::share(observer);
		(writer, Some((parser, pool, preparation)))
	};

	let work = move || -> Result<ArchiveImport> {
		if let Some((observer, prefetch, preparation)) = spansh_setup {
			return spansh::Import {
				timing: spansh::Timing::default(),
				preparation,
				source: &artifact,
				encoding: &encoding,
				bound,
				scope: &scope,
				stop: &stop,
				artifact: &identity,
				coverage_artifact: Some((&coverage_source, month_mode)),
				checkpoint: spansh::CheckpointTarget::File(&progress_path),
				guard: &guard,
				limit: &limit,
			}
			.run(
				&handle,
				progress,
				(&mut connection, prefetch),
				&mut budget,
				&mut reporting,
				observer,
			)
			.map(|()| ArchiveImport::default());
		}
		let input_bytes = Cell::new(0);
		let mut artifact_reader = artifact.reader()?;
		let source = BufReader::new(CountedInput {
			reader: &mut artifact_reader,
			bytes: &input_bytes,
		});
		// Count and hash the same compressed bytes the decoder reads.
		let input = decode(source, &encoding)?;
		let mut reader = BufReader::new(InterruptibleInput { input, stop: &stop });
		let reporting = RefCell::new(&mut reporting);
		let mut durable = progress.clone();
		let mut durable_position = None;
		let mut publish = |p: &Progress| -> Result<()> {
			if local_checkpoint {
				timed_checkpoint(|| atomic(&progress_path, p))?;
			}
			durable = p.clone();
			durable_position = Some(input_bytes.get());
			handle.block_on(reporting.borrow_mut().publish(p, durable_position, false));
			Ok(())
		};
		let mut checkpoint = checkpoint::Cadence::new();
		let mut duplicates = 0;
		let result = parser::lines(&mut reader, bound, |n, v| {
			check_import_interrupt(&stop)?;
			if n <= progress.ordinal {
				return Ok(());
			}
			if checkpoint.due() {
				publish(&progress)?;
				checkpoint.published();
			}
			guard.check(&limit)?;
			handle.block_on(budget.check(&mut connection))?;
			match handle.block_on(scope::eddn_decision(&mut connection, &scope, &v))? {
				scope::Decision::Selected => {
					let report = handle.block_on(scope::write_eddn(
						&mut connection,
						&v,
						&format!("edgalaxydata:{identity}"),
					))?;
					duplicates += u64::from(report.duplicate);
					progress.skipped_future_patches += report.skipped_future_patches;
					progress.dropped_older_fields += report.dropped_older_fields;
					progress.selected += 1;
					if !report.ignored {
						reporting.borrow_mut().archive(&v);
					}
				}
				scope::Decision::Outside => progress.outside += 1,
				scope::Decision::Deferred => progress.deferred += 1,
			}
			progress.ordinal = n;
			checkpoint.completed();
			if checkpoint.due() {
				publish(&progress)?;
				checkpoint.published();
			}
			Ok(())
		});
		drop(reader);
		let outcome = ArchiveImport {
			duplicates,
			deferred: progress.deferred,
		};
		let result = result.and_then(|_| artifact_reader.finish(&stop));
		if result.is_ok() {
			progress.complete = true;
			publish(&progress)?;
			return Ok(outcome);
		}
		if result.as_ref().is_err_and(is_clean_import_stop) {
			if progress.ordinal > durable.ordinal {
				// The uncheckpointed prefix of archive observations already committed.
				if local_checkpoint {
					timed_checkpoint(|| atomic(&progress_path, &progress))?;
				}
				durable = progress;
				durable_position = Some(input_bytes.get());
			}
			handle.block_on(
				reporting
					.borrow_mut()
					.publish(&durable, durable_position, true),
			);
		}
		result.map(|()| outcome)
	};
	let result = tokio::task::spawn_blocking(move || observe_blocking(observer, work)).await;
	publisher.finish().await;
	result?
}
fn timed_checkpoint(write: impl FnOnce() -> Result<()>) -> Result<()> {
	let start = Instant::now();
	let result = write();
	record(Phase::Checkpoint, start, &result, |()| 0);
	result
}

#[tokio::main]
async fn main() -> Result<std::process::ExitCode> {
	match run().await {
		Ok(()) => Ok(std::process::ExitCode::SUCCESS),
		Err(error) if import_interrupted(&error) => {
			eprintln!("{error:#}");
			Ok(std::process::ExitCode::from(130))
		}
		Err(error) => Err(error),
	}
}

#[expect(
	clippy::too_many_lines,
	reason = "the command dispatch keeps each CLI arm with its startup and exit ordering"
)]
async fn run() -> Result<()> {
	let matches = Cli::command().get_matches();
	let c = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
	if let Command::Listen {
		endpoint,
		queue_bytes,
		reserve_bytes,
		max_record_bytes,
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
		ensure!(spool::exists(&config.spool_root), "run init first");
		return guarded_listen(c.database_url, config).await;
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
		use edda_galaxy_sync::split::{Input, split_with_check};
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
	if let Command::CoverageSnapshot {
		statement_timeout_seconds,
	} = c.command
	{
		let scope = c
			.root
			.join("scope.json")
			.try_exists()?
			.then(|| scope::Scope::load(&c.root))
			.transpose()?;
		let detail = coverage::detail(&serde_json::to_value(scope.as_ref())?, coverage_detail)?;
		let spansh = if let Some(scope) = scope
			&& spansh_chain::State::exists(&c.root)?
		{
			Some(spansh_chain::State::load(&c.root, &scope.id())?.status())
		} else {
			None
		};
		let id = reporting::rescan(
			&mut db(c.database_url.as_deref()).await?,
			detail,
			statement_timeout_seconds,
			spansh,
		)
		.await?;
		println!("{}", json!({"snapshot_id":id}));
		return Ok(());
	}
	let guard = ResourceGuard {
		root: c.root.clone(),
		database_volume: c.database_volume.clone(),
		reserve: c.disk_reserve_bytes.unwrap_or(10_737_418_240),
		reporting: report_config,
	};
	if matches!(c.command, Command::Init) {
		init(&c.root)?;
		println!("initialized {}", c.root.display());
		return Ok(());
	}
	ensure!(spool::exists(&c.root), "run init first");
	match c.command {
		Command::Init
		| Command::CoverageSnapshot { .. }
		| Command::Listen { .. }
		| Command::Split { .. } => {}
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
			ensure!(
				(3600..=604_800).contains(&interval_seconds),
				"interval must be 3600..604800 seconds"
			);
			let _guard = lock(&c.root, "maintain.lock")?;
			let shutdown = import_signals()?;
			tokio::pin!(shutdown);
			loop {
				let mut signaled = false;
				let mut retirements = Vec::new();
				let cycle = {
					let cycle_shutdown = async {
						let result = (&mut shutdown).await;
						signaled = true;
						result
					};
					tokio::pin!(cycle_shutdown);
					maintain_snapshot(
						&c.root,
						c.database_url.as_deref(),
						max_record_bytes,
						&guard,
						cycle_shutdown,
						&mut retirements,
						async |retirements| {
							prepare_snapshot(
								&c.root,
								[&full_url, &day_url, &week_url, &month_url],
								reserve_bytes,
								MaintenancePolicy {
									allow_full,
									month_mode: match (bootstrap, rebootstrap) {
										(_, Some(Bootstrap::Month)) => MonthMode::Rebootstrap,
										(Some(Bootstrap::Month), _) => MonthMode::Bootstrap,
										_ => MonthMode::Normal,
									},
									retain_completed_per_tier,
									loopback: allow_loopback_http,
								},
								retirements,
							)
							.await
						},
					)
					.await
				};
				if signaled && cycle.is_err() && !once && retirements.is_empty() {
					return cycle.map(|_| ());
				}
				let (mut state, stopped, error) = match cycle {
					Ok((state, stopped)) => (state, stopped, None),
					Err(error) => (maintenance_error(&c.root, &error)?, false, Some(error)),
				};
				state["retirements"] = serde_json::to_value(retirements)?;
				atomic(&c.root.join("maintenance.json"), &state)?;
				if (once || signaled)
					&& let Some(error) = error
				{
					return Err(error);
				}
				println!("{state}");
				if once || stopped {
					break;
				}
				tokio::select! {
					signal = &mut shutdown => { signal?; break; }
					() = tokio::time::sleep(Duration::from_secs(interval_seconds)) => {}
				}
			}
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
		Command::Migrate => edda_galaxy::migrate(&mut db(c.database_url.as_deref()).await?).await?,
		Command::Status {
			spansh_coverage: true,
		} => {
			let scope = scope::Scope::load(&c.root)?;
			println!("{}", maintenance_coverage_status(&c.root, &scope.id())?);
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
				let coverage = maintenance_coverage_status(&c.root, &scope.id())?;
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
				println!("{}", edda_galaxy::status(connection).await?);
				println!(
					"{}",
					json!({"backfill": edda_galaxy::backfill::progress(connection).await?})
				);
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
		Command::Worker { once, replay_from } => {
			let (observer, publisher) =
				write_timing::start(&c.root, c.database_url.as_deref(), "eddn");
			let result = observe(
				observer,
				worker(
					&c.root,
					c.database_url.as_deref(),
					once,
					replay_from,
					&guard,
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
			let state = spansh_chain::State::load(&c.root, &scope.id())?;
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
		} => {
			ensure!((1..=100_000).contains(&limit), "limit must be 1..100000");
			let _guard = lock(&c.root, "worker.lock")?;
			let ack = storage::ack(&c.root)?;
			let count = spool::Reader::open(&c.root)?.cleanup(
				&c.root,
				ack,
				older_than_seconds,
				limit,
				apply,
			)?;
			println!("{}", json!({"eligible_records":count,"applied":apply}));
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
		Command::CompactBaseline { limit, apply } => {
			guard.check(&StorageLimit::load(&c.root)?)?;
			let mut connection = db(c.database_url.as_deref()).await?;
			budget::Monitor::load(&c.root)?
				.check(&mut connection)
				.await?;
			println!(
				"{}",
				edda_galaxy::compact_baseline(&mut connection, limit, !apply).await?
			);
		}
	}
	Ok(())
}

async fn retry_rejected(
	root: &Path,
	url: Option<&str>,
	max: usize,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit = StorageLimit::load(root)?;
	ensure!(
		(1..=256 * 1024 * 1024).contains(&max),
		"invalid record bound"
	);
	let _guard = lock(root, "worker.lock")?;
	let mut connection = db(url).await?;
	for e in fs::read_dir(root.join("rejected"))? {
		let p = e?.path();
		if p.extension().is_none_or(|x| x != "zlib") || p.with_extension("projected.json").exists()
		{
			continue;
		}
		ensure!(p.metadata()?.len() <= max as u64, "compressed record bound");
		let v = match edda_eddn::decompress(&fs::read(&p)?, max) {
			Ok(v) => v,
			Err(e) => {
				eprintln!("still rejected {}: {e:#}", p.display());
				continue;
			}
		};
		guard.check(&limit)?;
		let scope = scope::Scope::load(root)?;
		let report = scope::ingest(&mut connection, &scope, &v, "eddn-recovered-wire").await?;
		atomic(
			&p.with_extension("projected.json"),
			&json!({"schema":v["$schemaRef"],"report":report}),
		)?;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use scope::Scope;

	#[test]
	fn configure_scope_requires_one_explicit_form() -> Result<()> {
		assert!(Cli::try_parse_from(["sync", "configure-scope"]).is_err());
		assert!(
			Cli::try_parse_from(["sync", "configure-scope", "--half-extent-ly", "300"]).is_err()
		);
		assert!(
			Cli::try_parse_from([
				"sync",
				"configure-scope",
				"--all",
				"--half-extent-ly",
				"300"
			])
			.is_err()
		);
		assert!(
			Cli::try_parse_from([
				"sync",
				"configure-scope",
				"--all",
				"--center-ly",
				"0",
				"0",
				"0"
			])
			.is_err()
		);
		Cli::try_parse_from(["sync", "configure-scope", "--all"])?;
		Cli::try_parse_from(["sync", "configure-scope", "--center-ly", "-1", "0", "1"])?;

		let boxed = Scope::Box {
			center_ly: [-1., 0., 1.],
			half_extent_ly: 500.,
		};
		let all = Scope::All { all: true };
		for (initial, different) in [(boxed.clone(), all.clone()), (all, boxed)] {
			let root = tempfile::tempdir()?;
			assert!(Scope::load_optional(root.path())?.is_none());
			assert_eq!(configure_scope(root.path(), initial.clone())?, initial);
			assert!(configure_scope(root.path(), different).is_err());
			assert_eq!(configure_scope(root.path(), initial.clone())?, initial);
			assert_eq!(Scope::load(root.path())?, initial);
		}
		Ok(())
	}

	#[test]
	fn checkpoints_refuse_cross_scope_resume() -> Result<()> {
		let root = tempfile::tempdir()?;
		let boxed = Scope::Box {
			center_ly: [0.; 3],
			half_extent_ly: 500.,
		}
		.id();
		let all = Scope::All { all: true }.id();
		for (saved, other) in [(&boxed, &all), (&all, &boxed)] {
			let path = root.path().join(format!("artifact-{saved}.json"));
			let other_path = root.path().join(format!("artifact-{other}.json"));
			let progress = Progress {
				scope_hash: saved.clone(),
				ordinal: 42,
				..Progress::default()
			};
			atomic(&path, &progress)?;
			assert_eq!(Progress::load(&path, saved)?.ordinal, 42);
			assert_eq!(Progress::load(&other_path, other)?.ordinal, 0);
			assert_eq!(
				Progress::load(&path, other).err().unwrap().to_string(),
				"scope changed; checkpoint cannot resume"
			);
			fs::remove_file(path)?;
		}
		Ok(())
	}
}

const BOOTSTRAP_PIN: &str = "spansh-bootstrap.json";
const REBOOTSTRAP_PIN: &str = "spansh-rebootstrap.json";

impl MonthMode {
	fn pin_file(self) -> Option<&'static str> {
		match self {
			Self::Normal => None,
			Self::Bootstrap => Some(BOOTSTRAP_PIN),
			Self::Rebootstrap => Some(REBOOTSTRAP_PIN),
		}
	}
}

fn load_month_pin(root: &Path) -> Result<Option<(MonthMode, Artifact)>> {
	for (mode, file) in [
		(MonthMode::Rebootstrap, REBOOTSTRAP_PIN),
		(MonthMode::Bootstrap, BOOTSTRAP_PIN),
	] {
		match load(&root.join(file)) {
			Ok(Some(artifact)) => return Ok(Some((mode, artifact))),
			Ok(None) => {}
			Err(error)
				if error
					.downcast_ref::<std::io::Error>()
					.is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
			Err(error) => return Err(error),
		}
	}
	Ok(None)
}

fn maintenance_coverage_status(root: &Path, scope_hash: &str) -> Result<Value> {
	let mut status = spansh_chain::State::load(root, scope_hash)?.local_status(root)?;
	if let Some((mode, artifact)) = load_month_pin(root)? {
		status["month_pin"] = json!({
			"artifact": artifact.id(),
			"manifest": artifact,
			"reason": if matches!(mode, MonthMode::Bootstrap) {
				"month bootstrap"
			} else {
				"month re-bootstrap"
			},
		});
	}
	Ok(status)
}

fn maintenance_error(root: &Path, error: &anyhow::Error) -> Result<Value> {
	let broken = if let Some(broken) = error.downcast_ref::<spansh_chain::BrokenChain>() {
		serde_json::to_value(broken)?
	} else {
		// Keep the last detected break visible across unrelated cycle errors.
		load::<Value>(&root.join("maintenance.json"))
			.map_or(Value::Null, |previous| previous["broken_chain"].clone())
	};
	Ok(
		json!({"at":chrono::Utc::now(),"error":format!("{error:#}"),"broken_chain":broken,
		"coverage":"partial; cycle failed, previous coverage retained"}),
	)
}

enum MaintenanceSnapshot {
	Ready {
		artifact: Artifact,
		policy: MaintenancePolicy,
		reserve: u64,
	},
	Current(Value),
}

async fn maintain_snapshot(
	root: &Path,
	url: Option<&str>,
	bound: usize,
	guard: &ResourceGuard,
	mut shutdown: impl Future<Output = std::io::Result<()>> + Unpin,
	retirements: &mut Vec<retirement::Retirement>,
	prepare: impl AsyncFnOnce(&mut Vec<retirement::Retirement>) -> Result<MaintenanceSnapshot>,
) -> Result<(Value, bool)> {
	let _guard = lock(root, "reconcile.lock")?;
	let prepared = tokio::select! {
		biased;
		signal = &mut shutdown => {
			signal?;
			return Err(ImportInterrupted.into());
		}
		result = prepare(retirements) => result?,
	};
	let (a, policy, reserve) = match prepared {
		MaintenanceSnapshot::Ready {
			artifact,
			policy,
			reserve,
		} => (artifact, policy, reserve),
		MaintenanceSnapshot::Current(state) => return Ok((state, false)),
	};
	let month_mode = policy.month_mode;
	// Fetch here, not in prepare, so a signal during verification reaches the
	// hash worker instead of waiting for the hash to finish.
	let pinned = |error: anyhow::Error| match month_mode.pin_file() {
		// Interrupts and resource stops keep their text for callers that match on it.
		Some(file) if !is_clean_import_stop(&error) => error.context(format!(
			"pinned month artifact {} from {file} did not import; the pin stays until it \
			 completes. If its local bytes are missing or corrupt, restore them or clear the \
			 pin as described under periodic Spansh maintenance in docs/GALAXY-SYNC.md",
			a.id()
		)),
		_ => error,
	};
	let resumed = month_mode.pin_file().is_some() && load_month_pin(root)?.is_some();
	let fetched = download::fetch(root, &a, reserve, policy.loopback, &mut shutdown).await;
	if resumed {
		fetched.map_err(pinned)?;
	} else if let Some(file) = month_mode.pin_file() {
		fetched?;
		// Pin only a verified download. A JSON `null` pin is an operator clear.
		atomic(&root.join(file), &a)?;
		eprintln!("Pinned month artifact {}", a.id());
	} else {
		fetched?;
	}
	let (stopped, _) = import_with_shutdown(
		root,
		url,
		&a,
		bound,
		guard,
		ImportMode::Local { month_mode },
		shutdown,
	)
	.await
	.map_err(pinned)?;
	let scope = scope::Scope::load(root)?;
	if let Some(file) = month_mode.pin_file() {
		// Successful import has durably published both checkpoint and chain entry.
		fs::remove_file(root.join(file))?;
		storage::sync_dir(root)?;
	}
	retirement::prune(
		root,
		&scope.id(),
		policy.retain_completed_per_tier,
		&[],
		retirements,
	)?;
	let state = spansh_chain::State::load(root, &scope.id())?;
	Ok((
		json!({"at":chrono::Utc::now(),"artifact":a.id(),"kind":a.kind,
		"data_cutoff":state.generation(&a).and_then(spansh_chain::Generation::covered_end),
		"generation":state.generation(&a).map(spansh_chain::Generation::bounds),
		"rebootstrapped": matches!(month_mode, MonthMode::Rebootstrap),
		"spansh_coverage":state.status()}),
		stopped,
	))
}

fn legacy_month_bootstrap(
	root: &Path,
	scope: &str,
	state: &spansh_chain::State,
	loopback: bool,
) -> Option<Artifact> {
	let artifacts = root.join("artifacts");
	state
		.generations
		.iter()
		.filter(|g| g.kind == "month" && !g.complete)
		.filter_map(|g| {
			let id = &g.artifact;
			if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
				return None;
			}
			let path = root.join("imports").join(format!("{id}-{scope}.json"));
			let progress = Progress::load(&path, scope).ok()?;
			let manifest: Artifact = load(&artifacts.join(format!("{id}.manifest.json"))).ok()?;
			let source = artifacts
				.join(format!("{id}.artifact"))
				.symlink_metadata()
				.ok()?;
			(progress.ordinal > 0
				&& manifest.kind == "month"
				&& manifest.id() == *id
				&& manifest.validate(loopback).is_ok()
				&& source.is_file()
				&& source.len() == manifest.bytes
				&& artifacts.join(format!("{id}.complete.json")).is_file())
			.then_some((progress.ordinal, g.cutoff, id, manifest))
		})
		.max_by_key(|&(ordinal, cutoff, id, _)| (ordinal, cutoff, id))
		.map(|(_, _, _, manifest)| manifest)
}

async fn prepare_snapshot(
	root: &Path,
	urls: [&str; 4],
	reserve: u64,
	mut policy: MaintenancePolicy,
	retirements: &mut Vec<retirement::Retirement>,
) -> Result<MaintenanceSnapshot> {
	let scope = scope::Scope::load(root)?;
	let scope_hash = scope.id();
	let state = spansh_chain::State::load(root, &scope_hash)?;
	if let Some((mode, artifact)) = load_month_pin(root)? {
		match mode {
			MonthMode::Rebootstrap => ensure!(
				matches!(policy.month_mode, MonthMode::Rebootstrap),
				"month re-bootstrap is pending; resume with maintain --rebootstrap month --once"
			),
			MonthMode::Bootstrap => ensure!(
				!matches!(policy.month_mode, MonthMode::Rebootstrap),
				"month bootstrap is pending; resume with maintain --bootstrap month"
			),
			MonthMode::Normal => unreachable!("normal maintenance does not pin a month"),
		}
		policy.month_mode = mode;
		eprintln!("Resuming pinned month artifact {}", artifact.id());
		return Ok(MaintenanceSnapshot::Ready {
			artifact,
			policy,
			reserve,
		});
	}
	let needs_bootstrap = matches!(policy.month_mode, MonthMode::Bootstrap)
		&& spansh_chain::Chain::from_generations(&state.generations)
			.covered_until
			.is_none();
	if needs_bootstrap
		&& !root.join(BOOTSTRAP_PIN).try_exists()?
		&& let Some(artifact) = legacy_month_bootstrap(root, &scope_hash, &state, policy.loopback)
	{
		atomic(&root.join(BOOTSTRAP_PIN), &artifact)?;
		eprintln!("Pinned existing month bootstrap artifact {}", artifact.id());
		return Ok(MaintenanceSnapshot::Ready {
			artifact,
			policy,
			reserve,
		});
	}
	let mut list = Vec::new();
	for (url, kind) in urls.into_iter().zip(["full", "day", "week", "month"]) {
		if kind == "full" && !policy.allow_full {
			continue;
		}
		let a = download::discover_with_loopback(
			Artifact {
				url: url.into(),
				kind: kind.into(),
				encoding: "gzip".into(),
				bytes: 1,
				etag: r#""probe""#.into(),
				sha256: None,
				coverage_start: chrono::DateTime::UNIX_EPOCH,
				coverage_end: chrono::Utc::now(),
			},
			policy.loopback,
		)
		.await?;
		atomic(
			&root
				.join("artifacts")
				.join(format!("{}.discovered.json", a.id())),
			&a,
		)?;
		list.push(a);
	}
	let selected = spansh_chain::select(
		&list,
		&state.generations,
		policy.allow_full,
		policy.month_mode,
	);
	retirement::prune(
		root,
		&scope_hash,
		policy.retain_completed_per_tier,
		&list,
		retirements,
	)?;
	let Some(a) = selected? else {
		return Ok(MaintenanceSnapshot::Current(
			json!({"at":chrono::Utc::now(),"result":"no newer snapshot","spansh_coverage":state.status()}),
		));
	};
	if matches!(policy.month_mode, MonthMode::Bootstrap) && (!needs_bootstrap || a.kind != "month")
	{
		policy.month_mode = MonthMode::Normal;
	}
	Ok(MaintenanceSnapshot::Ready {
		artifact: a.clone(),
		policy,
		reserve,
	})
}

#[cfg(test)]
#[tokio::test]
async fn legacy_bootstrap_pins_furthest_checkpoint_and_retires_superseded_dump() -> Result<()> {
	let fixture = tempfile::tempdir()?;
	let root = fixture.path();
	init(root)?;
	let scope = configure_scope(root, scope::Scope::All { all: true })?.id();
	let input = root.join("source.gz");
	fs::write(&input, b"fixture")?;
	let older = Artifact {
		url: "https://example.invalid/month".into(),
		kind: "month".into(),
		encoding: "gzip".into(),
		bytes: 7,
		etag: r#""old""#.into(),
		sha256: None,
		coverage_start: chrono::DateTime::UNIX_EPOCH,
		coverage_end: "2026-12-10T04:00:00Z".parse()?,
	};
	let newer = Artifact {
		etag: r#""new""#.into(),
		coverage_end: "2026-12-11T04:00:00Z".parse()?,
		..older.clone()
	};
	let mut paths = Vec::new();
	for (artifact, ordinal) in [(&older, 150), (&newer, 5)] {
		let source = download::adopt(root, artifact, &input)?;
		let checkpoint = root
			.join("imports")
			.join(format!("{}-{scope}.json", artifact.id()));
		let progress = Progress {
			scope_hash: scope.clone(),
			ordinal,
			..Progress::default()
		};
		atomic(&checkpoint, &progress)?;
		spansh_chain::record(root, artifact, &progress, MonthMode::Normal)?;
		paths.push((source, checkpoint));
	}

	let mut retired = Vec::new();
	let prepared = prepare_snapshot(
		root,
		["unused"; 4],
		0,
		MaintenancePolicy {
			allow_full: false,
			month_mode: MonthMode::Bootstrap,
			loopback: false,
			retain_completed_per_tier: 1,
		},
		&mut retired,
	)
	.await?;

	let MaintenanceSnapshot::Ready {
		artifact, policy, ..
	} = prepared
	else {
		anyhow::bail!("legacy bootstrap did not select an artifact");
	};
	assert_eq!(artifact.id(), older.id());
	assert_eq!(
		load::<Artifact>(&root.join(BOOTSTRAP_PIN))?.id(),
		older.id()
	);
	assert!(retired.is_empty());
	assert!(paths[1].0.is_file());

	let mut progress = Progress::load(&paths[0].1, &scope)?;
	assert_eq!(progress.ordinal, 150);
	progress.complete = true;
	spansh_chain::record(root, &artifact, &progress, policy.month_mode)?;
	atomic(&paths[0].1, &progress)?;
	fs::remove_file(root.join(BOOTSTRAP_PIN))?;
	retirement::prune(root, &scope, 1, &[], &mut retired)?;
	assert!(retired.is_empty());
	assert!(paths[1].0.is_file());

	let day = Artifact {
		kind: "day".into(),
		..newer.clone()
	};
	spansh_chain::record(root, &day, &progress, MonthMode::Normal)?;
	retirement::prune(root, &scope, 1, &[], &mut retired)?;
	assert_eq!(retired.len(), 1);
	assert!(paths[0].0.is_file());
	assert!(!paths[1].0.exists());
	assert!(paths[1].0.with_extension("complete.json").is_file());
	assert_eq!(Progress::load(&paths[1].1, &scope)?.ordinal, 5);
	Ok(())
}

#[derive(Clone)]
struct ResourceGuard {
	root: PathBuf,
	database_volume: Option<PathBuf>,
	reserve: u64,
	reporting: reporting::Config,
}
impl ResourceGuard {
	fn storage_limit(
		&self,
		ceiling_bytes: Option<u64>,
		disk_floor_only: bool,
		disk_reserve_bytes: Option<u64>,
	) -> Result<StorageLimit> {
		let mut limit = StorageLimit::default();
		if disk_floor_only {
			let reserve_bytes = disk_reserve_bytes
				.filter(|&bytes| bytes > 0)
				.context("disk-floor-only requires a nonzero --disk-reserve-bytes")?;
			let volume = self
				.database_volume
				.as_ref()
				.context("disk-floor-only requires --database-volume")?;
			limit.ceiling_bytes = None;
			limit.disk_floor = Some(DiskFloor {
				database_volume: fs::canonicalize(volume)
					.with_context(|| format!("resolve database volume {}", volume.display()))?,
				reserve_bytes,
			});
		} else if ceiling_bytes.is_some() {
			limit.ceiling_bytes = ceiling_bytes;
		}
		Ok(limit)
	}

	fn check(&self, limit: &StorageLimit) -> Result<()> {
		if limit.disk_floor.is_some() {
			return limit.check_floor(&self.root);
		}
		for path in std::iter::once(&self.root).chain(self.database_volume.iter()) {
			check_space(path, self.reserve)?;
		}
		Ok(())
	}
}

fn archive_commodity(a: &Artifact) -> Result<bool> {
	let url = reqwest::Url::parse(&a.url)?;
	let file = url
		.path_segments()
		.and_then(|mut s| s.next_back())
		.context("archive filename required")?;
	ensure!(
		file.starts_with("Commodity-") || file.starts_with("Journal."),
		"unsupported archive family: {file}"
	);
	Ok(file.starts_with("Commodity-"))
}
fn order_archives(list: &mut [Artifact]) -> Result<()> {
	for a in list.iter() {
		archive_commodity(a)?;
	}
	// Across ALL dates, establish identity/location before any commodity pass.
	list.sort_by(|a, b| {
		(
			archive_commodity(a).unwrap(),
			a.coverage_start,
			&a.url,
			&a.etag,
		)
			.cmp(&(
				archive_commodity(b).unwrap(),
				b.coverage_start,
				&b.url,
				&b.etag,
			))
	});
	Ok(())
}

fn archive_url(day: chrono::NaiveDate, family: &str) -> String {
	format!(
		"https://edgalaxydata.space/EDDN/{}/{family}-{day}.jsonl.bz2",
		day.format("%Y-%m")
	)
}
fn archive_probe(day: chrono::NaiveDate, url: String) -> Artifact {
	let start = day.and_hms_opt(0, 0, 0).unwrap().and_utc();
	Artifact {
		url,
		kind: "archive".into(),
		encoding: "bzip2".into(),
		bytes: 1,
		etag: "\"probe\"".into(),
		sha256: None,
		coverage_start: start,
		coverage_end: start + chrono::Duration::days(1),
	}
}
struct CountedInput<'a> {
	reader: &'a mut download::ArtifactReader,
	bytes: &'a Cell<u64>,
}
impl Read for CountedInput<'_> {
	fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
		let count = self.reader.read(buffer)?;
		self.bytes.set(self.bytes.get() + count as u64);
		Ok(count)
	}
}

struct InterruptibleInput<'a, R> {
	input: R,
	stop: &'a AtomicBool,
}
impl<R: Read> Read for InterruptibleInput<'_, R> {
	fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
		if self.stop.load(Ordering::Relaxed) {
			return Err(std::io::Error::other(ImportInterrupted));
		}
		self.input.read(buffer)
	}
}

#[derive(Debug)]
struct ImportInterrupted;
impl std::fmt::Display for ImportInterrupted {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("import interrupted; durable checkpoint retained")
	}
}
impl std::error::Error for ImportInterrupted {}

fn check_import_interrupt(stop: &AtomicBool) -> Result<()> {
	if stop.load(Ordering::Relaxed) {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}

fn import_interrupted(err: &anyhow::Error) -> bool {
	err.is::<ImportInterrupted>()
		|| err
			.chain()
			.filter_map(|cause| cause.downcast_ref::<std::io::Error>())
			.filter_map(std::io::Error::get_ref)
			.any(<dyn std::error::Error + Send + Sync>::is::<ImportInterrupted>)
}

fn is_clean_import_stop(err: &anyhow::Error) -> bool {
	import_interrupted(err) || err.to_string().starts_with("RESOURCE STOP:")
}

fn decode<'a>(source: impl Read + 'a, encoding: &str) -> Result<Box<dyn Read + 'a>> {
	Ok(match encoding {
		"gzip" => Box::new(flate2::read::MultiGzDecoder::new(source)),
		"bzip2" => Box::new(bzip2::read::MultiBzDecoder::new(source)),
		"raw" => Box::new(source),
		"zstd" => {
			let mut decoder = zstd::stream::read::Decoder::new(source)?;
			decoder.window_log_max(27)?;
			Box::new(decoder)
		}
		_ => anyhow::bail!("unknown encoding"),
	})
}
#[cfg(test)]
mod encoding_tests {
	use super::*;
	use std::io::{Cursor, Write};
	#[test]
	fn bzip2_streaming_and_truncation() -> Result<()> {
		let raw = b"{\"message\":{\"bodies\":[1],\"stations\":[2]}}\n";
		let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
		e.write_all(raw)?;
		let b = e.finish()?;
		let mut r = BufReader::new(decode(Cursor::new(b.clone()), "bzip2")?);
		assert_eq!(
			parser::lines(&mut r, 1024, |_, v| {
				assert_eq!(v["message"]["stations"][0], 2);
				Ok(())
			})?,
			1
		);
		let mut r = BufReader::new(decode(Cursor::new(b[..b.len() - 6].to_vec()), "bzip2")?);
		assert!(parser::lines(&mut r, 1024, |_, _| Ok(())).is_err());
		assert_eq!(
			archive_url("2026-10-30".parse()?, "Commodity"),
			"https://edgalaxydata.space/EDDN/2026-10/Commodity-2026-10-30.jsonl.bz2"
		);
		Ok(())
	}
}

#[cfg(test)]
mod guard_tests {
	use super::*;
	#[test]
	fn disk_watchdog_checks_both_volumes() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut g = ResourceGuard {
			root: d.path().into(),
			database_volume: Some(d.path().into()),
			reserve: 0,
			reporting: reporting::Config::default(),
		};
		g.check(&StorageLimit::default())?;
		g.reserve = u64::MAX;
		assert!(g.check(&StorageLimit::default()).is_err());
		g.reserve = 0;
		g.database_volume = Some(d.path().join("missing"));
		assert!(g.check(&StorageLimit::default()).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn disk_floor_only_requires_explicit_guards_and_uses_the_persisted_reserve() -> Result<()>
	{
		let root = tempfile::tempdir()?;
		let mut guard = ResourceGuard {
			root: root.path().into(),
			database_volume: None,
			reserve: u64::MAX,
			reporting: reporting::Config::default(),
		};
		assert!(guard.storage_limit(None, true, Some(1)).is_err());
		guard.database_volume = Some(root.path().into());
		assert!(guard.storage_limit(None, true, None).is_err());
		assert!(guard.storage_limit(None, true, Some(0)).is_err());

		let args = [
			"edda-galaxy-sync",
			"--database-volume",
			root.path().to_str().unwrap(),
			"--disk-reserve-bytes",
			"53687091200",
			"configure-budget",
			"--manifest",
			"full.json",
			"--disk-floor-only",
		];
		let cli = Cli::try_parse_from(args)?;
		assert!(matches!(
			cli.command,
			Command::ConfigureBudget {
				disk_floor_only: true,
				..
			}
		));
		assert_eq!(cli.disk_reserve_bytes, Some(50 * 1024 * 1024 * 1024));
		assert!(
			Cli::try_parse_from(args.into_iter().chain(["--ceiling-bytes", "300000000000"]))
				.is_err()
		);

		let limit = guard.storage_limit(None, true, Some(1))?;
		budget::configure(
			root.path(),
			&budget::tests::anchor(u64::MAX),
			vec![],
			u64::MAX,
			None,
			limit,
		)?;
		let limit = StorageLimit::load(root.path())?;
		assert!(limit.admits(u64::MAX));
		guard.check(&limit)?;
		let report = budget::report(root.path(), None).await?;
		assert_eq!(report["admitted"], true);
		assert_eq!(report["budget_mode"], "disk-floor-only");
		assert!(report["hard_budget_bytes"].is_null());

		let limit = guard.storage_limit(None, true, Some(u64::MAX))?;
		budget::configure(
			root.path(),
			&budget::tests::anchor(1),
			vec![],
			0,
			None,
			limit,
		)?;
		let error = budget::report(root.path(), None).await.unwrap_err();
		assert!(format!("{error:#}").contains("below reserve"));
		Ok(())
	}
}

#[cfg(test)]
mod postgres_tests {
	use super::*;
	use std::io::Write;

	#[cfg(unix)]
	#[tokio::test]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	#[expect(
		clippy::too_many_lines,
		reason = "one fixture proves signal handling and checkpoint publication in order"
	)]
	async fn maintenance_sigterm_checkpoint() -> Result<()> {
		const FIXTURE_CHILD: &str = "EDDA_MAINTENANCE_SIGNAL_FIXTURE_CHILD";
		const WAIT: Duration = Duration::from_secs(90);
		let Ok(fixture_url) = std::env::var(FIXTURE_CHILD) else {
			let mut pg = edda_test_support::IsolatedPostgres::start().await?;
			let database = pg.create_database().await?;
			let options = database.options();
			let mut socket_url = reqwest::Url::parse("postgresql:///postgres")?;
			socket_url.set_path(database.name());
			socket_url
				.query_pairs_mut()
				.append_pair(
					"host",
					pg.socket_dir().to_str().context("fixture socket path")?,
				)
				.append_pair("port", &options.get_port().to_string())
				.append_pair("user", options.get_username());

			// Isolate the process-wide signal handlers from other Rust tests.
			let output = tokio::time::timeout(
				WAIT * 3,
				tokio::process::Command::new(std::env::current_exe()?)
					.args([
						"--exact",
						"postgres_tests::maintenance_sigterm_checkpoint",
						"--ignored",
						"--nocapture",
					])
					.env(FIXTURE_CHILD, socket_url.as_str())
					.kill_on_drop(true)
					.output(),
			)
			.await??;
			ensure!(
				output.status.success(),
				"{}\n{}",
				String::from_utf8_lossy(&output.stdout),
				String::from_utf8_lossy(&output.stderr)
			);
			return pg.stop().await;
		};

		let options: sqlx::postgres::PgConnectOptions = fixture_url.parse()?;
		let socket = options
			.get_socket()
			.context("fixture Unix socket")?
			.canonicalize()?;
		let fixture_root = socket.parent().context("fixture socket parent")?;
		ensure!(
			options
				.get_database()
				.is_some_and(|name| name.starts_with("edda_test_"))
				&& socket.file_name().is_some_and(|name| name == "s")
				&& fixture_root.parent() == Some(Path::new("/tmp").canonicalize()?.as_path())
				&& fixture_root
					.file_name()
					.is_some_and(|name| name.to_string_lossy().starts_with("edda-pg-")),
			"expected an isolated PostgreSQL fixture"
		);
		let url = Some(fixture_url);
		let mut db = db(url.as_deref()).await?;
		let data_dir: String = sqlx::query_scalar("SHOW data_directory")
			.fetch_one(&mut db)
			.await?;
		ensure!(
			Path::new(&data_dir).canonicalize()? == fixture_root.join("data"),
			"unexpected fixture data directory"
		);
		edda_galaxy::migrate(&mut db).await?;
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		init(root)?;
		let scope = scope::Scope::All { all: true };
		configure_scope(root, scope.clone())?;
		let source = root.join("fixture.json.gz");
		let mut encoder =
			flate2::write::GzEncoder::new(File::create(&source)?, flate2::Compression::fast());
		let records: Vec<_> = (1..=512)
			.map(|n| {
				json!({
					"id64": n, "name": format!("Fixture {n}"),
					"coords": {"x":0,"y":0,"z":0}, "updateTime":"2025-01-01T00:00:00Z",
				})
			})
			.collect();
		serde_json::to_writer(&mut encoder, &records)?;
		encoder.finish()?;
		let artifact = Artifact {
			url: "https://example.invalid/fixture.json.gz".into(),
			bytes: source.metadata()?.len(),
			sha256: None,
			etag: "\"fixture\"".into(),
			encoding: "gzip".into(),
			kind: "full".into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::Utc::now(),
		};
		download::adopt(root, &artifact, &source)?;
		let guard = ResourceGuard {
			root: root.into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::default(),
		};
		sqlx::raw_sql(
			"
			CREATE FUNCTION public.maintenance_gate() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN
				IF NEW.address = '321' THEN
					PERFORM pg_advisory_xact_lock(144);
				END IF;
				RETURN NEW;
			END $$;
			CREATE TRIGGER maintenance_gate BEFORE INSERT ON edda_galaxy.baseline_system
				FOR EACH ROW EXECUTE FUNCTION public.maintenance_gate();
			SELECT pg_advisory_lock(144);
		",
		)
		.execute(&mut db)
		.await?;

		let acknowledged = tokio::sync::Notify::new();
		let signal = import_signals()?;
		let shutdown = async {
			signal.await?;
			acknowledged.notify_one();
			Ok(())
		};
		tokio::pin!(shutdown);
		let mut retirements = Vec::new();
		let cycle = maintain_snapshot(
			root,
			url.as_deref(),
			16 * 1024 * 1024,
			&guard,
			shutdown,
			&mut retirements,
			async |_| {
				Ok(MaintenanceSnapshot::Ready {
					artifact: artifact.clone(),
					policy: MaintenancePolicy {
						allow_full: false,
						month_mode: MonthMode::Normal,
						loopback: true,
						retain_completed_per_tier: 1,
					},
					reserve: 0,
				})
			},
		);
		let interrupt = async {
			loop {
				let waiting: bool = sqlx::query_scalar(
					"SELECT EXISTS (SELECT FROM pg_locks WHERE locktype = 'advisory' AND objid = 144 AND NOT granted)"
				).fetch_one(&mut db).await?;
				if waiting {
					break;
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
			// SAFETY: the subprocess owns this PID and its signal handlers.
			ensure!(
				unsafe { libc::kill(std::process::id() as libc::pid_t, libc::SIGTERM) } == 0,
				"send SIGTERM: {}",
				std::io::Error::last_os_error()
			);
			acknowledged.notified().await;
			sqlx::query("SELECT pg_advisory_unlock(144)")
				.execute(&mut db)
				.await?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, sent) = Box::pin(tokio::time::timeout(WAIT, async {
			tokio::join!(cycle, interrupt)
		}))
		.await?;
		sent?;
		let error = result.expect_err("SIGTERM must interrupt the maintenance import");
		ensure!(import_interrupted(&error), "{error:#}");
		let committed: i64 =
			sqlx::query_scalar("SELECT max(address::bigint) FROM edda_galaxy.baseline_system")
				.fetch_one(&mut db)
				.await?;
		let path = root
			.join("imports")
			.join(format!("{}-{}.json", artifact.id(), scope.id()));
		let progress: Progress = load(&path)?;
		assert!((321..512).contains(&committed));
		assert_eq!(progress.ordinal, u64::try_from(committed)?);
		assert!(!progress.complete);
		Ok(())
	}

	/// Owns its disposable database lifecycle; never reads `DATABASE_URL`.
	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	#[expect(
		clippy::too_many_lines,
		reason = "one owned database links the import, replay, capture, storage and budget proofs"
	)]
	async fn isolated_worker_and_chunk_import_replay() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let options = database.options();
		let mut socket_url = reqwest::Url::parse("postgresql:///postgres")?;
		socket_url.set_path(database.name());
		socket_url
			.query_pairs_mut()
			.append_pair(
				"host",
				pg.socket_dir().to_str().context("fixture socket path")?,
			)
			.append_pair("port", &options.get_port().to_string())
			.append_pair("user", options.get_username());
		let url = Some(socket_url.to_string());
		let mut conn = db(url.as_deref()).await?;
		let exists: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname='edda_galaxy')",
		)
		.fetch_one(&mut conn)
		.await?;
		ensure!(
			!exists,
			"integration test requires a fresh disposable database"
		);
		edda_galaxy::migrate(&mut conn).await?;
		let d = tempfile::tempdir()?;
		let root = d.path();
		init(root)?;
		atomic(
			&root.join("scope.json"),
			&scope::Scope::Box {
				center_ly: [0.; 3],
				half_extent_ly: 500.,
			},
		)?;
		let systems: Vec<Value> = (1..=4096).map(|n| json!({"id64":n,"name":format!("Fixture {n}"),"coords":{"x":if n>65 && n<=1000 { 501 } else { 0 },"y":0,"z":0},"updateTime":"2026-10-30T00:00:00Z","bodies":[{"bodyId":0,"id64":n,"name":format!("Fixture {n} A"),"type":"Star","updateTime":"2026-10-30T00:00:00Z"}]})).collect();
		let source = root.join("fixture.gz");
		let mut encoder =
			flate2::write::GzEncoder::new(File::create(&source)?, flate2::Compression::default());
		encoder.write_all(&serde_json::to_vec(&systems)?)?;
		encoder.finish()?.sync_all()?;
		let a = Artifact {
			url: "https://example.invalid/fixture.gz".into(),
			bytes: source.metadata()?.len(),
			sha256: None,
			etag: "\"fixture\"".into(),
			encoding: "gzip".into(),
			kind: "full".into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::Utc::now(),
		};
		let mut anchor = a.clone();
		anchor.bytes = 118_495_356_573;
		budget::configure(
			root,
			&anchor,
			vec![],
			0,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		download::adopt(root, &a, &source)?;
		let guard = ResourceGuard {
			root: root.into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::default(),
		};
		import(root, url.as_deref(), &a, 16_777_216, &guard).await?;
		let checkpoint = root.join("imports").join(format!(
			"{}-{}.json",
			a.id(),
			scope::Scope::load(root)?.id()
		));
		let progress: Progress = load(&checkpoint)?;
		assert!(progress.complete);
		assert_eq!(
			(progress.ordinal, progress.selected, progress.outside),
			(4096, 3161, 935)
		);
		let bad_batch = [
			json!({"id64":90001,"name":"rollback one","coords":{"x":0,"y":0,"z":0},"updateTime":"2026-10-30T00:00:00Z"}),
			json!({"id64":90002,"name":"rollback two","updateTime":"invalid"}),
		];
		assert!(
			edda_galaxy::ingest_spansh_chunk(&mut conn, &bad_batch, "rollback-fixture")
				.await
				.is_err()
		);
		let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.baseline_system")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(count, 3161);
		let chunks: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.baseline_chunk")
			.fetch_one(&mut conn)
			.await?;
		assert!(chunks < 100);
		// Simulate lost local checkpoint after database commits: all batches replay.
		fs::remove_file(&checkpoint)?;
		import(root, url.as_deref(), &a, 16_777_216, &guard).await?;
		let after: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.baseline_chunk")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(after, chunks);
		{
			let mut q = spool::Queue::open(root, u64::MAX, 0)?;
			q.push_batch(&[spool::Record::encode(&json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0.0.0"},"message":{"event":"FSDJump","timestamp":"2026-10-31T00:00:00Z","StarSystem":"Fixture 1","SystemAddress":1,"StarPos":[0,0,0]}}), std::time::SystemTime::now())?])?;
			q.push_batch(&[spool::Record::encode(&json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0"},"message":{"event":"FSDJump","timestamp":"invalid","SystemAddress":1,"StarPos":[0,0,0]}}), std::time::SystemTime::now())?])?;
		}
		// PostgreSQL sequences survive rollback, so both retryable SQLSTATEs can
		// fail the statement once before the same message succeeds.
		sqlx::raw_sql(
			"
			CREATE SEQUENCE public.eddn_retry;
			CREATE FUNCTION public.fail_eddn_twice() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN
				CASE nextval('public.eddn_retry')
					WHEN 1 THEN RAISE EXCEPTION 'fixture deadlock' USING ERRCODE = '40P01';
					WHEN 2 THEN RAISE EXCEPTION 'fixture serialization failure' USING ERRCODE = '40001';
					ELSE RETURN NEW;
				END CASE;
			END $$;
			CREATE TRIGGER eddn_retry BEFORE INSERT ON edda_galaxy.evidence
				FOR EACH ROW EXECUTE FUNCTION public.fail_eddn_twice();
		",
		)
		.execute(&mut conn)
		.await?;

		worker(root, url.as_deref(), true, None, &guard).await?;
		let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM public.eddn_retry")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(attempts, 3);
		assert_eq!(storage::ack(root)?, 2);
		assert!(matches!(
			spool::Reader::open(root)?.summary(2)?,
			spool::QueueSummary::Sqlite {
				quarantine_records: 1,
				..
			}
		));
		worker(root, url.as_deref(), true, Some(1), &guard).await?;
		let r = budget::report(root, url.as_deref()).await?;
		let actual: i64 = sqlx::query_scalar("SELECT COALESCE(sum(pg_total_relation_size(c.oid)),0)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy' AND c.relkind IN ('r','m')").fetch_one(&mut conn).await?;
		assert_eq!(r["schema_total_bytes"], actual);
		assert_eq!(
			r["source_remaining_reserved_bytes"],
			anchor.bytes - source.metadata()?.len()
		);
		assert_eq!(
			r["accounted_total_bytes"].as_u64().unwrap(),
			r["filesystem_allocated_bytes"].as_u64().unwrap()
				+ r["source_remaining_reserved_bytes"].as_u64().unwrap()
				+ u64::try_from(actual).expect("bounded fixture value")
		);
		let before = storage::ack(root)?;

		budget::configure(
			root,
			&anchor,
			vec![],
			u64::MAX / 2,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		assert!(budget::Monitor::load(root)?.check(&mut conn).await.is_err());
		assert!(
			budget::background_check(root, url.as_deref())
				.await
				.is_err()
		);
		assert!(
			guarded_listen(
				url.clone(),
				edda_eddn::Config {
					spool_root: root.to_owned(),
					endpoint: "tcp://127.0.0.1:1".into(),
					queue_bytes: 10_000,
					reserve_bytes: 0,
					max_record_bytes: 1000,
				},
			)
			.await
			.is_err()
		);
		assert!(lock(root, "capture.lock").is_ok());
		assert!(
			worker(root, url.as_deref(), true, None, &guard)
				.await
				.is_err()
		);
		assert_eq!(storage::ack(root)?, before);
		// Exercise the periodic controller after admission, with an idle owned reader.
		budget::configure(
			root,
			&anchor,
			vec![],
			0,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		let reader = async {
			let _owned_queue = spool::Queue::open(root, u64::MAX, 0)?;
			budget::configure(
				root,
				&anchor,
				vec![],
				u64::MAX / 2,
				Some(source.clone()),
				StorageLimit::default(),
			)?;
			std::future::pending::<Result<()>>().await
		};
		let refused = tokio::time::timeout(
			Duration::from_secs(5),
			budgeted_capture(root, url.as_deref(), Duration::from_millis(10), reader),
		)
		.await?;
		assert!(refused.is_err());
		assert!(lock(root, "capture.lock").is_ok());
		assert!(format!("{:#}", refused.unwrap_err()).contains("combined budget"));
		// Capture can publish while a finite worker drain enumerates the directory.
		// Read a consecutive prefix through the observed watermark, then drain the
		// remainder: directory enumeration itself is not a consistent snapshot.
		budget::configure(
			root,
			&anchor,
			vec![],
			0,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		let capture_root = root.to_path_buf();
		let publisher = tokio::task::spawn_blocking(move || -> Result<()> {
			let mut queue = spool::Queue::open(&capture_root, u64::MAX, 0)?;
			for _ in 0..750 {
				queue.push_batch(&[spool::Record::encode(
					&json!({"$schemaRef":"fixture/ignored","message":{"StarPos":[0,0,0]}}),
					std::time::SystemTime::now(),
				)?])?;
			}
			Ok(())
		});
		for _ in 0..8 {
			worker(root, url.as_deref(), true, None, &guard).await?;
			if publisher.is_finished() {
				break;
			}
			tokio::task::yield_now().await;
		}
		publisher.await??;
		worker(root, url.as_deref(), true, None, &guard).await?;
		assert_eq!(storage::ack(root)?, 752);
		// A finalized dedicated-schema archive must accept SystemName (not
		// StarSystem), preserve an outside prefix, and checkpoint only after EOF.
		let valid = json!({"$schemaRef":"https://eddn.edcd.io/schemas/fssallbodiesfound/1","header":{"gameversion":"4.0"},"message":{"event":"FSSAllBodiesFound","timestamp":"2026-10-30T12:00:00Z","SystemName":"Fixture 1","SystemAddress":1,"StarPos":[0,0,0],"Count":42}});
		let mut outside = valid.clone();
		outside["message"]["StarPos"] = json!([10_000, 0, 0]);
		let mut archive_encoder =
			bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
		for v in [&outside, &valid] {
			serde_json::to_writer(&mut archive_encoder, v)?;
			archive_encoder.write_all(b"\n")?;
		}
		let compressed = archive_encoder.finish()?;
		let archive_source = root.join("dedicated-fixture.jsonl.bz2");
		fs::write(&archive_source, &compressed)?;
		let archive = Artifact {
			url: "https://example.invalid/Journal.FSSAllBodiesFound-2026-10-30.jsonl.bz2".into(),
			bytes: compressed.len() as u64,
			sha256: Some(storage::hash(&archive_source)?),
			etag: "\"dedicated-fixture\"".into(),
			encoding: "bzip2".into(),
			kind: "archive".into(),
			coverage_start: "2026-10-30T00:00:00Z".parse()?,
			coverage_end: "2026-10-31T00:00:00Z".parse()?,
		};
		download::adopt(root, &archive, &archive_source)?;
		sqlx::query("ALTER SEQUENCE public.eddn_retry RESTART")
			.execute(&mut conn)
			.await?;
		import(root, url.as_deref(), &archive, 16_777_216, &guard).await?;
		let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM public.eddn_retry")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(attempts, 3);
		let path = root.join("imports").join(format!(
			"{}-{}.json",
			archive.id(),
			scope::Scope::load(root)?.id()
		));
		let progress: Progress = load(&path)?;
		assert!(progress.complete);
		assert_eq!(
			(progress.ordinal, progress.selected, progress.outside),
			(2, 1, 1)
		);
		assert_eq!(
			edda_galaxy::read_system(&mut conn, 1).await?.unwrap()["bodyCount"],
			42
		);
		// The same schema-specific identity must also resolve known coordinates
		// during admission when a sender omitted its required StarPos.
		let mut unlocated = valid;
		unlocated["message"]
			.as_object_mut()
			.unwrap()
			.remove("StarPos");
		assert_eq!(
			scope::eddn_decision(&mut conn, &scope::Scope::load(root)?, &unlocated).await?,
			scope::Decision::Selected
		);
		let alive: i32 = sqlx::query_scalar("SELECT 1").fetch_one(&mut conn).await?;
		assert_eq!(alive, 1);
		conn.close().await?;
		pg.stop().await?;
		Ok(())
	}
}

async fn catch_up_artifacts(
	artifacts: &[Artifact],
	mut import: impl AsyncFnMut(&Artifact) -> Result<bool>,
) -> Result<()> {
	for (index, artifact) in artifacts.iter().enumerate() {
		let stopped_after_completion = import(artifact).await?;
		if stopped_after_completion && index + 1 < artifacts.len() {
			return Err(ImportInterrupted.into());
		}
	}
	Ok(())
}

#[cfg(test)]
mod archive_order_tests {
	use super::*;
	#[tokio::test]
	async fn catch_up_requires_the_full_list_after_a_signal() {
		let artifact = Artifact {
			url: "https://example.invalid/archive.bz2".into(),
			bytes: 1,
			sha256: None,
			etag: "\"test\"".into(),
			encoding: "bzip2".into(),
			kind: "archive".into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(1),
		};
		let artifacts = [artifact.clone(), artifact.clone(), artifact];
		for signal_after in [Some(1), Some(2), Some(3), None] {
			let mut completed = 0;
			let result = catch_up_artifacts(&artifacts, async |_| {
				completed += 1;
				Ok(signal_after == Some(completed))
			})
			.await;
			assert_eq!(completed, signal_after.unwrap_or(3));
			if completed < artifacts.len() {
				assert!(result.as_ref().is_err_and(import_interrupted));
			} else {
				assert!(result.is_ok());
			}
		}
	}

	#[test]
	fn journals_across_all_dates_precede_supplied_commodity_files() -> Result<()> {
		let make = |family: &str, day: &str| -> Result<Artifact> {
			let start = format!("{day}T00:00:00Z").parse::<chrono::DateTime<chrono::Utc>>()?;
			Ok(Artifact {
				url: archive_url(day.parse()?, family),
				bytes: 1,
				sha256: None,
				etag: "\"test\"".into(),
				encoding: "bzip2".into(),
				kind: "archive".into(),
				coverage_start: start,
				coverage_end: start + chrono::Duration::days(1),
			})
		};
		let mut list = vec![
			make("Commodity", "2026-10-29")?,
			make("Journal.Scan", "2026-10-30")?,
			make("Commodity", "2026-10-30")?,
			make("Journal.FSDJump", "2026-10-29")?,
		];
		order_archives(&mut list)?;
		assert!(list[..2].iter().all(|a| !archive_commodity(a).unwrap()));
		assert!(list[2..].iter().all(|a| archive_commodity(a).unwrap()));
		assert!(list[0].coverage_start < list[1].coverage_start);
		let urls: Vec<_> = list.iter().map(|a| a.url.clone()).collect();
		order_archives(&mut list)?;
		assert_eq!(urls, list.iter().map(|a| a.url.clone()).collect::<Vec<_>>());
		assert!(order_archives(&mut [make("Unknown", "2026-10-30")?]).is_err());
		Ok(())
	}
}

#[cfg(test)]
#[test]
fn archive_family_defaults_match_projector() {
	let cli = Cli::try_parse_from([
		"edda-galaxy-sync",
		"discover-archives",
		"--from",
		"2026-12-01",
		"--until",
		"2026-12-02",
		"--output",
		"archives.json",
	])
	.unwrap();
	let Command::DiscoverArchives { families, .. } = cli.command else {
		panic!("expected archive discovery");
	};
	assert_eq!(
		families,
		edda_galaxy::projected_archive_families().collect::<Vec<_>>()
	);
	for family in [
		"Location",
		"SAASignalsFound",
		"CarrierJump",
		"FSSSignalDiscovered",
		"ApproachSettlement",
		"NavBeaconScan",
	] {
		assert!(families.contains(&format!("Journal.{family}")));
	}
}
