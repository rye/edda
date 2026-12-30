//! Scheduled Spansh maintenance shared by the CLI and service hosts.

pub(crate) mod cycle;
mod dumps;
mod requests;
pub(crate) mod tiles;
mod turns;

use crate::{
	artifact_kind::ArtifactKind,
	database::{self, Connection, Fence, Lost, TTL, maintenance as stored},
	gaps,
	guard::ResourceGuard,
	interrupt::is_clean_import_stop,
	live, parser, performance, reporting,
	retirement::Retirement,
	scope,
	spansh_chain::{self, MonthMode},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use cycle::{
	MaintenancePolicy, maintain_snapshot, maintenance_error, prepare_request, prepare_snapshot,
};
use edd_eddn::{
	spool,
	storage::{atomic, lock},
};
use futures_util::FutureExt;
pub(crate) use requests::Outcome;
#[cfg(test)]
pub(crate) use requests::Reason;
use requests::{Change, Requests};
use serde::Deserialize;
use serde_json::Value;
use std::{
	convert::Infallible,
	panic::AssertUnwindSafe,
	path::{Path, PathBuf},
	time::Duration,
};
use tiles::Tiles;
use tokio::{runtime::Handle, time::MissedTickBehavior};
use turns::Turns;

const RETRY: Duration = Duration::from_secs(5);
/// Often enough for the dashboard, whose feed repeats a sample for longer.
const SHOW_RECEIVED: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
/// Tests never reach the real site, whatever they forget to set.
const DUMPS: &str = if cfg!(test) {
	"http://127.0.0.1:1"
} else {
	"https://downloads.spansh.co.uk"
};
const RENEW: Duration = Duration::from_secs(TTL.unsigned_abs() / 3);

/// Opt-in maintenance settings. The root holds local artifacts and checkpoints.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is an independent switch of the settings file"
)]
pub struct Settings {
	pub root: PathBuf,
	pub full_url: String,
	pub day_url: String,
	pub week_url: String,
	pub month_url: String,
	pub interval_seconds: u64,
	pub reserve_bytes: u64,
	pub max_record_bytes: usize,
	pub allow_full: bool,
	pub bootstrap_month: bool,
	/// Fill recorded capture gaps from public EDDN archives after each dump cycle.
	pub fill_gaps: bool,
	pub retain_completed_per_tier: usize,
	pub allow_loopback_http: bool,
}

impl Default for Settings {
	fn default() -> Self {
		Self {
			root: PathBuf::new(),
			full_url: format!("{DUMPS}/galaxy.json.gz"),
			day_url: format!("{DUMPS}/galaxy_1day.json.gz"),
			week_url: format!("{DUMPS}/galaxy_7days.json.gz"),
			month_url: format!("{DUMPS}/galaxy_1month.json.gz"),
			interval_seconds: 21_600,
			reserve_bytes: 10_737_418_240,
			max_record_bytes: 16_777_216,
			allow_full: false,
			bootstrap_month: false,
			fill_gaps: false,
			retain_completed_per_tier: 1,
			allow_loopback_http: false,
		}
	}
}

impl Settings {
	/// Resolve a configured root relative to its TOML file.
	#[must_use]
	pub fn rebased(mut self, directory: &Path) -> Self {
		if !self.root.as_os_str().is_empty() {
			self.root = directory.join(&self.root);
		}
		self
	}

	/// Check settings that do not depend on the root or database.
	///
	/// # Errors
	/// Returns an error if the interval, retention, root, tier policy or record bound is
	/// invalid.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			(3600..=604_800).contains(&self.interval_seconds),
			"interval must be 3600..604800 seconds"
		);
		ensure!(
			self.retain_completed_per_tier > 0,
			"retain at least one completed artifact per tier"
		);
		ensure!(
			!self.root.as_os_str().is_empty(),
			"configure the maintenance root"
		);
		ensure!(
			!self.bootstrap_month || !self.allow_full,
			"month bootstrap and full snapshot download are mutually exclusive"
		);
		parser::check_record_bound(self.max_record_bytes).context("max_record_bytes")
	}
}

