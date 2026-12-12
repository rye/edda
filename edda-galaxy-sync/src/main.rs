mod budget;
mod checkpoint;
mod chunks;
mod coverage;
mod db_retry;
mod download;
mod parser;
mod reporting;
mod scope;
mod spansh;
mod spool;
mod storage;
mod storage_limit;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use download::Artifact;
use edda_galaxy::write_timing::{Phase, observe, observe_blocking, record, tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
use storage_limit::{CONFIG_FILE, DiskFloor, StorageLimit, check_space};
use zeromq::{Socket, SocketRecv};

mod write_timing;
#[derive(Parser)]
#[command(about = "Durable EDDN capture and independent complete-galaxy projection")]
struct Cli {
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
	Init,
	Migrate,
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
		#[arg(long, default_value_t = 21474836480)]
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
	Adopt {
		#[arg(long)]
		manifest: PathBuf,
		#[arg(long)]
		input: PathBuf,
	},
	/// HEAD-only finalized EDGalaxyData daily archive discovery, no repeated polling.
	DiscoverArchives {
		#[arg(long)]
		from: chrono::NaiveDate,
		#[arg(long)]
		until: chrono::NaiveDate,
		#[arg(
			long,
			value_delimiter = ',',
			default_value = "Commodity,Journal.Scan,Journal.Docked,Journal.FSDJump,Journal.FSSBodySignals,Journal.FSSAllBodiesFound,Journal.FSSDiscoveryScan,Journal.ScanBaryCentre,Journal.CodexEntry"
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
		#[arg(long, default_value_t = 16777216)]
		max_record_bytes: usize,
		#[arg(long)]
		allow_full: bool,
		/// Run one reconciliation cycle and fail explicitly on a cycle error.
		#[arg(long)]
		once: bool,
	},
	/// Read a bounded raw system JSONL sample and report sizing observations.
	SizeSample {
		#[arg(long)]
		input: PathBuf,
		#[arg(long, default_value_t = 16777216)]
		max_record_bytes: usize,
	},
	RetryRejected {
		#[arg(long, default_value_t = 16777216)]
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
	Status,
	Preflight {
		#[arg(long)]
		required_bytes: u64,
		#[arg(long, default_value_t = 10_737_418_240)]
		reserve_bytes: u64,
	},
	Listen {
		#[arg(long, default_value = "tcp://eddn.edcd.io:9500")]
		endpoint: String,
		#[arg(long, default_value_t = 10_737_418_240)]
		queue_bytes: u64,
		#[arg(long, default_value_t = 1_073_741_824)]
		reserve_bytes: u64,
		#[arg(long, default_value_t = 16_777_216)]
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
	/// Select full baseline or smallest rolling dump covering the last completed import.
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
async fn db(url: &Option<String>) -> Result<sqlx::PgConnection> {
	sqlx::PgConnection::connect(
		url.as_deref()
			.context("--database-url or DATABASE_URL required")?,
	)
	.await
	.map_err(Into::into)
}
fn event(root: &Path, kind: &str, detail: &str) -> Result<()> {
	use std::io::Write;
	let mut f = fs::OpenOptions::new()
		.create(true)
		.append(true)
		.open(root.join("capture-events.jsonl"))?;
	writeln!(
		f,
		"{}",
		json!({"at":chrono::Utc::now(),"kind":kind,"detail":detail,"coverage":"EDDN PUB/SUB has no replay or sequence guarantee; loss may be unmeasurable"})
	)?;
	f.sync_all()?;
	eprintln!("{kind}: {detail}");
	Ok(())
}
async fn guarded_listen(
	url: &Option<String>,
	root: &Path,
	endpoint: &str,
	max: u64,
	reserve: u64,
	bound: usize,
) -> Result<()> {
	let measured = budget::ledger_configured(root)?;
	let limit = StorageLimit::load(root)?;
	ensure!(
		!measured || url.is_some(),
		"bound ledger requires an explicit database for capture admission"
	);
	if limit.disk_floor.is_none()
		&& (url.is_none() || (!measured && !root.join(CONFIG_FILE).exists()))
	{
		return listen(root, endpoint, max, reserve, bound).await;
	}
	budgeted_capture(
		root,
		url,
		Duration::from_secs(30),
		listen(root, endpoint, max, reserve, bound),
	)
	.await
}
async fn budgeted_capture(
	root: &Path,
	url: &Option<String>,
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
					event(root, "capture_failed", &format!("combined budget: {e:#}"))?;
					return Err(e);
				}
			}
		}
	};
	// Dropping this invocation's reader closes only its owned socket/queue lock.
	tokio::select! { r = reader => r, r = monitor => r }
}
async fn listen(root: &Path, endpoint: &str, max: u64, reserve: u64, bound: usize) -> Result<()> {
	ensure!(
		(1..=256 * 1024 * 1024).contains(&bound),
		"invalid record bound"
	);
	let mut q = storage::Queue::open(root, max, reserve)?;
	event(
		root,
		"capture_start",
		"possible gap since prior capture; reconciliation required",
	)?;
	let mut delay = 1;
	loop {
		let mut socket = zeromq::SubSocket::new();
		let setup = tokio::time::timeout(Duration::from_secs(30), async {
			socket.connect(endpoint).await?;
			socket.subscribe("").await
		})
		.await;
		if !matches!(setup, Ok(Ok(()))) {
			event(root, "reconnect", "connection failed; possible loss")?;
			tokio::select! { _=tokio::signal::ctrl_c()=>break, _=tokio::time::sleep(Duration::from_secs(delay))=>{} }
			delay = (delay * 2).min(60);
			continue;
		}
		atomic(
			&root.join("listener.json"),
			&json!({"started_at":chrono::Utc::now(),"endpoint":endpoint}),
		)?;
		loop {
			// A buffered ZeroMQ receive can stay immediately ready while durable
			// synchronous queue writes keep this future inside one poll. Yield
			// between EVERY frame (including rejected ones) so the sibling budget
			// monitor can handle completed audits, refusals and its deadline.
			tokio::task::yield_now().await;
			let message = tokio::select! { _=tokio::signal::ctrl_c()=>{event(root,"capture_stop","operator interrupt")?; return Ok(());}, m=tokio::time::timeout(Duration::from_secs(120),socket.recv())=>m };
			match message {
				Ok(Ok(m)) => {
					delay = 1;
					if m.len() != 1 || m.get(0).is_none_or(|b| b.len() > bound) {
						if let Some(frame) = m.get(0) {
							retain_rejected(
								root,
								&frame[..frame.len().min(bound)],
								"multipart/oversized: diagnostic first frame prefix only; incomplete",
								reserve,
							)?;
						}
						event(
							root,
							"rejected",
							"multipart/oversized compressed record; record lost",
						)?;
						continue;
					}
					match parser::decompress(m.get(0).unwrap(), bound) {
						Ok(v) => {
							if let Err(e) = q.push(&v) {
								event(root, "capture_failed", &e.to_string())?;
								return Err(e);
							}
						}
						Err(e) => {
							retain_rejected(root, m.get(0).unwrap(), &format!("{e:#}"), reserve)?;
						}
					}
				}
				_ => {
					event(
						root,
						"reconnect",
						"receive error or 120s silence; possible loss",
					)?;
					break;
				}
			}
		}
		tokio::time::sleep(Duration::from_secs(delay)).await;
		delay = (delay * 2).min(60);
	}
	Ok(())
}
async fn worker(
	root: &Path,
	url: &Option<String>,
	once: bool,
	replay: Option<u64>,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit = StorageLimit::load(root)?;
	guard.check(&limit)?;
	let scope = scope::Scope::load(root).context("configure-scope required before projection")?;
	let _guard = lock(root, "worker.lock")?;
	let queue = storage::Reader::open(root)?;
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
				_ = std::future::ready(()) => {}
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
		tokio::select! { _=&mut interrupted=>break, _=tokio::time::sleep(Duration::from_secs(1))=>{} }
	}
	Ok(())
}

