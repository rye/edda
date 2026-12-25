//! Scheduled Spansh maintenance shared by the CLI and service hosts.

pub(crate) mod cycle;
mod lease;

pub(crate) use lease::{Fence, Fenced};

use crate::{
	MonthMode, ResourceGuard, atomic, db, gaps, is_clean_import_stop, live, lock, parser,
	performance, reporting, scope, spansh_chain, spool,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use cycle::{MaintenancePolicy, maintain_snapshot, maintenance_error, prepare_snapshot};
use futures_util::FutureExt;
use serde::Deserialize;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::{
	panic::AssertUnwindSafe,
	path::{Path, PathBuf},
	time::Duration,
};
use tokio::runtime::Handle;

const RETRY: Duration = Duration::from_secs(5);
const RENEW: Duration = Duration::from_secs(lease::TTL.unsigned_abs() / 3);

/// Opt-in maintenance settings. The root holds local artifacts and checkpoints.
#[derive(Clone, Deserialize)]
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
			full_url: "https://downloads.spansh.co.uk/galaxy.json.gz".into(),
			day_url: "https://downloads.spansh.co.uk/galaxy_1day.json.gz".into(),
			week_url: "https://downloads.spansh.co.uk/galaxy_7days.json.gz".into(),
			month_url: "https://downloads.spansh.co.uk/galaxy_1month.json.gz".into(),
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
		result = tokio::time::timeout(RETRY, db(url)) => result??,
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
		let mut status_db = tokio::time::timeout(RETRY, db(url)).await??;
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
		let mut connection = db(url).await?;
		if let Err(error) = &result
			&& !is_clean_import_stop(error)
			&& let Err(status) = record_failure(&mut connection, &fence, error).await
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
async fn heartbeat(fence: &Fence, url: Option<&str>, connection: PgConnection) -> anyhow::Error {
	let ttl = Duration::from_secs(lease::TTL.unsigned_abs());
	let mut connection = Some(connection);
	let mut renewed = tokio::time::Instant::now();
	let mut delay = RENEW;
	loop {
		tokio::time::sleep(delay).await;
		let attempt = tokio::time::timeout(RETRY, async {
			let lease_db = match &mut connection {
				Some(lease_db) => lease_db,
				None => connection.insert(db(url).await?),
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
			Err(error) if error.is::<lease::Lost>() => return error,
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

async fn record_failure(db: &mut PgConnection, fence: &Fence, error: &anyhow::Error) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_status SET phase = 'error', next_poll = NULL, last_error = $2
		WHERE singleton AND lease_holder = $1",
	)
	.bind(fence.holder())
	.bind(format!("{error:#}"))
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// Maintains dumps, and for the typed tables also merges live messages. The
/// setting cannot change while maintain.lock is held.
async fn run_with_messages(
	config: &Settings,
	url: Option<&str>,
	guard: &ResourceGuard,
	invocation: Invocation,
	archives: &gaps::Source,
	status_db: &mut PgConnection,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
	let once = invocation.once();
	let mut live = live::Intake::start(&config.root, url, guard, once);
	let stopper = live.stopper();
	tokio::pin!(shutdown);
	if once {
		// Messages go first, as they do for a running service.
		tokio::select! {
			biased;
			signal = &mut shutdown => {
				live.stop().await?;
				signal?;
				return Err(crate::ImportInterrupted.into());
			}
			result = live.ended() => result?,
		}
		return run_owned(
			config, url, guard, invocation, archives, status_db, shutdown,
		)
		.await;
	}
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
	let result = run_owned(config, url, guard, invocation, archives, status_db, ends).await;
	let ended = live.stop().await;
	result.and(ended)
}

async fn run_owned(
	config: &Settings,
	url: Option<&str>,
	guard: &ResourceGuard,
	invocation: Invocation,
	archives: &gaps::Source,
	status_db: &mut PgConnection,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
	let root = &config.root;
	let intake = scope::Scope::load(root)?.intake();
	let interval = Duration::from_secs(config.interval_seconds);
	let fence = guard
		.fence
		.as_ref()
		.expect("owned maintenance requires fencing");
	tokio::pin!(shutdown);
	let mut turn = gaps::Turn::default();
	loop {
		let chain = spansh_chain::State::load(root, &intake)?.status();
		tokio::time::timeout(RETRY, begin_status(status_db, fence, &chain)).await??;
		let mut signaled = false;
		let mut retirements = Vec::new();
		let cycle = {
			let cycle_shutdown = async {
				let result = (&mut shutdown).await;
				signaled = true;
				result
			};
			tokio::pin!(cycle_shutdown);
			Box::pin(maintain_snapshot(
				root,
				url,
				config.max_record_bytes,
				guard,
				cycle_shutdown,
				&mut retirements,
				async |retirements| {
					prepare_snapshot(
						root,
						[
							&config.full_url,
							&config.day_url,
							&config.week_url,
							&config.month_url,
						],
						config.reserve_bytes,
						invocation.policy(config),
						retirements,
					)
					.await
				},
			))
			.await
		};
		if signaled && cycle.is_err() && !invocation.once() && retirements.is_empty() {
			return cycle.map(|_| ());
		}
		let (mut state, stopped, mut error) = match cycle {
			Ok((state, stopped)) => (state, stopped, None),
			Err(error) => (maintenance_error(root, &error)?, false, Some(error)),
		};
		state["retirements"] = serde_json::to_value(retirements)?;
		if config.fill_gaps && !stopped && !signaled {
			// Filling a day can take hours, so the dump cycle is reported first.
			record_cycle(status_db, fence, root, &intake, &state, None).await?;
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
		let next_poll = (!invocation.once() && !stopped && !signaled).then(|| {
			Utc::now() + chrono::TimeDelta::seconds(config.interval_seconds.cast_signed())
		});
		record_cycle(status_db, fence, root, &intake, &state, next_poll).await?;
		if (invocation.once() || signaled)
			&& let Some(error) = error
		{
			return Err(error);
		}
		println!("{state}");
		if invocation.once() || stopped {
			return Ok(());
		}
		tokio::select! {
			signal = &mut shutdown => return Ok(signal?),
			() = tokio::time::sleep(interval) => {}
		}
	}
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

async fn record_cycle(
	status_db: &mut PgConnection,
	fence: &Fence,
	root: &Path,
	intake: &str,
	state: &Value,
	next_poll: Option<DateTime<Utc>>,
) -> Result<()> {
	// Record the local outcome even if the database status cannot be written.
	atomic(&root.join("maintenance.json"), state)?;
	let chain = spansh_chain::State::load(root, intake)?.status();
	tokio::time::timeout(
		RETRY,
		finish_status(status_db, fence, state, chain, next_poll),
	)
	.await?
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

async fn begin_status(db: &mut PgConnection, fence: &Fence, chain: &Value) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.maintenance_status (phase, lease_holder, chain_state)
		VALUES ('polling', $1, $2)
		ON CONFLICT (singleton) DO UPDATE SET phase = EXCLUDED.phase, lease_holder = EXCLUDED.lease_holder,
			chain_state = EXCLUDED.chain_state, next_poll = NULL",
	)
	.bind(fence.holder())
	.bind(chain)
	.execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(())
}

async fn finish_status(
	db: &mut PgConnection,
	fence: &Fence,
	state: &Value,
	mut chain: Value,
	next_poll: Option<DateTime<Utc>>,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	if let Some(broken) = state.get("broken_chain") {
		chain["broken_chain"] = broken.clone();
	}
	let error = cycle_error(state);
	sqlx::query("UPDATE edda_galaxy.maintenance_status SET phase = $1, next_poll = $2, last_error = $3, chain_state = $4 WHERE singleton")
		.bind(if error.is_none() { "idle" } else { "error" })
		.bind(next_poll)
		.bind(error)
		.bind(chain)
		.execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(())
}

pub(crate) async fn artifact_status(
	url: Option<&str>,
	fence: Option<&Fence>,
	artifact: &crate::Artifact,
	phase: &str,
	ordinal: Option<u64>,
) -> Result<()> {
	let Some(fence) = fence else { return Ok(()) };
	tokio::time::timeout(RETRY, async {
		let mut db = db(url).await?;
		let mut tx = db.begin().await?;
		fence.check(&mut tx).await?;
		sqlx::query(
			"UPDATE edda_galaxy.maintenance_status SET phase = $1, tier = $2, etag = $3,
				last_modified = $4, bytes = $5, ordinal = $6 WHERE singleton",
		)
		.bind(phase)
		.bind(&artifact.kind)
		.bind(&artifact.etag)
		.bind(artifact.coverage_end)
		.bind(i64::try_from(artifact.bytes)?)
		.bind(ordinal.map(i64::try_from).transpose()?)
		.execute(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok::<_, anyhow::Error>(())
	})
	.await?
}

#[cfg(test)]
mod tests;