/// A maintenance host's settings and writer connection.
pub struct Config {
	settings: Settings,
	database_url: Option<String>,
	guard: ResourceGuard,
	invocation: Invocation,
	archives: gaps::Source,
}

impl std::fmt::Debug for Config {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Config")
			.field("settings", &self.settings)
			.finish_non_exhaustive()
	}
}

impl Config {
	/// Construct a service instance without taking ownership of process signals.
	#[must_use]
	pub fn new(settings: Settings, database_url: String) -> Self {
		let guard = ResourceGuard {
			root: settings.root.clone(),
			database_volume: None,
			reserve: settings.reserve_bytes,
			reporting: reporting::Config::default(),
			fence: None,
			hosted: true,
		};
		Self {
			archives: gaps::Source::default(),
			settings,
			database_url: Some(database_url),
			guard,
			invocation: Invocation::Hosted,
		}
	}

	pub(super) fn cli(
		settings: Settings,
		database_url: Option<String>,
		guard: ResourceGuard,
		once: bool,
		rebootstrap: bool,
	) -> Self {
		Self {
			archives: gaps::Source::default(),
			settings,
			database_url,
			guard,
			invocation: Invocation::Cli { once, rebootstrap },
		}
	}
}

#[derive(Clone, Copy)]
enum Invocation {
	Hosted,
	Cli { once: bool, rebootstrap: bool },
}

impl Invocation {
	fn once(self) -> bool {
		matches!(self, Self::Cli { once: true, .. })
	}

	fn policy(self, config: &Settings) -> MaintenancePolicy {
		MaintenancePolicy {
			allow_full: config.allow_full,
			month_mode: self.mode(config),
			retain_completed_per_tier: config.retain_completed_per_tier,
			loopback: config.allow_loopback_http,
			is_requested: false,
		}
	}

	fn mode(self, config: &Settings) -> MonthMode {
		if matches!(
			self,
			Self::Cli {
				rebootstrap: true,
				..
			}
		) {
			MonthMode::Rebootstrap
		} else if config.bootstrap_month {
			MonthMode::Bootstrap
		} else {
			MonthMode::Normal
		}
	}
}

/// Run scheduled maintenance until shutdown.
///
/// # Errors
/// Returns an error if configuration, lease operations, or local state fail.
pub async fn run(
	config: Config,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
	let Config {
		settings: config,
		database_url,
		mut guard,
		invocation,
		archives,
	} = config;
	let url = database_url.as_deref();
	config.validate()?;
	if matches!(invocation, Invocation::Hosted) {
		// The host names its own connections, so only maintenance uses the default.
		edd_pg_session::set_default_application_name("edd-spansh-maintain");
	}
	ensure!(
		spool::exists(&config.root)?,
		"initialize the maintenance root first"
	);
	let host = tokio::task::spawn_blocking(host).await??;
	tokio::pin!(shutdown);
	let mut connection = tokio::select! {
		signal = &mut shutdown => return Ok(signal?),
		result = tokio::time::timeout(RETRY, database::connect(url)) => result??,
	};
	let fence = loop {
		let attempt = tokio::select! {
			signal = &mut shutdown => return Ok(signal?),
			result = tokio::time::timeout(RETRY, Fence::acquire(&mut connection, &host)) => result??,
		};
		if let Some(fence) = attempt {
			break fence;
		}
		ensure!(
			!invocation.once(),
			"Spansh maintenance lease is held by another process"
		);
		tokio::select! {
			signal = &mut shutdown => return Ok(signal?),
			() = tokio::time::sleep(RETRY) => {}
		}
	};

	guard.fence = Some(fence.clone());
	guard.reporting.fence = Some(fence.clone());
	// Diagnostic only: it has its own connection and cannot fail this function.
	let collector = performance::Collector::spawn(url);
	// A panic would otherwise skip the status update and leave the lease to expire.
	let result = AssertUnwindSafe(async {
		let _guard = lock(&config.root, "maintain.lock")?;
		let mut status_db = tokio::time::timeout(RETRY, database::connect(url)).await??;
		let shutdown = async {
			tokio::select! {
				signal = &mut shutdown => signal,
				error = heartbeat(&fence, url, connection) => Err(std::io::Error::other(error)),
			}
		};
		Box::pin(run_with_messages(
			&config,
			url,
			&guard,
			invocation,
			&archives,
			&mut status_db,
			shutdown,
		))
		.await
	})
	.catch_unwind()
	.await
	.unwrap_or_else(|panic| {
		let message = panic
			.downcast_ref::<&str>()
			.copied()
			.or_else(|| panic.downcast_ref::<String>().map(String::as_str))
			.unwrap_or("non-string payload");
		Err(anyhow::anyhow!("Spansh maintenance panicked: {message}"))
	});
	collector.stop().await;
	let release = tokio::time::timeout(RETRY, async {
		let mut connection = database::connect(url).await?;
		if let Err(error) = &result
			&& !is_clean_import_stop(error)
			&& !error.is::<requests::ManualPass>()
			&& let Err(status) = stored::record_failure(&mut connection, &fence, error).await
		{
			eprintln!("Spansh maintenance could not record its failure: {status:#}");
		}
		fence.release(&mut connection).await
	})
	.await;
	result?;
	release??;
	Ok(())
}