async fn import(
	root: &Path,
	url: &Option<String>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit = StorageLimit::load(root)?;
	guard.check(&limit)?;
	a.validate(false)?;
	ensure!(
		matches!(
			a.kind.as_str(),
			"full" | "day" | "week" | "month" | "archive"
		),
		"unsupported artifact kind"
	);
	let _guard = lock(root, "import.lock")?;
	let scope = scope::Scope::load(root).context("configure-scope required before import")?;
	let p = download::verified(root, a)?;
	let scope_hash = scope.id();
	let progress_path = root
		.join("imports")
		.join(format!("{}-{scope_hash}.json", a.id()));
	let mut progress = Progress::load(&progress_path, &scope_hash)?;
	if progress.complete {
		if a.kind == "archive" && archive_commodity(a)? && progress.deferred > 0 {
			// Journals may now locate systems that were unknown on an earlier pass.
			progress = Progress {
				scope_hash,
				..Progress::default()
			};
		} else {
			update_coverage(root, a)?;
			return Ok(());
		}
	}
	budget::ensure_baseline(root, a)?;
	let mut connection = db(url).await?;
	let mut budget = budget::Monitor::load(root)?;
	budget.check(&mut connection).await?;
	let handle = tokio::runtime::Handle::current();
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
	let interrupted = Arc::new(AtomicBool::new(false));
	let stop = Arc::clone(&interrupted);
	let (observer, publisher) = write_timing::start(root, url.as_deref(), "import");
	let (observer, spansh_setup) = if kind == "archive" {
		(observer, None)
	} else {
		let pool = spansh::prefetch_pool(
			url.as_deref()
				.context("--database-url or DATABASE_URL required")?
				.parse()?,
		);
		let (writer, parser) = write_timing::share(observer);
		(writer, Some((parser, pool)))
	};
	let work = move || -> Result<()> {
		if let Some((observer, prefetch)) = spansh_setup {
			return spansh::Import {
				timing: spansh::Timing::default(),
				source: &p,
				encoding: &encoding,
				bound,
				scope: &scope,
				stop: &stop,
				artifact: &identity,
				checkpoint: &progress_path,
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
			);
		}
		let input_bytes = Cell::new(0);
		let source = BufReader::new(CountedInput {
			file: File::open(p)?,
			bytes: &input_bytes,
		});
		// All decoder reads, including raw artifacts, act on the counted input.
		let input = decode(source, &encoding)?;
		let mut reader = BufReader::new(InterruptibleInput { input, stop: &stop });
		let reporting = RefCell::new(&mut reporting);
		let mut durable = progress.clone();
		let mut durable_position = None;
		let mut publish = |p: &Progress| -> Result<()> {
			timed_checkpoint(|| atomic(&progress_path, p))?;
			durable = p.clone();
			durable_position = Some(input_bytes.get());
			handle.block_on(reporting.borrow_mut().publish(p, durable_position, false));
			Ok(())
		};
		let mut checkpoint = checkpoint::Cadence::new();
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
					progress.skipped_future_patches += report.skipped_future_patches;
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
		if result.is_ok() {
			progress.complete = true;
			return publish(&progress);
		}
		if result.as_ref().is_err_and(is_clean_import_stop) {
			if progress.ordinal > durable.ordinal {
				// The uncheckpointed prefix of archive observations already committed.
				timed_checkpoint(|| atomic(&progress_path, &progress))?;
				durable = progress;
				durable_position = Some(input_bytes.get());
			}
			handle.block_on(
				reporting
					.borrow_mut()
					.publish(&durable, durable_position, true),
			);
		}
		result.map(|_| ())
	};
	let mut task = tokio::task::spawn_blocking(move || observe_blocking(observer, work));
	let result = tokio::select! {
		result = &mut task => result,
		signal = tokio::signal::ctrl_c() => {
			if signal.is_ok() {
				interrupted.store(true, Ordering::Relaxed);
			}
			task.await
		}
	};
	publisher.finish().await;
	result??;
	update_coverage(root, a)?;
	Ok(())
}
fn timed_checkpoint(write: impl FnOnce() -> Result<()>) -> Result<()> {
	let start = Instant::now();
	let result = write();
	record(Phase::Checkpoint, start, &result, |_| 0);
	result
}

