//! Galaxy ingestion, Spansh preparation, and scheduled dump maintenance.
mod cli;
pub mod maintenance;
#[doc(hidden)]
pub use cli::run as run_cli;

mod budget;
mod capture_history;
mod checkpoint;
mod contribution;
mod coverage;
mod download;
mod eddn_outcomes;
pub mod eddn_status;
mod explorer_coverage;
mod explorer_tiles;
mod full_sync;
mod gaps;
mod import_hold;
mod import_progress;
mod live;
mod observations;
mod parser;
mod patience;
#[cfg(test)]
mod patience_tests;
mod performance;
pub use performance::report::SQL as PERFORMANCE_REPORT_SQL;
mod projection;
mod refusal;
mod replay;
mod reporting;
mod retirement;
mod scope;
mod spansh_chain;
#[cfg(test)]
mod spool_tests;
mod status;
mod store;
mod typed_import;
#[cfg(test)]
mod typed_tests;
use anyhow::{Context, Result, ensure};
use download::Artifact;
use edd_eddn::{
	outcomes::{Classification, Entry, Ledger},
	retention,
	retry::Outage,
	spool, storage,
};
use edd_galaxy::ArchiveNeeds;
use edd_galaxy::storage_limit::{self, CONFIG_FILE, DiskFloor, StorageLimit, check_space};
use edd_galaxy::write_timing::{Phase, observe_blocking, record, tick};
use patience::Patience;
use projection::Projection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spansh_chain::MonthMode;
use sqlx::Connection;
use std::{
	cell::Cell,
	fs,
	io::Read,
	path::{Path, PathBuf},
	sync::Arc,
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};
use storage::{atomic, load, lock};
#[cfg(test)]
use {
	clap::Parser,
	cli::{Cli, Command},
};