fn host() -> Result<String> {
	let output = std::process::Command::new("hostname").output()?;
	ensure!(
		output.status.success(),
		"could not determine maintenance host"
	);
	let host = String::from_utf8(output.stdout)?.trim().to_owned();
	ensure!(!host.is_empty(), "empty maintenance host");
	Ok(host)
}

/// Renew until the lease is lost. A transient failure retries on a new
/// connection while the lease may still be valid; writers stay fenced by
/// database time either way.
async fn heartbeat(fence: &Fence, url: Option<&str>, connection: Connection) -> anyhow::Error {
	let ttl = Duration::from_secs(TTL.unsigned_abs());
	let mut connection = Some(connection);
	let mut renewed = tokio::time::Instant::now();
	let mut delay = RENEW;
	loop {
		tokio::time::sleep(delay).await;
		let attempt = tokio::time::timeout(RETRY, async {
			let lease_db = match &mut connection {
				Some(lease_db) => lease_db,
				None => connection.insert(database::connect(url).await?),
			};
			fence.renew(lease_db).await
		})
		.await
		.unwrap_or_else(|elapsed| Err(elapsed.into()));
		match attempt {
			Ok(()) => {
				renewed = tokio::time::Instant::now();
				delay = RENEW;
			}
			Err(error) if error.is::<Lost>() => return error,
			Err(error) => {
				// A timed-out query can leave protocol work queued on this connection.
				connection = None;
				if renewed.elapsed() + RETRY >= ttl {
					return error.context("Spansh maintenance lease renewal failed until expiry");
				}
				eprintln!("Spansh maintenance lease renewal failed; retrying: {error:#}");
				delay = RETRY;
			}
		}
	}
}

/// Maintains dumps, and for the typed tables also merges live messages. The
/// setting cannot change while maintain.lock is held.
async fn run_with_messages(
	config: &Settings,
	url: Option<&str>,
	guard: &ResourceGuard,
	invocation: Invocation,
	archives: &gaps::Source,
	status_db: &mut Connection,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
	let once = invocation.once();
	let mut live = live::Intake::start(&config.root, url, guard, once);
	let stopper = live.stopper();
	let turns = Turns::new();
	tokio::pin!(shutdown);
	if once {
		// Messages go first, as they do for a running service.
		tokio::select! {
			biased;
			signal = &mut shutdown => {
				live.stop().await?;
				signal?;
				return Err(crate::interrupt::ImportInterrupted.into());
			}
			result = live.ended() => result?,
		}
		return run_owned(
			config, url, guard, invocation, archives, status_db, &turns, shutdown,
		)
		.await;
	}
	let fence = guard
		.fence
		.as_ref()
		.expect("owned maintenance requires fencing");
	let tiles = Tiles::start(&config.root, url, guard, fence, &turns);
	let ends = async {
		let result = tokio::select! {
			signal = &mut shutdown => signal,
			result = live.ended() => Err(std::io::Error::other(
				result.err().unwrap_or_else(|| anyhow::anyhow!("merging of live messages ended")),
			)),
		};
		stopper.send_replace(true);
		result
	};
	let result = run_owned(
		config, url, guard, invocation, archives, status_db, &turns, ends,
	)
	.await;
	let ((), live) = tokio::join!(tiles.stop(), live.stop());
	requests::with_live(result, live)
}

