//! Keeps the schema `galaxy` current for as long as it runs.
//!
//! [`run`] does the following until it is told to stop:
//!
//! - It looks for a new Spansh dump at a fixed interval, downloads it and imports it.
//! - It merges the live EDDN messages that wait in the spool of its root.
//! - With [`Settings::fill_gaps`], it imports public archives for days on which messages were
//!   missed.
//! - It does what the dashboard asks for through the database, such as importing a certain
//!   dump.
//! - It builds the galaxy map, when the dashboard asks for it or at the interval that was set
//!   there. An import alone does not start a build. This needs the option
//!   `--database-volume` of `eddington galaxy`, so it does not work with [`Config::new`].
//!
//! It does not capture live messages. Another task or program has to do that with `edd-eddn`
//! and the same root.
//!
//! One maintenance works on a database at a time. It holds a *lease*, a row in the database
//! that it renews. Another one waits until the lease is free.
//!
//! # Order of calls
//!
//! 1. Prepare the root and the database once, with `init`, `configure-scope --all` and
//!    `migrate` of `eddington galaxy`.
//! 2. Read [`Settings`] from a file, and call [`Settings::rebased`] with the directory of
//!    that file.
//! 3. Call [`Settings::validate`] to report mistakes early.
//! 4. Call [`run`] with a [`Config`], and call it again after an error if the service should
//!    go on.
//!
//! ```
//! use edd_galaxy_sync::maintenance::Settings;
//! use std::path::Path;
//!
//! let settings = Settings {
//!     root: "galaxy-sync".into(),
//!     bootstrap_month: true,
//!     ..Settings::default()
//! };
//! let settings = settings.rebased(Path::new("/srv/eddington"));
//! assert_eq!(settings.root, Path::new("/srv/eddington/galaxy-sync"));
//! assert_eq!(settings.interval_seconds, 6 * 60 * 60);
//! settings.validate()?;
//! # Ok::<_, anyhow::Error>(())
//! ```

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

/// What maintenance does and where it keeps its files.
///
/// It can be read from a table of a settings file. Fields that are left out have the value of
/// [`Settings::default`], and unknown fields are refused. Only [`root`](Self::root) has no
/// usable default.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is an independent switch of the settings file"
)]
pub struct Settings {
	/// The directory with the spool, the downloaded files and the checkpoints.
	///
	/// `eddington galaxy init` and `configure-scope --all` have to prepare it first. Live
	/// messages are merged only if they are captured into the same root.
	pub root: PathBuf,
	/// The address of the dump of the whole galaxy. The default is the one of Spansh.
	///
	/// It is used only with [`allow_full`](Self::allow_full).
	pub full_url: String,
	/// The address of the dump with the changes of one day. The default is the one of Spansh.
	pub day_url: String,
	/// The address of the dump with the changes of 7 days. The default is the one of Spansh.
	pub week_url: String,
	/// The address of the dump with the changes of 30 days. The default is the one of Spansh.
	pub month_url: String,
	/// The seconds from the end of one look for new dumps to the next: 3,600 to 604,800.
	///
	/// The default is 21,600, which is six hours. A failed look or import is also repeated
	/// after this time.
	pub interval_seconds: u64,
	/// The free bytes to leave on the disk of the root. The default is 10 GiB.
	///
	/// A download or import that would leave less fails. This covers only the disk of the root.
	/// To protect the disk of the database too, set a floor with `eddington galaxy
	/// configure-budget --disk-floor-only`. `full-sync` sets one itself. Imports then check
	/// that floor on both disks instead of this value.
	pub reserve_bytes: u64,
	/// The longest record of a dump to accept, in bytes. The default is 16 MiB.
	///
	/// It can be 1 byte to 256 MiB. One record has everything about one system, and it is held
	/// in memory.
	pub max_record_bytes: usize,
	/// Whether the dump of the whole galaxy may be downloaded. The default is false.
	///
	/// It is taken only if no rolling dump continues what is already imported.
	pub allow_full: bool,
	/// Whether an empty store may start with the dump of a month. The default is false.
	///
	/// Systems that did not change in that month are then missing until something reports
	/// them. It has no effect once a dump has been imported, and it cannot be combined with
	/// [`allow_full`](Self::allow_full).
	pub bootstrap_month: bool,
	/// Whether to fill gaps in the captured live messages from public archives. The default
	/// is false.
	///
	/// After each look for dumps, it imports at most one UTC day that has a gap and whose
	/// archives are complete.
	pub fill_gaps: bool,
	/// How many imported dumps to keep on disk of each rolling kind: day, week and month.
	///
	/// At least 1, which is the default. Older ones are deleted.
	pub retain_completed_per_tier: usize,
	/// Whether dumps may come from this computer without encryption, for tests. The default
	/// is false.
	///
	/// Without it, an address has to begin with `https`.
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
	/// Makes a relative [`root`](Self::root) relative to `directory`, which is where the
	/// settings file is.
	///
	/// An absolute root stays as it is, and so does an empty one.
	#[must_use]
	pub fn rebased(mut self, directory: &Path) -> Self {
		if !self.root.as_os_str().is_empty() {
			self.root = directory.join(&self.root);
		}
		self
	}

	/// Checks the values without looking at the disk or the database.
	///
	/// [`run`] does the same check first.
	///
	/// # Errors
	/// Returns an error if a number is outside its range, if there is no root, or if both
	/// [`bootstrap_month`](Self::bootstrap_month) and [`allow_full`](Self::allow_full) are
	/// set.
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

/// What [`run`] needs: the settings and the address of the database.
///
/// Its `Debug` output leaves out the address, which can contain a password.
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
	/// Combines settings with the address of the database, for a service.
	///
	/// `database_url` is a PostgreSQL connection string. Its login has to be able to write to
	/// the schemas `galaxy` and `edda_galaxy`. Nothing is checked or connected yet.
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

/// Runs maintenance until `shutdown` completes.
///
/// If another maintenance has the lease of the database, this waits and tries again every few
/// seconds. A dump that cannot be downloaded or imported does not end it. The error is shown
/// in the status and in `maintenance.json` in the root, and the next look for dumps tries
/// again.
///
/// Let `shutdown` return `Ok` to stop without an error. An import then stops at a point from
/// which it can go on later.
///
/// This does not listen to signals of the operating system.
///
/// # Errors
/// Returns an error if the settings are not valid, or if `shutdown` returns one. Other
/// reasons are, for example, that the root is not prepared, that the database cannot be
/// reached at the start, or that the lease is lost. The caller can call it again with a new
/// [`Config`].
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
		"there is no EDDN spool in {}; run `eddington galaxy init` for this root first",
		config.root.display()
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
			eprintln!("warning: the dashboard does not show why the Spansh maintenance failed, because that could not be recorded: {status:#}");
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
				eprintln!(
					"warning: the Spansh maintenance lease, which keeps a second `maintain` out, could not be renewed; trying again: {error:#}"
				);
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
) -> ! {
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
					eprintln!(
						"warning: the dashboard cannot show the progress of the download: {error:#}"
					);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests;