mod write_timing;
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
	/// Archive records that carry impossible data.
	#[serde(default)]
	implausible: u64,
	/// Archive records of a kind that the file is not for, which a writer cannot
	/// store. The archive files a message by its event, whatever its schema.
	#[serde(default)]
	foreign: u64,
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
	#[serde(default)]
	skipped_identical: u64,
	ordinal: u64,
	complete: bool,
	/// Another program merged the dump, so its observations are not measured.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	merged_elsewhere: bool,
	/// What a rolling dump has added up to `ordinal`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	contribution: Option<contribution::Measurement>,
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
fn configure_scope(root: &Path) -> Result<scope::Scope> {
	let _guard = lock(root, "scope.lock")?;
	if let Some(stored) = scope::Scope::load_optional(root)? {
		return Ok(stored);
	}
	scope::Scope::ALL.save(root)?;
	Ok(scope::Scope::ALL)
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
	let url = url.context("--database-url or DATABASE_URL required")?;
	let options = edd_pg_session::connect_options(Some(url))?;
	Ok(sqlx::PgConnection::connect_with(&options).await?)
}
/// The EDDN worker's connection commits asynchronously; `checkpoint::Worker`
/// flushes WAL with one synchronous commit before each ACK publication.
async fn projection_db(url: Option<&str>) -> Result<sqlx::PgConnection> {
	let mut connection = db(url).await?;
	sqlx::query("SELECT pg_catalog.set_config('synchronous_commit', 'off', false)")
		.execute(&mut connection)
		.await?;
	Ok(connection)
}
async fn guarded_listen(url: Option<String>, config: edd_eddn::Config) -> Result<()> {
	let mut signals = edd_eddn::ShutdownSignals::new()?;
	let root = config.spool_root.clone();
	let patience = config.storage_patience();
	// A refused lookup must not read as "no budget configured".
	let needs_budget = Outage::new("EDDN capture", patience)
		.retry(
			"reading the spool configuration",
			signals.recv(),
			async || {
				ensure!(spool::exists(&root)?, "run init first");
				let limit = StorageLimit::load(&root)?;
				Ok(limit.disk_floor.is_some()
					|| (url.is_some() && root.join(CONFIG_FILE).try_exists()?))
			},
		)
		.await?;
	let open = {
		let (max, reserve) = (config.queue_bytes, config.reserve_bytes);
		move |lock: &spool::CaptureLock| spool::Queue::open_locked(lock, max, reserve)
	};
	edd_eddn::Listener::new(config)?
		.with_admission(move |admit| async move {
			let reader = async {
				let _ = admit.send(());
				std::future::pending().await
			};
			if needs_budget {
				budgeted_capture(
					&root,
					url.as_deref(),
					Duration::from_secs(30),
					patience,
					reader,
				)
				.await
			} else {
				reader.await
			}
		})
		.run(open, async move || signals.recv().await)
		.await
}
/// Run `reader` while the combined budget admits capture. Inputs that cannot be
/// read for the moment are read again for up to `patience`. The spool itself checks free space before
/// every write meanwhile.
async fn budgeted_capture(
	root: &Path,
	url: Option<&str>,
	interval: Duration,
	patience: Duration,
	reader: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
	const READING: &str = "reading the combined budget";
	let mut outage =
		Outage::new("EDDN capture budget", patience).classify(budget::unreadable_for_now);
	// The caller stops the monitor by dropping it.
	let initial = outage
		.retry(READING, std::future::pending::<()>(), async || {
			budget::background_check(root, url).await
		})
		.await?;
	let monitor = async {
		let mut delay = budget::next_delay(&initial, interval);
		loop {
			tokio::time::sleep(delay).await;
			let r = outage
				.retry(READING, std::future::pending::<()>(), async || {
					budget::background_check(root, url).await
				})
				.await
				.context("combined budget")?;
			ensure!(
				r["mode"] == initial["mode"] && r["budget_mode"] == initial["budget_mode"],
				"capture budget mode changed during admission; operator restart required"
			);
			delay = budget::next_delay(&r, interval);
			eprintln!("capture budget: {r}");
		}
	};
	// The caller owns the capture lifecycle after admission.
	tokio::select! { r = reader => r, r = monitor => r }
}
/// The ledger entry for one processed message. An outcome this version does not
/// know is held, never assumed handled.
fn ledger_entry(
	message: &spool::Message,
	schema: Option<&str>,
	event: Option<&str>,
	report: &Value,
) -> Entry {
	let text = eddn_status::classification(report);
	let known = Classification::parse(&text);
	let reason = match known {
		Some(Classification::Rejected) => report["error"].as_str().map(str::to_owned),
		Some(Classification::Ignored) => report["report"]["report"]["reason"]
			.as_str()
			.map(str::to_owned),
		Some(_) => None,
		None => Some(format!("unknown outcome {text}")),
	};
	Entry {
		sequence: message.sequence,
		schema: schema.map(|schema| edd_galaxy::eddn_short_schema(schema).to_owned()),
		event: event.map(str::to_owned),
		classification: known.unwrap_or(Classification::Rejected),
		reason,
		bytes: message.payload.len() as u64,
		captured_at: message.captured_at,
		checksum: message.checksum,
	}
}
fn keep_rejected(
	quarantine: &mut edd_eddn::Quarantine,
	message: &spool::Message,
	report: &Value,
) -> Result<()> {
	if !quarantine.store(message.sequence, &message.payload, report)? {
		eprintln!(
			"message {} was rejected; its quarantine copy was skipped so capture is not delayed, and the message stays in the queue",
			message.sequence
		);
	}
	Ok(())
}
struct Projected {
	report: Value,
	observed: eddn_status::Observed,
	entry: Entry,
}
/// Another holder of a lock is not a storage failure that passes.
fn held(error: anyhow::Error) -> anyhow::Error {
	if storage::contended(&error) {
		anyhow::anyhow!("the lock is held by another process: {error:#}")
	} else {
		error
	}
}
/// Move the ACK back so projection resumes at `sequence`.
fn rewind(root: &Path, queue: &spool::Reader, sequence: u64) -> Result<u64> {
	ensure!(sequence > 0, "replay starts at sequence 1");
	// Deletion trusts the ACK, so it must not run while the ACK moves back.
	let _exclusive = retention::exclude(root).map_err(held)?;
	let ack = storage::ack(root)?;
	ensure!(
		sequence <= ack.saturating_add(1),
		"replay starts at or before sequence {}: the messages from there on are not projected yet",
		ack.saturating_add(1)
	);
	ensure!(
		queue.contains(sequence)?,
		"replay start unavailable (possibly cleaned)"
	);
	let ack = sequence - 1;
	atomic(&root.join("ack.json"), &ack)?;
	Ok(ack)
}
/// Moves the ACK back to `through` if it is ahead, so that the messages in
/// between are projected again. Returns how many at the start are deleted.
fn resume_after(root: &Path, queue: &spool::Reader, through: u64) -> Result<u64> {
	let ack = storage::ack(root)?;
	if ack <= through {
		return Ok(0);
	}
	match queue.next_retained(through + 1, ack)? {
		Some(next) => {
			rewind(root, queue, next)?;
			Ok(next - through - 1)
		}
		None => Ok(ack - through),
	}
}
const PAGE_BYTES: usize = 8 * 1024 * 1024;
const READING: &str = "reading the spool";
const BUDGET: &str = "checking the storage budget";
/// Everything a worker holds once it may project.
struct Started {
	limit: StorageLimit,
	intake: String,
	projection: Projection,
	budget: budget::Monitor,
	ack: u64,
	checkpoint: checkpoint::Worker,
	_lock: fs::File,
}
async fn start_worker(
	url: Option<&str>,
	replay: Option<u64>,
	policy: checkpoint::Policy,
	connections: &edd_eddn::Connections,
	guard: &ResourceGuard,
	queue: &patience::Queue,
	patience: &mut Patience,
) -> Result<Started> {
	let root = connections.root();
	let (limit, scope, held_lock) = patience
		.run("starting on the spool", async || {
			ensure!(spool::exists(root)?, "run init first");
			let limit = StorageLimit::load(root)?;
			guard.check(&limit)?;
			let scope = scope::Scope::load(root)?;
			let locked = lock(root, "worker.lock").map_err(held)?;
			queue.read(|_| Ok(()))?;
			Ok((limit, scope, locked))
		})
		.await?;
	let intake = scope.intake();
	let mut projection = Projection::open(url).await?;
	let position = projection.position().await?;
	let mut budget = patience
		.run(BUDGET, async || budget::Monitor::load(root))
		.await?;
	patience
		.run(BUDGET, async || budget.check(projection.connection()).await)
		.await?;
	let (ack, checkpoint) = patience
		.run("reading the ACK", async || {
			let ledger = Ledger::open(root)?;
			let ack = storage::ack(root)?;
			queue.read(|queue| ledger.check_queue(queue, ack))?;
			let deleted = queue.read(|queue| resume_after(root, queue, position))?;
			if deleted > 0 {
				eprintln!(
					"EDDN worker: {deleted} messages after {position} are no longer in the spool; fill-gaps or the next dumps have to replace them"
				);
			}
			let mut ack = storage::ack(root)?;
			if let Some(n) = replay {
				ack = queue.read(|queue| rewind(root, queue, n))?;
			}
			let checkpoint = checkpoint::Worker::open(root, intake.clone(), ack, policy)?;
			Ok((ack, checkpoint))
		})
		.await?;
	Ok(Started {
		limit,
		intake,
		projection,
		budget,
		ack,
		checkpoint: checkpoint
			.with_gate(patience.gate.clone())
			.closing(connections),
		_lock: held_lock,
	})
}
/// The messages from `from` on, without a gap between them.
fn next_page(queue: &spool::Reader, from: u64, through: u64) -> Result<Vec<spool::Message>> {
	let mut page = queue.page(from, through, projection::PAGE, PAGE_BYTES)?;
	let together = page
		.iter()
		.zip(from..)
		.take_while(|(message, sequence)| message.sequence == *sequence)
		.count();
	page.truncate(together);
	for message in &page {
		message.verify()?;
	}
	Ok(page)
}
/// Start the retention thread again if it ended.
fn revive(retention: &mut Option<retention::Running>) -> Result<()> {
	retention
		.as_mut()
		.map_or(Ok(()), retention::Running::revive)
}
/// Pass over handled messages that were deleted, from `n` on. Returns the last
/// one.
async fn skip_deleted(
	n: u64,
	through: u64,
	queue: &patience::Queue,
	checkpoint: &mut checkpoint::Worker,
	patience: &mut Patience,
) -> Result<u64> {
	patience
		.run(READING, async || {
			let next = queue.read(|queue| queue.next_retained(n, through))?;
			checkpoint.skip_deleted(n, next, through)
		})
		.await?
		.with_context(|| format!("queue sequence gap at {n}"))
}
#[expect(
	clippy::too_many_arguments,
	reason = "the CLI and the tests choose every part of one worker run"
)]
async fn worker(
	root: &Path,
	url: Option<&str>,
	once: bool,
	replay: Option<u64>,
	policy: checkpoint::Policy,
	retention: Option<retention::Policy>,
	guard: &ResourceGuard,
	patience: Patience,
) -> Result<()> {
	let connections = edd_eddn::Connections::new(root);
	let run = project_spool(
		&connections,
		url,
		once,
		replay,
		policy,
		retention,
		guard,
		patience,
	);
	// A lock this process cannot release would stop capture. Everything that is
	// not acknowledged yet is projected again after a restart.
	tokio::select! {
		biased;
		result = run => result,
		error = connections.watch() => Err(error.context(LockKept)),
	}
}
/// This process keeps a lock on the spool that only its end releases.
#[derive(Debug)]
struct LockKept;
impl std::fmt::Display for LockKept {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("the process has to start again")
	}
}
/// Whether only a new process can go on after an error of [`worker`].
fn is_final(error: &anyhow::Error) -> bool {
	error.is::<LockKept>() || error.is::<edd_eddn::retry::ExecutableGone>()
}
#[expect(
	clippy::too_many_arguments,
	clippy::too_many_lines,
	reason = "one loop keeps projection, durability and the ACK in their required order"
)]
async fn project_spool(
	connections: &edd_eddn::Connections,
	url: Option<&str>,
	once: bool,
	replay: Option<u64>,
	policy: checkpoint::Policy,
	retention: Option<retention::Policy>,
	guard: &ResourceGuard,
	mut patience: Patience,
) -> Result<()> {
	let root = connections.root();
	let queue = patience::Queue::new(connections, patience.gate.clone());
	let Started {
		limit,
		intake,
		mut projection,
		mut budget,
		mut ack,
		mut checkpoint,
		_lock,
	} = start_worker(
		url,
		replay,
		policy,
		connections,
		guard,
		&queue,
		&mut patience,
	)
	.await?;
	let quota = retention.map(|policy| policy.quota_bytes);
	// The worker lock is held and the ACK is where projection starts.
	let mut retention = retention
		.map(|policy| retention::Retention::sharing(connections, policy).spawn())
		.transpose()?;
	let mut quarantine = edd_eddn::Quarantine::sharing(connections);
	let mut status = eddn_status::Publisher::new(root, intake);
	let mut outcomes = eddn_outcomes::Outcomes::new(root, quota);
	let mut retry = replay::Retry::new();
	loop {
		let latest = patience
			.run(READING, async || {
				guard.check(&limit)?;
				queue.latest()
			})
			.await?;
		let through = latest.max(ack);
		while ack < through {
			revive(&mut retention)?;
			tokio::select! {
				biased;
				() = patience.interrupted() => {
					finish(projection.connection(), &mut checkpoint, &mut status, &mut outcomes, &queue, &mut patience).await?;
					ensure!(!once, "finite replay interrupted before its watermark; durable checkpoint retained");
					return Ok(());
				},
				() = std::future::ready(()) => {}
			}
			let n = ack.checked_add(1).context("queue sequence overflow")?;
			let page = patience
				.run(READING, async || {
					queue.read(|queue| next_page(queue, n, through))
				})
				.await?;
			if page.is_empty() {
				ack = skip_deleted(n, through, &queue, &mut checkpoint, &mut patience).await?;
				projection.set_position(ack).await?;
				checkpoint
					.publish_if_due(projection.connection(), &mut patience)
					.await?;
				continue;
			}
			patience
				.run(BUDGET, async || {
					guard.check(&limit)?;
					budget.check(projection.connection()).await
				})
				.await?;
			let messages: Vec<_> = page.iter().collect();
			let projected = projection
				.project(&mut quarantine, &messages, &mut patience)
				.await?;
			ack += projected.len() as u64;
			projection.set_position(ack).await?;
			for Projected {
				report,
				observed,
				entry,
			} in projected
			{
				checkpoint
					.watch_refusals(projection.connection(), &mut patience, &report)
					.await?;
				// Commits (asynchronous) and quarantine precede publication, which
				// flushes WAL synchronously before the ACK rename. A crash replays at
				// most the unpublished batch through canonical deduplication; raw
				// capture is unchanged. No ACK can cover an unprocessed, failed or
				// not-yet-durable record.
				status.observe(entry.sequence, observed, &report);
				checkpoint.completed(entry, report)?;
			}
			checkpoint
				.publish_if_due(projection.connection(), &mut patience)
				.await?;
			// The database status copies the ACK file only after its publication.
			status
				.publish(projection.connection(), checkpoint.durable(), |ack| {
					outcomes.sample(&queue, ack)
				})
				.await;
		}
		tick();
		revive(&mut retention)?;
		if once {
			// A worker that must restart leaves an open run undecided.
			if patience.check_executable().is_ok() {
				checkpoint.settle();
			}
			break;
		}
		checkpoint
			.publish_if_due(projection.connection(), &mut patience)
			.await?;
		status
			.publish(projection.connection(), checkpoint.durable(), |ack| {
				outcomes.sample(&queue, ack)
			})
			.await;
		if retry.due() {
			let shutdown = async {
				patience.interrupted().await;
				Ok(())
			};
			if retry.run(connections, url, guard, shutdown).await {
				break;
			}
		}
		tokio::select! { ()=patience.interrupted()=>break, ()=tokio::time::sleep(Duration::from_secs(1))=>{} }
	}
	// A finite drain and a graceful interrupt both publish the completed tail.
	finish(
		projection.connection(),
		&mut checkpoint,
		&mut status,
		&mut outcomes,
		&queue,
		&mut patience,
	)
	.await
}
/// Publish the completed work. An error if the worker ends because only a
/// restart helps.
async fn finish(
	connection: &mut sqlx::PgConnection,
	checkpoint: &mut checkpoint::Worker,
	status: &mut eddn_status::Publisher,
	outcomes: &mut eddn_outcomes::Outcomes,
	queue: &patience::Queue,
	patience: &mut Patience,
) -> Result<()> {
	checkpoint.publish(connection, patience).await?;
	status
		.publish_final(connection, checkpoint.durable(), |ack| {
			outcomes.sample(queue, ack)
		})
		.await;
	patience.check_executable()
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
	finish_work(work, &stop, shutdown, "Import", guard.hosted).await
}