#[expect(
	clippy::too_many_arguments,
	reason = "the parts of one service, each borrowed from its owner"
)]
async fn run_owned(
	config: &Settings,
	url: Option<&str>,
	guard: &ResourceGuard,
	invocation: Invocation,
	archives: &gaps::Source,
	status_db: &mut Connection,
	turns: &Turns,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
	let root = &config.root;
	let intake = scope::Scope::load(root)?.intake();
	let fence = guard
		.fence
		.as_ref()
		.expect("owned maintenance requires fencing");
	tokio::pin!(shutdown);
	let mut turn = gaps::Turn::default();
	let mut requests = Requests::new(requests::Stored::new(url, fence));
	// The status row is about to name this lease, which would revive a dead request.
	requests.start().await?;
	let mut requested: Option<ArtifactKind> = None;
	// What the last scheduled pass reported. A manual pass adds to it.
	let mut standing = Value::Null;
	let mut scheduled = Utc::now();
	loop {
		// A build of the map's tiles stops first, and goes on after this pass.
		let Some(busy) = turns.take_unless(&mut shutdown).await? else {
			return Ok(());
		};
		let manual = requested.is_some();
		let mut chain = published_chain(root, &intake)?;
		if manual {
			keep_broken_chain(&mut chain, &standing);
		}
		let begin = requests::Status {
			db: status_db,
			url,
			fence,
			chain: &chain,
			change: Change::Begin,
		};
		requests::write_status(manual, begin).await?;
		let mut retirements = Vec::new();
		let (cycle, ended) = Box::pin(check_dumps(
			config,
			url,
			guard,
			invocation,
			requested,
			&mut retirements,
			&mut shutdown,
		))
		.await;
		let signaled = ended.is_some();
		if signaled && cycle.is_err() && !invocation.once() && retirements.is_empty() {
			return cycle
				.map(|_| ())
				.map_err(|error| requests::failed_pass(manual, ended, error));
		}
		let (mut state, stopped, mut error) = match cycle {
			Ok((state, stopped)) => (state, stopped, None),
			Err(error) => (maintenance_error(root, &error)?, false, Some(error)),
		};
		state["retirements"] = serde_json::to_value(retirements)?;
		if !manual && config.fill_gaps && !stopped && !signaled {
			// Filling a day can take hours, so the dump cycle is reported first.
			record_cycle(status_db, url, fence, root, &intake, &state, None).await?;
			let (report, result, signal) =
				recover_gaps(config, url, guard, archives, &mut turn, &mut shutdown).await;
			state["archive_recovery"] = report;
			if let Some(signal) = signal {
				atomic(&root.join("maintenance.json"), &state)?;
				signal?;
				return result;
			}
			// The next cycle looks for dumps as usual and tries the archives again.
			error = error.or(result.err());
		}
		let finished = requested.take().map(|tier| {
			let outcome = requests::outcome(stopped || signaled, error.as_ref(), &state);
			(tier, outcome)
		});
		if let Some((tier, outcome)) = finished {
			outcome.log(tier, error.as_ref());
			let coverage = spansh_chain::State::load(root, &intake)?.status();
			state = requests::merge(&standing, tier, outcome, state, coverage);
		} else {
			scheduled =
				Utc::now() + chrono::TimeDelta::seconds(config.interval_seconds.cast_signed());
		}
		let next_poll = (!invocation.once() && !stopped && !signaled).then_some(scheduled);
		record_cycle(status_db, url, fence, root, &intake, &state, next_poll).await?;
		if let Some((tier, outcome)) = finished {
			requests.finish(tier, outcome).await?;
		}
		if (invocation.once() || signaled)
			&& let Some(error) = error
		{
			return Err(requests::failed_pass(manual, ended, error));
		}
		println!("{state}");
		if invocation.once() || stopped {
			return Ok(());
		}
		drop(busy);
		tokio::select! {
			biased;
			signal = &mut shutdown => return Ok(signal?),
			result = requests.wait(scheduled) => requested = result?,
		}
		standing = state;
	}
}