fn update_coverage(root: &Path, a: &Artifact) -> Result<()> {
	if a.kind != "archive" {
		let p = root.join("coverage.json");
		let old = if p.exists() {
			Some(load::<chrono::DateTime<chrono::Utc>>(&p)?)
		} else {
			None
		};
		if old.is_none_or(|t| t < a.coverage_end) {
			atomic(&p, &a.coverage_end)?;
		}
	}
	Ok(())
}
fn select(list: &[Artifact], covered: Option<chrono::DateTime<chrono::Utc>>) -> Result<&Artifact> {
	let selected = if let Some(t) = covered {
		list.iter()
			.filter(|a| {
				matches!(a.kind.as_str(), "day" | "week" | "month" | "full")
					&& (a.kind == "full" || a.coverage_start <= t)
					&& a.coverage_end > t
			})
			.min_by_key(|a| a.bytes)
	} else {
		list.iter()
			.filter(|a| a.kind == "full")
			.max_by_key(|a| a.coverage_end)
	};
	selected.context("no artifact covers the gap; provide a newer full baseline")
}
#[tokio::main]
async fn main() -> Result<()> {
	let c = Cli::parse();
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
		let scope = if c.root.join("scope.json").try_exists()? {
			serde_json::to_value(scope::Scope::load(&c.root)?)?
		} else {
			Value::Null
		};
		let detail = coverage::detail(&scope, coverage_detail)?;
		let id = reporting::rescan(
			&mut db(&c.database_url).await?,
			detail,
			statement_timeout_seconds,
		)
		.await?;
		println!("{}", json!({"snapshot_id":id}));
		return Ok(());
	}
	let guard = ResourceGuard {
		root: c.root.clone(),
		database_volume: c.database_volume.clone(),
		reserve: c.disk_reserve_bytes.unwrap_or(10737418240),
		reporting: report_config,
	};
	if matches!(c.command, Command::Init) {
		init(&c.root)?;
		println!("initialized {}", c.root.display());
		return Ok(());
	}
	ensure!(spool::exists(&c.root), "run init first");
	match c.command {
		Command::Init | Command::CoverageSnapshot { .. } => {}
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
			let mut report = budget::report(&c.root, &c.database_url).await?;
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
			retry_rejected(&c.root, &c.database_url, max_record_bytes, &guard).await?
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
			once,
		} => {
			ensure!(
				(3600..=604800).contains(&interval_seconds),
				"interval must be 3600..604800 seconds"
			);
			let _guard = lock(&c.root, "maintain.lock")?;
			loop {
				let cycle = maintenance_cycle(
					&c.root,
					&c.database_url,
					[&full_url, &day_url, &week_url, &month_url],
					reserve_bytes,
					max_record_bytes,
					allow_full,
					&guard,
				)
				.await;
				if once {
					match cycle {
						Ok(state) => {
							atomic(&c.root.join("maintenance.json"), &state)?;
							println!("{state}");
							break;
						}
						Err(e) => {
							atomic(
								&c.root.join("maintenance.json"),
								&json!({"at":chrono::Utc::now(),"error":format!("{e:#}")}),
							)?;
							return Err(e);
						}
					}
				}
				if cycle.as_ref().is_err_and(import_interrupted) {
					return cycle.map(|_| ());
				}
				let state = match cycle {
					Ok(v) => v,
					Err(e) => {
						json!({"at":chrono::Utc::now(),"error":format!("{e:#}"),"coverage":"partial; cycle failed, previous coverage retained"})
					}
				};
				atomic(&c.root.join("maintenance.json"), &state)?;
				println!("{state}");
				tokio::select! {_=tokio::signal::ctrl_c()=>break,_=tokio::time::sleep(Duration::from_secs(interval_seconds))=>{}}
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
					let url = archive_url(day, family);
					let start = day.and_hms_opt(0, 0, 0).unwrap().and_utc();
					let a = download::discover(Artifact {
						url,
						kind: "archive".into(),
						encoding: "bzip2".into(),
						bytes: 1,
						etag: "\"probe\"".into(),
						sha256: None,
						coverage_start: start,
						coverage_end: start + chrono::Duration::days(1),
					})
					.await?;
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
		Command::Adopt { manifest, input } => {
			let a: Artifact = load(&manifest)?;
			println!("{}", download::adopt(&c.root, &a, &input)?.display());
		}
		Command::Migrate => edda_galaxy::migrate(&mut db(&c.database_url).await?).await?,
		Command::Status => {
			for name in [
				"worker-state.json",
				"maintenance.json",
				"catch-up-state.json",
			] {
				if c.root.join(name).exists() {
					println!(
						"{}",
						json!({"state_file":name,"state":load::<Value>(&c.root.join(name))?})
					);
				}
			}
			let scope = scope::Scope::load_optional(&c.root)?;
			let scope_form = scope.as_ref().map(scope::Scope::form);
			let coverage = match scope {
				Some(scope::Scope::Box { .. }) => {
					"bounded axis-aligned box; partial published observations"
				}
				Some(scope::Scope::All { .. }) => "galaxy-wide; partial published observations",
				None => "scope unconfigured",
			};
			println!(
				"{}",
				json!({"scope":scope,"scope_form":scope_form,"coverage":coverage})
			);
			let queue = storage::Reader::open(&c.root)?;
			let ack = storage::ack(&c.root)?;
			let mut schemas = std::collections::BTreeMap::<String, u64>::new();
			for key in queue.pending_schemas(ack, 1000)? {
				*schemas.entry(key).or_default() += 1;
			}
			let count = |name: &str| -> Result<usize> {
				let p = c.root.join(name);
				if !p.exists() {
					return Ok(0);
				}
				Ok(fs::read_dir(p)?
					.filter_map(Result::ok)
					.filter(|e| {
						e.path()
							.extension()
							.is_some_and(|x| x == if name == "rejected" { "zlib" } else { "json" })
					})
					.count())
			};
			println!(
				"{}",
				json!({"pending_schema_sample_limit":1000,"pending_by_schema":schemas,"wire_rejected_retained":count("rejected")?,"projector_quarantine_files_including_sidecars":count("quarantine")?})
			);
			println!("{}", {
				let mut report = queue.summary(ack)?;
				report["free_bytes"] = json!(fs2::available_space(&c.root)?);
				report["loss"] =
					json!("PUB/SUB delivery is unacknowledged; see capture-events.jsonl");
				report
			});
			if c.database_url.is_some() {
				println!(
					"{}",
					edda_galaxy::status(&mut db(&c.database_url).await?).await?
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
				let mut connection = db(&c.database_url).await?;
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
		Command::Listen {
			endpoint,
			queue_bytes,
			reserve_bytes,
			max_record_bytes,
		} => {
			guarded_listen(
				&c.database_url,
				&c.root,
				&endpoint,
				queue_bytes,
				reserve_bytes,
				max_record_bytes,
			)
			.await?
		}
		Command::Worker { once, replay_from } => {
			let (observer, publisher) =
				write_timing::start(&c.root, c.database_url.as_deref(), "eddn");
			let result = observe(
				observer,
				worker(&c.root, &c.database_url, once, replay_from, &guard),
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
				download::fetch(&c.root, &a, reserve_bytes, false)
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
				&c.database_url,
				&load(&manifest)?,
				max_record_bytes,
				&guard,
			)
			.await?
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
			let covered = if c.root.join("coverage.json").exists() {
				Some(load(&c.root.join("coverage.json"))?)
			} else {
				None
			};
			if covered.is_some_and(|t| list.iter().all(|a| a.coverage_end <= t)) {
				println!("no newer snapshot");
				return Ok(());
			}
			let a = select(&list, covered)?;
			download::fetch(&c.root, a, reserve_bytes, false).await?;
			import(&c.root, &c.database_url, a, max_record_bytes, &guard).await?;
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
			for a in &list {
				download::fetch(&c.root, a, reserve_bytes, false).await?;
				import(&c.root, &c.database_url, a, max_record_bytes, &guard).await?;
			}
			let available_until = list.iter().map(|a| a.coverage_end).max();
			let listener: Value = load(&c.root.join("listener.json"))?;
			let state = json!({"requested_from":from,"requested_until":until,"processed_artifacts":list.len(),"available_until":available_until,"listener":listener,"coverage":"partial selected finalized archives; unfilled range after available_until to listener start/current day; source delivery and family completeness not guaranteed"});
			atomic(&c.root.join("catch-up-state.json"), &state)?;
			println!("{state}");
		}
		Command::Cleanup {
			apply,
			limit,
			older_than_seconds,
		} => {
			ensure!((1..=100000).contains(&limit), "limit must be 1..100000");
			let _guard = lock(&c.root, "worker.lock")?;
			let ack = storage::ack(&c.root)?;
			let count = storage::Reader::open(&c.root)?.cleanup(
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
			ensure!((1..=100000).contains(&limit), "limit must be 1..100000");
			println!(
				"{}",
				edda_galaxy::purge_superseded(
					&mut db(&c.database_url).await?,
					&before,
					limit,
					!apply
				)
				.await?
			);
		}
		Command::CompactBaseline { limit, apply } => {
			guard.check(&StorageLimit::load(&c.root)?)?;
			let mut connection = db(&c.database_url).await?;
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

fn retain_rejected(root: &Path, data: &[u8], error: &str, reserve: u64) -> Result<()> {
	use std::io::Write;
	let dir = root.join("rejected");
	fs::create_dir_all(&dir)?;
	let bytes = fs::read_dir(&dir)?.try_fold(0u64, |n, e| {
		Ok::<_, anyhow::Error>(n + e?.metadata()?.len())
	})?;
	ensure!(
		bytes.saturating_add(data.len() as u64) < 64 * 1024 * 1024,
		"LOSS RISK: wire rejection quarantine full; capture stopped"
	);
	ensure!(
		fs2::available_space(root)?
			>= reserve
				.saturating_add(data.len() as u64)
				.saturating_add(4096),
		"LOSS RISK: rejection disk reserve reached"
	);
	let name = format!("{}", chrono::Utc::now().timestamp_nanos_opt().unwrap());
	let p = dir.join(format!("{name}.zlib"));
	let mut f = fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&p)?;
	f.write_all(data)?;
	f.sync_all()?;
	storage::sync_dir(&dir)?;
	atomic(
		&p.with_extension("error.json"),
		&json!({"at":chrono::Utc::now(),"error":error,"compressed_bytes":data.len(),"schema":"unknown (decompression/JSON rejected)","retained":p}),
	)?;
	event(
		root,
		"rejected",
		&format!("{error}; retained {}", p.display()),
	)
}
async fn retry_rejected(
	root: &Path,
	url: &Option<String>,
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
		let v = match parser::decompress(&fs::read(&p)?, max) {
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

	fn a(kind: &str, start: &str, end: &str, bytes: u64) -> Artifact {
		Artifact {
			url: "https://example.test/dump".into(),
			bytes,
			sha256: None,
			etag: "\"v1\"".into(),
			encoding: "gzip".into(),
			kind: kind.into(),
			coverage_start: start.parse().unwrap(),
			coverage_end: end.parse().unwrap(),
		}
	}
	#[test]
	fn reconciliation_covers_gap() -> Result<()> {
		let list = vec![
			a("full", "2020-01-01T00:00:00Z", "2026-10-31T00:00:00Z", 100),
			a("day", "2026-10-30T00:00:00Z", "2026-10-31T00:00:00Z", 1),
			a("week", "2026-10-24T00:00:00Z", "2026-10-31T00:00:00Z", 7),
			a("month", "2026-10-01T00:00:00Z", "2026-10-31T00:00:00Z", 30),
		];
		assert_eq!(select(&list, None)?.kind, "full");
		for (t, k) in [
			("2026-10-30T12:00:00Z", "day"),
			("2026-10-25T00:00:00Z", "week"),
			("2026-10-10T00:00:00Z", "month"),
			("2026-09-01T00:00:00Z", "full"),
		] {
			assert_eq!(select(&list, Some(t.parse()?))?.kind, k);
		}
		assert!(select(&list[1..], Some("2026-09-01T00:00:00Z".parse()?)).is_err());
		Ok(())
	}
	#[test]
	fn rejected_wire_is_durable_and_bounded() -> Result<()> {
		let d = tempfile::tempdir()?;
		init(d.path())?;
		retain_rejected(d.path(), b"broken", "fixture", 0)?;
		assert_eq!(fs::read_dir(d.path().join("rejected"))?.count(), 2);
		assert!(retain_rejected(d.path(), b"x", "fixture", u64::MAX - 4096).is_err());
		Ok(())
	}
}

async fn maintenance_cycle(
	root: &Path,
	url: &Option<String>,
	urls: [&str; 4],
	reserve: u64,
	bound: usize,
	allow_full: bool,
	guard: &ResourceGuard,
) -> Result<Value> {
	let _guard = lock(root, "reconcile.lock")?;
	let mut list = Vec::new();
	for (url, kind) in urls.into_iter().zip(["full", "day", "week", "month"]) {
		let a = download::discover(Artifact {
			url: url.into(),
			kind: kind.into(),
			encoding: "gzip".into(),
			bytes: 1,
			etag: "\"probe\"".into(),
			sha256: None,
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::Utc::now(),
		})
		.await?;
		atomic(
			&root
				.join("artifacts")
				.join(format!("{}.discovered.json", a.id())),
			&a,
		)?;
		list.push(a);
	}
	let covered = if root.join("coverage.json").exists() {
		Some(load::<chrono::DateTime<chrono::Utc>>(
			&root.join("coverage.json"),
		)?)
	} else {
		None
	};
	if covered.is_some_and(|t| list.iter().all(|a| a.coverage_end <= t)) {
		return Ok(
			json!({"at":chrono::Utc::now(),"result":"no newer snapshot","coverage_end":covered}),
		);
	}
	let a = select(&list, covered.map(|t| t - chrono::Duration::hours(6)))?;
	ensure!(
		a.kind != "full" || allow_full,
		"full baseline required to cover gap; measure storage and pass --allow-full explicitly"
	);
	download::fetch(root, a, reserve, false).await?;
	import(root, url, a, bound, guard).await?;
	Ok(
		json!({"at":chrono::Utc::now(),"artifact":a.id(),"kind":a.kind,"coverage_end":a.coverage_end,"overlap_seconds":21600,"coverage":"partial published observations only; Last-Modified is a snapshot freshness proxy, not guaranteed source completeness"}),
	)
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
struct CountedInput<'a> {
	file: File,
	bytes: &'a Cell<u64>,
}
impl Read for CountedInput<'_> {
	fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
		let count = self.file.read(buffer)?;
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
			.downcast_ref::<std::io::Error>()
			.and_then(std::io::Error::get_ref)
			.is_some_and(|inner| inner.is::<ImportInterrupted>())
}

fn is_clean_import_stop(err: &anyhow::Error) -> bool {
	import_interrupted(err) || err.to_string().starts_with("RESOURCE STOP:")
}

fn decode<'a>(source: impl Read + 'a, encoding: &str) -> Result<Box<dyn Read + 'a>> {
	Ok(match encoding {
		"gzip" => Box::new(flate2::read::MultiGzDecoder::new(source)),
		"bzip2" => Box::new(bzip2::read::MultiBzDecoder::new(source)),
		"raw" => Box::new(source),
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
		let report = budget::report(root.path(), &None).await?;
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
		let error = budget::report(root.path(), &None).await.unwrap_err();
		assert!(format!("{error:#}").contains("below reserve"));
		Ok(())
	}
}

#[cfg(test)]
mod postgres_tests {
	use super::*;
	use std::io::Write;

	/// Owns its disposable database lifecycle; never reads DATABASE_URL.
	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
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
		let mut conn = db(&url).await?;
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
		anchor.bytes = 118495356573;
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
		import(root, &url, &a, 16777216, &guard).await?;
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
		import(root, &url, &a, 16777216, &guard).await?;
		let after: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.baseline_chunk")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(after, chunks);
		{
			let mut q = storage::Queue::open(root, u64::MAX, 0)?;
			q.push(&json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0.0.0"},"message":{"event":"FSDJump","timestamp":"2026-10-31T00:00:00Z","StarSystem":"Fixture 1","SystemAddress":1,"StarPos":[0,0,0]}}))?;
			q.push(&json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0"},"message":{"event":"FSDJump","timestamp":"invalid","SystemAddress":1,"StarPos":[0,0,0]}}))?;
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

		worker(root, &url, true, None, &guard).await?;
		let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM public.eddn_retry")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(attempts, 3);
		assert_eq!(storage::ack(root)?, 2);
		assert_eq!(
			storage::Reader::open(root)?.summary(2)?["quarantine_records"],
			1
		);
		worker(root, &url, true, Some(1), &guard).await?;
		let r = budget::report(root, &url).await?;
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
				+ actual as u64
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
		assert!(budget::background_check(root, &url).await.is_err());
		assert!(
			guarded_listen(&url, root, "tcp://127.0.0.1:1", 10000, 0, 1000)
				.await
				.is_err()
		);
		assert!(lock(root, "capture.lock").is_ok());
		assert!(worker(root, &url, true, None, &guard).await.is_err());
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
			let _owned_queue = storage::Queue::open(root, u64::MAX, 0)?;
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
			budgeted_capture(root, &url, Duration::from_millis(10), reader),
		)
		.await?;
		assert!(refused.is_err());
		assert!(lock(root, "capture.lock").is_ok());
		assert!(fs::read_to_string(root.join("capture-events.jsonl"))?.contains("combined budget"));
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
			let mut queue = storage::Queue::open(&capture_root, u64::MAX, 0)?;
			for _ in 0..750 {
				queue
					.push(&json!({"$schemaRef":"fixture/ignored","message":{"StarPos":[0,0,0]}}))?;
			}
			Ok(())
		});
		for _ in 0..8 {
			worker(root, &url, true, None, &guard).await?;
			if publisher.is_finished() {
				break;
			}
			tokio::task::yield_now().await;
		}
		publisher.await??;
		worker(root, &url, true, None, &guard).await?;
		assert_eq!(storage::ack(root)?, 752);
		// A finalized dedicated-schema archive must accept SystemName (not
		// StarSystem), preserve an outside prefix, and checkpoint only after EOF.
		let valid = json!({"$schemaRef":"https://eddn.edcd.io/schemas/fssallbodiesfound/1","header":{"gameversion":"4.0"},"message":{"event":"FSSAllBodiesFound","timestamp":"2026-10-30T12:00:00Z","SystemName":"Fixture 1","SystemAddress":1,"StarPos":[0,0,0],"Count":42}});
		let mut outside = valid.clone();
		outside["message"]["StarPos"] = json!([10000, 0, 0]);
		let mut encoded = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
		for v in [&outside, &valid] {
			serde_json::to_writer(&mut encoded, v)?;
			encoded.write_all(b"\n")?;
		}
		let compressed = encoded.finish()?;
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
		import(root, &url, &archive, 16777216, &guard).await?;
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

#[cfg(test)]
mod archive_order_tests {
	use super::*;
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