async fn finish_import<T>(
	work: impl Future<Output = Result<T>>,
	stop: &AtomicBool,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(bool, T)> {
	finish_work(work, stop, shutdown, "Import", false).await
}

async fn interruptible_blocking<T: Send + 'static>(
	shutdown: impl Future<Output = std::io::Result<()>>,
	task: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
) -> Result<T> {
	interruptible_artifact(shutdown, task, false).await
}

async fn interruptible_artifact<T: Send + 'static>(
	shutdown: impl Future<Output = std::io::Result<()>>,
	task: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
	hosted: bool,
) -> Result<T> {
	let stop = Arc::new(AtomicBool::new(false));
	let worker_stop = Arc::clone(&stop);
	let work = async { tokio::task::spawn_blocking(move || task(&worker_stop)).await? };
	let (stopped, value) = finish_work(work, &stop, shutdown, "Artifact operation", hosted).await?;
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
	hosted: bool,
) -> Result<(bool, T)> {
	const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(30);
	tokio::pin!(work);
	tokio::select! {
		biased;
		signal = shutdown => {
			stop.store(true, Ordering::Relaxed);
			eprintln!("{operation} shutdown requested; waiting for active work");
			let result = if hosted {
				work.await
			} else if let Ok(result) = tokio::time::timeout(SHUTDOWN_DEADLINE, work).await {
				result
			} else {
				eprintln!("{operation} shutdown timed out after 30 seconds; resume from the last published checkpoint");
				// Dropping the runtime would wait for the blocking worker.
				std::process::exit(124);
			};
			signal?;
			result.map(|outcome| (true, outcome))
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
	let scope = scope::Scope::load(root)?;
	let scope_hash = scope.intake();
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
	let mut writer = projection::writer(db(url).await?).await?;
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
		if a.kind == "archive"
			&& archive_needs(a)? != ArchiveNeeds::Nothing
			&& progress.deferred > 0
		{
			// Other files may now have stored what was unknown on an earlier pass.
			progress = Progress {
				scope_hash: scope_hash.clone(),
				..Progress::default()
			};
		} else {
			if a.kind != "archive" {
				spansh_chain::record(root, a, &progress, month_mode)?;
				typed_import::set_merged(&mut writer, a).await?;
			}
			return Ok(ArchiveImport::default());
		}
	}
	if a.kind != "archive" && typed_import::is_merged(&mut writer, a).await? {
		eprintln!("{} is already in the galaxy tables", a.url);
		progress.merged_elsewhere = true;
		progress.complete = true;
		atomic(&progress_path, &progress)?;
		spansh_chain::record(root, a, &progress, month_mode)?;
		return Ok(ArchiveImport::default());
	}
	budget::ensure_import(root, a)?;
	let mut budget = budget::Monitor::load(root)?;
	budget.check(writer.connection()).await?;
	if a.kind != "archive" {
		spansh_chain::record(root, a, &progress, month_mode)?;
	}
	let handle = tokio::runtime::Handle::current();
	let coverage_source = a.clone();
	let guard = guard.clone();
	let detail = coverage::detail(guard.reporting.coverage_detail)?;
	let reporting = reporting::Import::open(
		root,
		url,
		guard.reporting.clone(),
		a.id(),
		a.bytes,
		detail,
		&progress,
	)
	.await;
	check_import_interrupt(&stop)?;
	let (observer, publisher) = write_timing::start(root, url, "import", guard.fence.clone());
	let work = move || -> Result<ArchiveImport> {
		let checkpoint = local_checkpoint.then_some(&*progress_path);
		let outcome = typed_import::Import {
			artifact: &coverage_source,
			data: &artifact,
			bound,
			stop: &stop,
			guard: &guard,
			limit: &limit,
			checkpoint,
			handle: &handle,
			writer,
			budget,
			reporting,
		}
		.run(progress)?;
		if let Some(path) = checkpoint
			&& coverage_source.kind != "archive"
		{
			let progress = Progress::load(path, &scope_hash)?;
			spansh_chain::record(&guard.root, &coverage_source, &progress, month_mode)?;
		}
		Ok(outcome)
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
	let mut writer = projection::writer(db(url).await?).await?;
	for e in fs::read_dir(root.join("rejected"))? {
		let p = e?.path();
		if p.extension().is_none_or(|x| x != "zlib") || p.with_extension("projected.json").exists()
		{
			continue;
		}
		ensure!(p.metadata()?.len() <= max as u64, "compressed record bound");
		let v = match edd_eddn::decompress(&fs::read(&p)?, max) {
			Ok(v) => v,
			Err(e) => {
				eprintln!("still rejected {}: {e:#}", p.display());
				continue;
			}
		};
		guard.check(&limit)?;
		let outcomes = writer
			.each(&[serde_json::to_vec(&v)?], edd_galaxy_model::eddn::read)
			.await?
			.1;
		let (outcome, reason) = projection::classify(&outcomes[0]);
		if outcome.held() {
			let reason = reason.unwrap_or(outcome.as_str());
			eprintln!("still rejected {}: {reason}", p.display());
			continue;
		}
		atomic(
			&p.with_extension("projected.json"),
			&json!({"schema":v["$schemaRef"],
				"report":{"report":{"classification":outcome.as_str(),"reason":reason}}}),
		)?;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use scope::Scope;

	#[test]
	fn configure_scope_takes_only_the_whole_galaxy() -> Result<()> {
		let parse = |arguments: &[&str]| {
			Cli::try_parse_from([&["sync", "configure-scope"], arguments].concat())
		};
		assert!(parse(&[]).is_err());
		assert!(parse(&["--all", "--half-extent-ly", "300"]).is_err());
		parse(&["--all"])?;

		let root = tempfile::tempdir()?;
		for _ in 0..2 {
			assert_eq!(configure_scope(root.path())?, Scope::ALL);
			assert_eq!(Scope::load(root.path())?, Scope::ALL);
		}
		Ok(())
	}

	#[test]
	fn checkpoints_refuse_cross_scope_resume() -> Result<()> {
		let root = tempfile::tempdir()?;
		let (old, typed) = (Scope::ALL.id(), Scope::ALL.intake());
		for (saved, other) in [(&old, &typed), (&typed, &old)] {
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

#[derive(Clone)]
struct ResourceGuard {
	root: PathBuf,
	database_volume: Option<PathBuf>,
	reserve: u64,
	reporting: reporting::Config,
	fence: Option<maintenance::Fence>,
	hosted: bool,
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

/// The message family of an archive, from its file name.
fn archive_family(a: &Artifact) -> Result<String> {
	let url = reqwest::Url::parse(&a.url)?;
	let file = url
		.path_segments()
		.and_then(|mut s| s.next_back())
		.context("archive filename required")?;
	Ok(file.split('-').next().unwrap_or_default().to_owned())
}
fn archive_needs(a: &Artifact) -> Result<ArchiveNeeds> {
	let family = archive_family(a)?;
	let needs = edd_galaxy::archive_family_needs(&family);
	ensure!(
		needs != ArchiveNeeds::Nothing || family.starts_with("Journal."),
		"unsupported archive family: {}",
		a.url
	);
	Ok(needs)
}
fn order_archives(list: &mut [Artifact]) -> Result<()> {
	for a in list.iter() {
		archive_needs(a)?;
	}
	// Across ALL dates, establish identity/location before any family without
	// positions, and carriers before the families that only name one.
	list.sort_by(|a, b| {
		(archive_needs(a).unwrap(), a.coverage_start, &a.url, &a.etag).cmp(&(
			archive_needs(b).unwrap(),
			b.coverage_start,
			&b.url,
			&b.etag,
		))
	});
	Ok(())
}

const ARCHIVES: &str = "https://edgalaxydata.space/EDDN";

fn archive_url(day: chrono::NaiveDate, family: &str) -> String {
	archive_url_in(ARCHIVES, day, family)
}
fn archive_url_in(base: &str, day: chrono::NaiveDate, family: &str) -> String {
	format!("{base}/{}/{family}-{day}.jsonl.bz2", day.format("%Y-%m"))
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
		let mut r = std::io::BufReader::new(decode(Cursor::new(b.clone()), "bzip2")?);
		assert_eq!(
			parser::lines(&mut r, 1024, |_, v| {
				assert_eq!(v["message"]["stations"][0], 2);
				Ok(())
			})?,
			1
		);
		let mut r =
			std::io::BufReader::new(decode(Cursor::new(b[..b.len() - 6].to_vec()), "bzip2")?);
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
			fence: None,
			hosted: false,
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
			fence: None,
			hosted: false,
		};
		assert!(guard.storage_limit(None, true, Some(1)).is_err());
		guard.database_volume = Some(root.path().into());
		assert!(guard.storage_limit(None, true, None).is_err());
		assert!(guard.storage_limit(None, true, Some(0)).is_err());

		let args = [
			"edd-galaxy-sync",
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
	use crate::typed_tests::{Fixture, jump};
	#[cfg(unix)]
	use crate::{
		maintenance::cycle::{MaintenancePolicy, MaintenanceSnapshot, maintain_snapshot},
		typed_tests::{address, record},
	};
	use edd_test_support::IsolatedPostgres;
	#[cfg(unix)]
	use std::fs::File;

	#[cfg(unix)]
	#[tokio::test]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	#[expect(
		clippy::too_many_lines,
		reason = "one fixture proves signal handling and checkpoint publication in order"
	)]
	async fn maintenance_sigterm_checkpoint() -> Result<()> {
		const FIXTURE_CHILD: &str = "EDDINGTON_MAINTENANCE_SIGNAL_FIXTURE_CHILD";
		const WAIT: Duration = Duration::from_secs(90);
		let Ok(fixture_url) = std::env::var(FIXTURE_CHILD) else {
			let mut pg = IsolatedPostgres::start().await?;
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
				.is_some_and(|name| name.starts_with("edd_test_"))
				&& socket.file_name().is_some_and(|name| name == "s")
				&& fixture_root.parent() == Some(Path::new("/tmp").canonicalize()?.as_path())
				&& fixture_root
					.file_name()
					.is_some_and(|name| name.to_string_lossy().starts_with("edd-pg-")),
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
		store::migrate(&mut db).await?;
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		init(root)?;
		configure_scope(root)?;
		let source = root.join("fixture.json.gz");
		let mut encoder =
			flate2::write::GzEncoder::new(File::create(&source)?, flate2::Compression::fast());
		let records: Vec<_> = (1..=2_500)
			.map(|number| record(number, "2025-01-01T00:00:00Z", 1_000))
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
			fence: None,
			hosted: false,
		};
		// The second of three merges waits here.
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"CREATE FUNCTION public.maintenance_gate() RETURNS trigger LANGUAGE plpgsql AS $$
				BEGIN PERFORM pg_advisory_xact_lock(144); RETURN NEW; END $$;
			CREATE TRIGGER maintenance_gate BEFORE INSERT ON galaxy.system FOR EACH ROW
				WHEN (NEW.address = {}) EXECUTE FUNCTION public.maintenance_gate();
			SELECT pg_advisory_lock(144)",
			address(1_500)
		)))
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
		let committed: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
			.fetch_one(&mut db)
			.await?;
		let path = root.join("imports").join(format!(
			"{}-{}.json",
			artifact.id(),
			scope::Scope::ALL.intake()
		));
		let progress: Progress = load(&path)?;
		assert_eq!((progress.ordinal, committed), (2_000, 2_000));
		assert!(!progress.complete);
		Ok(())
	}

	/// Merges commit without waiting for the disk, so the ACK has to.
	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn the_worker_flushes_the_wal_before_it_acknowledges() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut fixture = Fixture::start(&pg).await?;
		sqlx::raw_sql(
			"CREATE TABLE public.mark (
				lsn pg_lsn DEFAULT pg_current_wal_insert_lsn(),
				mode text DEFAULT current_setting('synchronous_commit'));
			CREATE FUNCTION public.mark() RETURNS trigger LANGUAGE plpgsql AS $$
				BEGIN INSERT INTO public.mark DEFAULT VALUES; RETURN NEW; END $$;
			CREATE TRIGGER mark BEFORE INSERT ON galaxy.system
				FOR EACH ROW EXECUTE FUNCTION public.mark()",
		)
		.execute(&mut fixture.db)
		.await?;
		for number in 1..=3 {
			fixture.push(&jump(number, "2026-12-10T12:00:00Z", 1_000))?;
			fixture.drain().await?;
			assert_eq!(storage::ack(fixture.root())?, number);
			let state: Value = load(&fixture.root().join("worker-state.json"))?;
			assert_eq!(state["processed_through"], number);
			let flushed = state["wal_flushed_lsn"]
				.as_str()
				.context("WAL flush position")?;
			let (marks, is_covered): (i64, bool) = sqlx::query_as(
				"SELECT count(*), bool_and(mode = 'off' AND lsn < $1::pg_lsn
					AND $1::pg_lsn <= pg_current_wal_flush_lsn()) FROM public.mark",
			)
			.bind(flushed)
			.fetch_one(&mut fixture.db)
			.await?;
			assert_eq!((u64::try_from(marks)?, is_covered), (number, true));
		}
		drop(fixture);
		pg.stop().await
	}

	/// A backend writes WAL for its own transaction only when its commit waits
	/// for a flush; asynchronous commits leave the write to the WAL writer.
	/// Counting client-backend WAL writes (PostgreSQL 18+ `pg_stat_io`) across
	/// [`checkpoint::flush_wal`] therefore distinguishes a real synchronous
	/// barrier from one PostgreSQL silently commits asynchronously, which the
	/// flush-position comparison alone cannot do reliably.
	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn flush_wal_makes_the_backend_flush_wal_itself() -> Result<()> {
		// Statistics reach shared memory when the backend goes idle after a
		// forced flush; each read runs as a separate statement afterwards.
		async fn backend_wal_writes(conn: &mut sqlx::PgConnection) -> Result<i64> {
			sqlx::query("SELECT pg_catalog.pg_stat_force_next_flush()")
				.execute(&mut *conn)
				.await?;
			Ok(sqlx::query_scalar(
				"SELECT COALESCE(sum(writes), 0)::bigint FROM pg_catalog.pg_stat_io \
				 WHERE backend_type = 'client backend' AND object = 'wal'",
			)
			.fetch_one(&mut *conn)
			.await?)
		}
		let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
		let database = pg.create_database().await?;
		let mut conn = database.connect().await?;
		let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::int")
			.fetch_one(&mut conn)
			.await?;
		if version < 180_000 {
			eprintln!("skipped: WAL rows in pg_stat_io need PostgreSQL 18 (server {version})");
			return Ok(());
		}
		sqlx::raw_sql("CREATE TABLE public.async_mark(n int); SET synchronous_commit = off;")
			.execute(&mut conn)
			.await?;
		let start = backend_wal_writes(&mut conn).await?;
		// Control: asynchronous commits, with and without WAL, are not flushed
		// by this backend, so the counter can tell the two cases apart.
		for _ in 0..3 {
			sqlx::query("INSERT INTO public.async_mark VALUES (1)")
				.execute(&mut conn)
				.await?;
			let mut tx = conn.begin().await?;
			sqlx::query("SELECT pg_catalog.pg_current_xact_id()")
				.execute(&mut *tx)
				.await?;
			tx.commit().await?;
		}
		let after_async = backend_wal_writes(&mut conn).await?;
		assert_eq!(
			after_async, start,
			"asynchronous commits wrote WAL from the backend"
		);
		for round in 1..=3 {
			let before = backend_wal_writes(&mut conn).await?;
			let _flushed = checkpoint::flush_wal(&mut conn).await?;
			let after = backend_wal_writes(&mut conn).await?;
			assert!(
				after > before,
				"barrier {round} did not flush WAL from the backend ({before} -> {after})"
			);
		}
		let mode: String = sqlx::query_scalar("SHOW synchronous_commit")
			.fetch_one(&mut conn)
			.await?;
		assert_eq!(
			mode, "off",
			"the barrier's setting must stay transaction-local"
		);
		Ok(())
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn a_full_budget_stops_capture_and_merging() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut fixture = Fixture::start(&pg).await?;
		let root = fixture.root().to_owned();
		let url = Some(fixture.url.clone());
		let source = root.join("source.gz");
		fs::write(&source, [0; 4096])?;
		let anchor = budget::tests::anchor(118_495_356_573);
		let configure = |margin| {
			let source = Some(source.clone());
			budget::configure(
				&root,
				&anchor,
				vec![],
				margin,
				source,
				StorageLimit::default(),
			)
		};
		configure(0)?;
		fixture.push(&jump(1, "2026-12-10T12:00:00Z", 1_000))?;
		fixture.drain().await?;

		let report = budget::report(&root, url.as_deref()).await?;
		let schemas = fixture
			.count(
				"SELECT sum(pg_total_relation_size(oid))::bigint FROM pg_class
				WHERE relkind IN ('r', 'm')
					AND relnamespace IN ('edda_galaxy'::regnamespace, 'galaxy'::regnamespace)",
			)
			.await?;
		assert_eq!(report["schema_total_bytes"], schemas);
		let bytes = |field: &str| report[field].as_u64().context("bytes");
		let reserved = bytes("source_remaining_reserved_bytes")?;
		assert_eq!(reserved, anchor.bytes - 4096);
		assert_eq!(
			bytes("accounted_total_bytes")?,
			bytes("filesystem_allocated_bytes")? + reserved + u64::try_from(schemas)?
		);

		configure(u64::MAX / 2)?;
		fixture.push(&jump(2, "2026-12-10T12:00:00Z", 1_000))?;
		assert!(
			budget::Monitor::load(&root)?
				.check(&mut fixture.db)
				.await
				.is_err()
		);
		assert!(
			budget::background_check(&root, url.as_deref())
				.await
				.is_err()
		);
		assert!(
			guarded_listen(
				url.clone(),
				edd_eddn::Config {
					spool_root: root.clone(),
					endpoint: "tcp://127.0.0.1:1".into(),
					queue_bytes: 10_000,
					reserve_bytes: 0,
					max_record_bytes: 1000,
					..Default::default()
				},
			)
			.await
			.is_err()
		);
		assert!(lock(&root, "capture.lock").is_ok());
		assert!(fixture.drain().await.is_err());
		assert_eq!(storage::ack(&root)?, 1);

		// The budget fills up while capture runs.
		configure(0)?;
		let reader = async {
			let _owned_queue = spool::Queue::open(&root, u64::MAX, 0)?;
			configure(u64::MAX / 2)?;
			std::future::pending::<Result<()>>().await
		};
		let refused = tokio::time::timeout(
			Duration::from_secs(5),
			budgeted_capture(
				&root,
				url.as_deref(),
				Duration::from_millis(10),
				Duration::from_secs(60),
				reader,
			),
		)
		.await?;
		assert!(format!("{:#}", refused.unwrap_err()).contains("combined budget"));
		assert!(lock(&root, "capture.lock").is_ok());

		configure(0)?;
		fixture.drain().await?;
		assert_eq!(storage::ack(&root)?, 2);
		drop(fixture);
		pg.stop().await
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn every_message_gets_an_outcome_while_others_arrive() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut fixture = Fixture::start(&pg).await?;
		let root = fixture.root().to_owned();
		fixture.push(&jump(1, "2026-12-10T12:00:00Z", 1_000))?;
		fixture.push(&jump(1, "invalid", 1_000))?;
		// A failed status write is logged and never stops projection.
		let rename = async |db: &mut sqlx::PgConnection, from: &str, to: &str| {
			let sql = format!("ALTER TABLE edda_galaxy.{from} RENAME TO {to}");
			sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(db).await
		};
		rename(&mut fixture.db, "eddn_worker_status", "hidden").await?;
		fixture.drain().await?;
		rename(&mut fixture.db, "hidden", "eddn_worker_status").await?;
		assert_eq!(storage::ack(&root)?, 2);
		assert!(matches!(
			spool::Reader::open(&root)?.summary(2)?,
			spool::QueueSummary::Sqlite {
				quarantine_records: 1,
				..
			}
		));

		let capture_root = root.clone();
		let publisher = tokio::task::spawn_blocking(move || -> Result<()> {
			let mut queue = spool::Queue::open(&capture_root, u64::MAX, 0)?;
			for _ in 0..750 {
				queue.push_batch(&[spool::Record::encode(
					&typed_tests::envelope("fixture/1", &json!({"StarPos":[0,0,0]})),
					std::time::SystemTime::now(),
				)?])?;
			}
			Ok(())
		});
		while !publisher.is_finished() {
			fixture.drain().await?;
		}
		publisher.await??;
		fixture.drain().await?;
		assert_eq!(storage::ack(&root)?, 752);
		// Every acknowledged message has an outcome; only the first was merged.
		let ledger = Ledger::open(&root)?;
		assert_eq!(ledger.unrecorded(1, 752)?, 0);
		let totals = ledger.totals()?;
		assert_eq!((totals.held, totals.counts["rejected"]), (751, 1));
		assert_eq!(totals.counts["unsupported_schema"], 750);
		// The database copy matches the published ACK and keeps a bounded tail.
		let canonical = root.canonicalize()?.into_os_string().into_string().unwrap();
		let recorded: (i64, i64) = sqlx::query_as(
			"SELECT ack, captured_through FROM edda_galaxy.eddn_worker_status
			WHERE host = $1 AND root = $2",
		)
		.bind(eddn_status::worker_host())
		.bind(&canonical)
		.fetch_one(&mut fixture.db)
		.await?;
		assert_eq!(recorded, (752, 752));
		let (rows, first, last, classification): (i64, i64, i64, String) = sqlx::query_as(
			"SELECT count(*), min(sequence), max(sequence), min(classification)
			FROM edda_galaxy.eddn_recent_outcome WHERE host = $1 AND root = $2",
		)
		.bind(eddn_status::worker_host())
		.bind(&canonical)
		.fetch_one(&mut fixture.db)
		.await?;
		let retained = i64::try_from(eddn_status::RECENT_OUTCOMES)?;
		assert_eq!((rows, first, last), (retained, 753 - retained, 752));
		assert_eq!(classification, "unsupported_schema");
		drop(fixture);
		pg.stop().await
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
			make("Outfitting", "2026-10-28")?,
			make("Outfitting3", "2026-10-28")?,
			make("CAPI.FCMaterials", "2026-10-27")?,
			make("Journal.FCMaterials", "2026-10-27")?,
			make("Journal.FSDJump", "2026-10-29")?,
		];
		order_archives(&mut list)?;
		let needs: Vec<_> = list.iter().map(|a| archive_needs(a).unwrap()).collect();
		let (nothing, systems, carriers) = (
			ArchiveNeeds::Nothing,
			ArchiveNeeds::Systems,
			ArchiveNeeds::Carriers,
		);
		assert_eq!(
			needs,
			[
				nothing, nothing, systems, systems, systems, systems, carriers, carriers
			]
		);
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
	let Command::DiscoverArchives { families, .. } = cli.command else {
		panic!("expected archive discovery");
	};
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