/// How `shutdown` ended during a pass.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ended {
	/// Someone asked maintenance to stop.
	Asked,
	/// Something beside the pass failed, such as the lease or the merge of live messages.
	Failed,
}

/// Looks for a dump and imports it, of the requested tier if there is one. Also tells
/// whether and how `shutdown` ended meanwhile.
async fn check_dumps(
	config: &Settings,
	url: Option<&str>,
	guard: &ResourceGuard,
	invocation: Invocation,
	requested: Option<ArtifactKind>,
	retirements: &mut Vec<Retirement>,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> (Result<(Value, bool)>, Option<Ended>) {
	let mut ended = None;
	let cycle_shutdown = async {
		let result = shutdown.await;
		ended = Some(if result.is_ok() {
			Ended::Asked
		} else {
			Ended::Failed
		});
		result
	};
	let cycle = {
		tokio::pin!(cycle_shutdown);
		maintain_snapshot(
			&config.root,
			url,
			config.max_record_bytes,
			guard,
			cycle_shutdown,
			retirements,
			async |retirements| {
				let (root, reserve) = (&config.root, config.reserve_bytes);
				let policy = invocation.policy(config);
				let urls: [&str; 4] = [
					&config.full_url,
					&config.day_url,
					&config.week_url,
					&config.month_url,
				];
				match requested {
					Some(tier) => prepare_request(root, urls, reserve, policy, tier).await,
					None => prepare_snapshot(root, urls, reserve, policy, retirements).await,
				}
			},
		)
		.await
	};
	(cycle, ended)
}

/// Runs one pass of archive recovery on a thread of its own, since it reads and
/// deletes files. `shutdown` also renews the lease, so it is polled all the
/// while. Its result comes last if it ended.
async fn recover_gaps(
	config: &Settings,
	url: Option<&str>,
	guard: &ResourceGuard,
	archives: &gaps::Source,
	turn: &mut gaps::Turn,
	mut shutdown: impl Future<Output = std::io::Result<()>> + Unpin,
) -> (Value, Result<()>, Option<std::io::Result<()>>) {
	let (stop, stopping) = tokio::sync::oneshot::channel::<()>();
	let limits = (config.reserve_bytes, config.max_record_bytes);
	let (archives, guard, handle) = (archives.clone(), guard.clone(), Handle::current());
	let url = url.map(str::to_owned);
	let mut next = turn.clone();
	let mut pass = tokio::task::spawn_blocking(move || {
		let stopping = std::pin::pin!(async {
			// The sender goes away on a signal, and also if nobody waits any more.
			let _ = stopping.await;
			Ok(())
		});
		let url = url.as_deref();
		let recovery = gaps::recover(&archives, &guard, url, limits, &mut next, stopping);
		(handle.block_on(recovery), next)
	});
	let mut stop = Some(stop);
	let mut signal = None;
	loop {
		tokio::select! {
			biased;
			ended = &mut shutdown, if signal.is_none() => {
				signal = Some(ended);
				stop.take();
			}
			finished = &mut pass => {
				let (report, result) = match finished {
					Ok((outcome, next)) => {
						*turn = next;
						outcome
					}
					Err(error) => {
						(serde_json::json!({"error":error.to_string()}), Err(error.into()))
					}
				};
				return (report, result, signal);
			}
		}
	}
}

/// What the status row says about the chain, and about the latest dumps of the site.
fn published_chain(root: &Path, intake: &str) -> Result<Value> {
	let state = spansh_chain::State::load(root, intake)?;
	let mut chain = state.status();
	chain["dumps"] = dumps::report(root, &state);
	// Earlier programs let a request expire while they were busy, and take no month.
	chain["queues_requests"] = true.into();
	Ok(chain)
}

/// The status row and `maintenance.json` name the same break in the chain.
fn keep_broken_chain(chain: &mut Value, state: &Value) {
	if let Some(broken) = state.get("broken_chain") {
		chain["broken_chain"] = broken.clone();
	}
}

async fn record_cycle(
	status_db: &mut Connection,
	url: Option<&str>,
	fence: &Fence,
	root: &Path,
	intake: &str,
	state: &Value,
	next_poll: Option<DateTime<Utc>>,
) -> Result<()> {
	// Record the local outcome even if the database status cannot be written.
	atomic(&root.join("maintenance.json"), state)?;
	let mut chain = published_chain(root, intake)?;
	keep_broken_chain(&mut chain, state);
	let error = cycle_error(state);
	let finish = requests::Status {
		db: status_db,
		url,
		fence,
		chain: &chain,
		change: Change::Finish {
			error: error.as_deref(),
			next_poll,
		},
	};
	requests::write_status(state.get("manual_request").is_some(), finish).await
}

/// The errors of the dump cycle and of the archive recovery after it. A day that
/// failed in an earlier pass still counts until it is filled.
fn cycle_error(state: &Value) -> Option<String> {
	let dump = state["error"].as_str().map(str::to_owned);
	let recovery = &state["archive_recovery"];
	let archives = recovery["error"]
		.as_str()
		.or_else(|| recovery["failed_days"][0]["error"].as_str())
		.map(|error| format!("archive recovery: {error}"));
	match (dump, archives) {
		(Some(dump), Some(archives)) => Some(format!("{dump}; {archives}")),
		(dump, archives) => dump.or(archives),
	}
}

pub(crate) async fn artifact_status(
	url: Option<&str>,
	fence: Option<&Fence>,
	artifact: &crate::download::Artifact,
	phase: &str,
	ordinal: Option<u64>,
	dumps: Option<&Value>,
) -> Result<()> {
	let Some(fence) = fence else { return Ok(()) };
	tokio::time::timeout(RETRY, async {
		stored::set_artifact(
			&mut database::connect(url).await?,
			fence,
			phase,
			artifact,
			ordinal.map(i64::try_from).transpose()?,
			dumps,
		)
		.await
	})
	.await?
}

/// Shows how much of a download has arrived, until it is dropped. The download does not
/// depend on it.
async fn report_received(
	root: &Path,
	url: Option<&str>,
	fence: &Fence,
	artifact: &crate::download::Artifact,
) -> Infallible {
	let mut connection = None;
	let mut shown = None;
	let mut is_failing = false;
	let mut ticks = tokio::time::interval(SHOW_RECEIVED);
	ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
	loop {
		ticks.tick().await;
		let received = crate::download::received(root, artifact);
		if shown == Some(received) {
			continue;
		}
		let written = tokio::time::timeout(RETRY, async {
			let db = match &mut connection {
				Some(db) => db,
				empty => empty.insert(database::connect(url).await?),
			};
			stored::set_received(db, fence, artifact, received).await
		})
		.await;
		match written.unwrap_or_else(|elapsed| Err(elapsed.into())) {
			Ok(()) => {
				shown = Some(received);
				is_failing = false;
			}
			Err(error) => {
				connection = None;
				if !std::mem::replace(&mut is_failing, true) {
					eprintln!("Cannot show the progress of the download: {error:#}");
				}
			}
		}
	}
}

#[cfg(test)]
mod tests;