#[cfg(test)]
#[test]
fn a_replay_never_moves_the_ack_forward() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	init(root)?;
	let mut queue = spool::Queue::open(root, u64::MAX, 0)?;
	for _ in 0..5 {
		queue.push_batch(&[spool::Record::encode(
			&json!({}),
			std::time::SystemTime::now(),
		)?])?;
	}
	atomic(&root.join("ack.json"), &2u64)?;
	let reader = spool::Reader::open(root)?;
	for refused in [0, 4, 5, 6] {
		assert!(rewind(root, &reader, refused).is_err(), "{refused}");
		assert_eq!(storage::ack(root)?, 2);
	}
	assert_eq!(rewind(root, &reader, 3)?, 2);
	assert_eq!(rewind(root, &reader, 1)?, 0);
	assert_eq!(storage::ack(root)?, 0);
	Ok(())
}

#[cfg(test)]
#[test]
fn worker_checkpoint_flags_default_to_the_policy_and_override_it() {
	let parse = |extra: &[&str]| {
		let cli = Cli::try_parse_from(["edd-galaxy-sync", "worker"].iter().chain(extra))?;
		let Command::Worker {
			checkpoint_records,
			checkpoint_seconds,
			..
		} = cli.command
		else {
			panic!("expected worker");
		};
		Ok::<_, clap::Error>((checkpoint_records, checkpoint_seconds))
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
	assert!(parse(&["--checkpoint-records", "0"]).is_err());
	assert!(parse(&["--checkpoint-seconds", "0"]).is_err());
}
