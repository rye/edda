//! Query performance collection and analysis.
//!
//! One collector per database stores bounded `pg_stat_statements` deltas and
//! session samples, then turns them into findings. It is diagnostic: it runs on
//! its own connection with its own timeouts, and nothing it does can fail,
//! block or delay the process that hosts it.
mod activity;
mod plans;
pub(crate) mod report;
pub(crate) mod rules;
mod scrub;
mod statements;
mod storage;
mod store;
#[cfg(all(test, unix))]
mod tests;

use activity::{Activity, Originals};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use futures_util::FutureExt;
use rules::{Catalog, Facts, RedundantIndex, Table, UnusedIndex};
use serde_json::{Value, json};
use sqlx::{Connection, Executor, PgConnection, Row, postgres::PgConnectOptions};
use statements::Snapshot;
use std::{collections::HashMap, panic::AssertUnwindSafe, time::Duration};
use storage::{Storage, Timed};
use tokio::{task::JoinHandle, time::timeout};

/// Session advisory lock held by the one collector of a database.
const COLLECTOR_LOCK: i64 = 3_671_360_060;
const APPLICATION_NAME: &str = "edda-performance";
const SAMPLE: Duration = Duration::from_secs(5);
pub(crate) const WINDOW: Duration = Duration::from_secs(300);
const CONNECT_DEADLINE: Duration = Duration::from_secs(5);
const SAMPLE_DEADLINE: Duration = Duration::from_secs(4);
const ROUND_DEADLINE: Duration = Duration::from_secs(60);
const STOP_DEADLINE: Duration = Duration::from_secs(2);
const FIRST_RETRY: Duration = Duration::from_secs(10);
const LAST_RETRY: Duration = Duration::from_secs(600);
/// Wait before checking again for a migration, or for another collector's end.
const RECHECK: Duration = Duration::from_secs(60);
/// Windows between scans that enforce the row limits.
const LIMIT_EVERY: u32 = 12;

#[derive(Clone, Copy)]
struct Timing {
	sample: Duration,
	window: Duration,
}

/// A collector running beside its host. Dropping it stops it.
pub(crate) struct Collector(Option<JoinHandle<()>>);

impl Collector {
	/// Never fails: a bad URL is reported and nothing is collected.
	pub(crate) fn spawn(url: Option<&str>) -> Self {
		let timing = Timing {
			sample: SAMPLE,
			window: WINDOW,
		};
		match options(url) {
			Ok(options) => Self(Some(tokio::spawn(supervise(options, timing)))),
			Err(error) => {
				eprintln!(
					"warning: query performance: not collecting: {}",
					describe(&error)
				);
				Self(None)
			}
		}
	}

	/// Stops the collector. An unfinished window is dropped, and its server
	/// session ends with the connection.
	pub(crate) async fn stop(mut self) {
		if let Some(task) = self.0.as_mut() {
			task.abort();
			if timeout(STOP_DEADLINE, task).await.is_err() {
				eprintln!("warning: query performance: shutdown deadline exceeded");
			}
		}
	}
}

impl Drop for Collector {
	fn drop(&mut self) {
		if let Some(task) = &self.0 {
			task.abort();
		}
	}
}

fn options(url: Option<&str>) -> Result<PgConnectOptions> {
	let url = url.context("--database-url or DATABASE_URL required")?;
	Ok(edda_pg_session::connect_options(Some(url))?.application_name(APPLICATION_NAME))
}

/// Why collection is not possible for now, without being an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Blocked {
	Migration,
	Busy,
}

impl Blocked {
	fn message(self) -> &'static str {
		match self {
			Self::Migration => "tables missing; run migrate (migration 0060)",
			Self::Busy => "another collector is running for this database",
		}
	}
}

async fn supervise(options: PgConnectOptions, timing: Timing) {
	let mut reported = None;
	let mut retry = FIRST_RETRY;
	let mut last_error = None;
	loop {
		let mut windows = 0u32;
		let attempt = run(&options, timing, last_error.as_deref(), &mut windows);
		let outcome = AssertUnwindSafe(attempt).catch_unwind().await;
		if windows > 0 {
			// It worked in between, so report the next problem even if it is the same.
			reported = None;
			retry = FIRST_RETRY;
		}
		let (message, delay) = match outcome {
			Ok(Ok(blocked)) => (blocked.message().to_owned(), RECHECK),
			failed => {
				let message = match failed {
					Ok(Err(error)) => describe(&error),
					_ => "internal error".into(),
				};
				last_error = Some(message.clone());
				let delay = retry;
				retry = (retry * 2).min(LAST_RETRY);
				(message, delay)
			}
		};
		// One line per change of state, not one per attempt.
		if reported.as_ref() != Some(&message) {
			eprintln!("warning: query performance: {message}; will retry");
			reported = Some(message);
		}
		tokio::time::sleep(delay).await;
	}
}

/// Collects until something prevents it. Counts completed windows.
async fn run(
	options: &PgConnectOptions,
	timing: Timing,
	last_error: Option<&str>,
	windows: &mut u32,
) -> Result<Blocked> {
	let mut session = match Session::open(options, timing.window).await? {
		Ok(session) => session,
		Err(blocked) => return Ok(blocked),
	};
	session.round(last_error).await?;
	loop {
		session.observe(timing).await?;
		session.round(None).await?;
		*windows += 1;
	}
}

/// Collects one window in the foreground, for hosts that do not run `maintain`.
///
/// # Errors
/// Returns an error if the database is unreachable or not migrated.
pub(crate) async fn collect(url: Option<&str>, window: Duration) -> Result<Value> {
	let mut session = match Session::open(&options(url)?, window).await? {
		Ok(session) => session,
		Err(Blocked::Busy) => {
			return Ok(json!({"collected": false, "reason": Blocked::Busy.message()}));
		}
		Err(blocked) => anyhow::bail!("query performance {}", blocked.message()),
	};
	session.round(None).await?;
	session
		.observe(Timing {
			sample: SAMPLE,
			window,
		})
		.await?;
	session.round(None).await
}

/// How usable `pg_stat_statements` is.
struct Extension {
	state: &'static str,
	/// Quoted schema, when it can be read.
	schema: Option<String>,
	can_reset: bool,
	/// Limits of what can be collected.
	notes: Vec<String>,
}

/// Rules whose facts come from the table statistics.
const TABLE_RULES: &[&str] = &["sequential_scan", "dead_tuples", "stale_statistics"];

/// Rules that cannot be evaluated for this window.
#[derive(Default)]
struct Skipped {
	rules: Vec<&'static str>,
	reason: Option<String>,
}

impl Skipped {
	/// Takes facts, or skips the rules that need them if the server refused the
	/// query. A lost connection is still an error.
	fn read<T: Default>(&mut self, facts: Result<T>, rules: &[&'static str]) -> Result<T> {
		match facts {
			Ok(facts) => Ok(facts),
			Err(error) => {
				self.reason = Some(refusal(error)?);
				self.rules.extend(rules);
				Ok(T::default())
			}
		}
	}

	/// Rules this window can judge. `measured` says it has statement counters.
	fn evaluated(&self, measured: bool) -> Vec<&'static str> {
		let mut rules = [rules::ACTIVITY_RULES, rules::CATALOG_RULES].concat();
		if measured {
			rules.extend(rules::STATEMENT_RULES);
		}
		rules.retain(|rule| !self.rules.contains(rule));
		rules
	}

	/// The skipped rules, and a sentence that names them.
	fn note(mut self) -> Option<(Vec<&'static str>, String)> {
		self.rules.sort_unstable();
		self.rules.dedup();
		let note = format!(
			"Not evaluated: {} ({}).",
			self.rules.join(", "),
			self.reason?
		);
		Some((self.rules, note))
	}
}

struct Session {
	db: PgConnection,
	window: Duration,
	activity: Activity,
	originals: Originals,
	previous: Option<Snapshot>,
	storage: Storage,
	/// Cumulative sequential scans and rows read, by table.
	scans: HashMap<i64, (i64, i64)>,
	reference: Option<DateTime<Utc>>,
	last_end: Option<DateTime<Utc>>,
	rounds: u32,
	block_bytes: f64,
	timed: Timed,
	/// PostgreSQL 17 added the storage views this reads.
	storage_views: bool,
}

impl Session {
	async fn open(options: &PgConnectOptions, window: Duration) -> Result<Result<Self, Blocked>> {
		timeout(CONNECT_DEADLINE, async {
			let mut db = PgConnection::connect_with(options).await?;
			// Losing the last rows in a crash is fine, waiting for a flush is
			// not. The scrubber relies on standard_conforming_strings.
			db.execute(
				"SET /* edda-performance */ statement_timeout = '5s'; SET lock_timeout = '1s';
				SET idle_in_transaction_session_timeout = '10s'; SET synchronous_commit = off;
				SET search_path = pg_catalog, public; SET standard_conforming_strings = on;
				SET max_parallel_workers_per_gather = 0; SET jit = off",
			)
			.await?;
			if !migrated(&mut db).await? {
				return Ok(Err(Blocked::Migration));
			}
			let locked: bool =
				sqlx::query_scalar("SELECT /* edda-performance */ pg_try_advisory_lock($1)")
					.bind(COLLECTOR_LOCK)
					.fetch_one(&mut db)
					.await?;
			if !locked {
				return Ok(Err(Blocked::Busy));
			}
			let (block_bytes, relation, wal, storage_views): (i32, bool, bool, bool) =
				sqlx::query_as(
					"SELECT /* edda-performance */ current_setting('block_size')::integer,
					current_setting('track_io_timing') = 'on',
					current_setting('track_wal_io_timing', true) IS NOT DISTINCT FROM 'on',
					current_setting('server_version_num')::integer >= 170000",
				)
				.fetch_one(&mut db)
				.await?;
			Ok(Ok(Self {
				db,
				window,
				activity: Activity::default(),
				originals: Originals::default(),
				previous: None,
				storage: Storage::default(),
				scans: HashMap::new(),
				reference: None,
				last_end: None,
				rounds: 0,
				block_bytes: f64::from(block_bytes),
				timed: Timed { relation, wal },
				storage_views,
			}))
		})
		.await
		.context("connection deadline exceeded")?
	}

	/// Samples sessions for one window.
	async fn observe(&mut self, timing: Timing) -> Result<()> {
		let end = tokio::time::Instant::now() + timing.window;
		let mut ticks = tokio::time::interval(timing.sample);
		ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
		while tokio::time::Instant::now() < end {
			tokio::select! {
				biased;
				() = tokio::time::sleep_until(end) => break,
				_ = ticks.tick() => {}
			}
			timeout(
				SAMPLE_DEADLINE,
				self.activity.sample(&mut self.db, &mut self.originals),
			)
			.await
			.context("session sample deadline exceeded")??;
		}
		Ok(())
	}

	/// Closes the current window: stores it, evaluates it and starts the next.
	/// The first round only sets the reference point.
	async fn round(&mut self, last_error: Option<&str>) -> Result<Value> {
		timeout(ROUND_DEADLINE, Box::pin(self.close_window(last_error)))
			.await
			.context("collection deadline exceeded")?
	}

	async fn close_window(&mut self, last_error: Option<&str>) -> Result<Value> {
		let mut extension = self.extension().await?;
		let mut current = None;
		if let Some(schema) = extension.schema.clone() {
			match statements::snapshot(&mut self.db, &schema).await {
				Ok(snapshot) => current = Some(snapshot),
				Err(error) => extension.refused(error)?,
			}
			if current.is_some() && extension.can_reset {
				statements::reset_maxima(&mut self.db, &schema).await?;
			}
		}
		let now = match &current {
			Some(snapshot) => snapshot.taken_at,
			None => {
				sqlx::query_scalar("SELECT /* edda-performance */ clock_timestamp()")
					.fetch_one(&mut self.db)
					.await?
			}
		};
		let previous = std::mem::replace(&mut self.previous, current);
		let activity = self.activity.take();
		// A rule whose facts could not be read is skipped, and keeps its
		// findings, so one blocked query never costs the rest of the window.
		let mut skipped = Skipped::default();
		let tables = skipped.read(self.tables().await, TABLE_RULES)?;
		let storage = self.storage().await?;
		let state = if extension.schema.is_some() && previous.is_none() {
			"starting"
		} else {
			extension.state
		};
		let mut status = store::Status {
			now,
			state,
			detail: (!extension.notes.is_empty()).then(|| extension.notes.join(" ")),
			last_error,
			reference: None,
			span: None,
			window_seconds: i32::try_from(self.window.as_secs().max(1))?,
			omitted: 0,
			skipped: Vec::new(),
		};
		let Some(start) = self.last_end.replace(now).filter(|start| *start < now) else {
			self.reference = Some(now);
			status.reference = self.reference;
			store::status(&mut self.db, &status).await?;
			return Ok(Value::Null);
		};
		let span = store::Span { start, end: now };
		let snapshots = previous.as_ref().zip(self.previous.as_ref());
		let measured = snapshots.is_some();
		let window = statements::window(snapshots, &activity, statements::WINDOW_STATEMENTS);
		store::summary(&mut self.db, &span, window.total_ms, &activity, &storage).await?;
		let known = store::window(
			&mut self.db,
			&span,
			&window,
			&activity,
			&self.originals,
			extension.schema.as_deref(),
		)
		.await?;
		store::plans(&mut self.db, now, &window, &known, &self.originals).await?;
		let catalog = self.catalog(tables, now, &mut skipped).await?;
		let history = skipped.read(
			store::history(&mut self.db, now, &window).await,
			&["regression"],
		)?;
		let mut findings = rules::evaluate(&Facts {
			now,
			window: &window,
			activity: &activity,
			known: &known,
			history: &history,
			catalog: &catalog,
			storage: &storage,
			block_bytes: self.block_bytes,
			io_timing: self.timed.relation,
		});
		let evaluated = skipped.evaluated(measured);
		// Incomplete facts must not replace what an evaluated window found.
		findings.retain(|finding| evaluated.contains(&finding.rule));
		store::findings(&mut self.db, now, &findings, &evaluated).await?;
		if let Some((rules, note)) = skipped.note() {
			extension.notes.push(note);
			status.detail = Some(extension.notes.join(" "));
			status.skipped = rules;
		}
		status.reference = self.reference;
		status.span = Some(&span);
		status.omitted = window.omitted;
		store::status(&mut self.db, &status).await?;
		let cleanup_error = self.clean_up(now).await?;
		Ok(json!({
			"collected": true, "state": state, "detail": status.detail,
			"window_start": span.start, "window_end": span.end,
			"statements": window.statements.len(), "omitted_statements": window.omitted,
			"findings": findings.len(), "cleanup_error": cleanup_error,
		}))
	}

	/// Runs after the window is complete, so a failure costs nothing but space.
	/// Returns why it failed, if it did.
	async fn clean_up(&mut self, now: DateTime<Utc>) -> Result<Option<String>> {
		let full = self.rounds.is_multiple_of(LIMIT_EVERY);
		self.rounds = self.rounds.wrapping_add(1);
		let Err(error) = store::retain(&mut self.db, now, full).await else {
			return Ok(None);
		};
		let reason = format!("cleanup: {}", refusal(error)?);
		store::cleanup_failed(&mut self.db, now, &reason).await?;
		Ok(Some(reason))
	}

	async fn extension(&mut self) -> Result<Extension> {
		let row = sqlx::query(include_str!("extension.sql"))
			.fetch_one(&mut self.db)
			.await?;
		let mut extension = Extension {
			state: "collecting",
			schema: row.try_get("schema")?,
			can_reset: row.try_get("can_reset")?,
			notes: Vec::new(),
		};
		if extension.schema.is_none() {
			extension.state = "extension_missing";
			extension.notes.push(
				"Run CREATE EXTENSION pg_stat_statements in this database. Statement windows and rules are off; session and table rules still run.".into(),
			);
			return Ok(extension);
		}
		if !row.try_get::<bool, _>("current")? {
			extension.state = "extension_outdated";
			extension.schema = None;
			extension.notes.push(
				"PostgreSQL 17 or later with pg_stat_statements 1.11 or later is required; run ALTER EXTENSION pg_stat_statements UPDATE.".into(),
			);
			return Ok(extension);
		}
		for (missing, note) in [
			(
				"blind",
				"The login is not a member of pg_read_all_stats, so only its own statements and sessions are visible.",
			),
			(
				"no_io_timing",
				"track_io_timing is off, so time spent reading is unknown.",
			),
			(
				"top_only",
				"pg_stat_statements.track is not 'all', so statements inside functions and triggers are not listed.",
			),
			(
				"short_text",
				"track_activity_query_size is below 4 kB, so some statements cannot be planned.",
			),
		] {
			if row.try_get(missing)? {
				extension.notes.push(note.into());
			}
		}
		if !extension.can_reset {
			extension.notes.push(
				"The login may not execute pg_stat_statements_reset, so the longest call of a window is unknown.".into(),
			);
		}
		Ok(extension)
	}

	/// The server's storage work since the previous round.
	async fn storage(&mut self) -> Result<Storage> {
		if !self.storage_views {
			return Ok(Storage::default());
		}
		let current = Storage::read(&mut self.db, self.timed).await?;
		let delta = current.since(&self.storage);
		self.storage = current;
		Ok(delta)
	}

	async fn tables(&mut self) -> Result<Vec<Table>> {
		let rows = sqlx::query(include_str!("tables.sql"))
			.fetch_all(&mut self.db)
			.await?;
		let mut scans = HashMap::with_capacity(rows.len());
		let mut tables = Vec::with_capacity(rows.len());
		for row in rows {
			let id: i64 = row.try_get("id")?;
			let total: (i64, i64) = (row.try_get("scans")?, row.try_get("scanned_rows")?);
			scans.insert(id, total);
			// A reset lowers the counters. It starts a new reference point.
			let (scans, scanned_rows) = self
				.scans
				.get(&id)
				.map(|earlier| (total.0 - earlier.0, total.1 - earlier.1))
				.filter(|delta| delta.0 >= 0 && delta.1 >= 0)
				.unwrap_or_default();
			tables.push(Table {
				name: row.try_get("name")?,
				bytes: row.try_get("bytes")?,
				live_rows: row.try_get("live_rows")?,
				dead_rows: row.try_get("dead_rows")?,
				modified_rows: row.try_get("modified_rows")?,
				analyzed: row.try_get("analyzed")?,
				scans,
				scanned_rows,
				planned_by: Vec::new(),
			});
		}
		self.scans = scans;
		Ok(tables)
	}

	async fn catalog(
		&mut self,
		mut tables: Vec<Table>,
		now: DateTime<Utc>,
		skipped: &mut Skipped,
	) -> Result<Catalog> {
		let mut planned = skipped.read(
			store::scanned_tables(&mut self.db, now).await,
			&["sequential_scan"],
		)?;
		for table in &mut tables {
			table.planned_by = planned.remove(&table.name).unwrap_or_default();
		}
		Ok(Catalog {
			tables,
			unused: skipped.read(
				unused_indexes(&mut self.db, rules::UNUSED_INDEX_BYTES).await,
				&["unused_index"],
			)?,
			redundant: skipped.read(
				redundant_indexes(&mut self.db, rules::REDUNDANT_INDEX_BYTES).await,
				&["redundant_index"],
			)?,
		})
	}
}

impl Extension {
	/// Records why the counters could not be read, or passes other errors on.
	fn refused(&mut self, error: anyhow::Error) -> Result<()> {
		let code = error.downcast_ref::<sqlx::Error>().and_then(sqlstate);
		let (state, note) = match code.as_deref() {
			Some("55000") => (
				"not_preloaded",
				"Add pg_stat_statements to shared_preload_libraries and restart PostgreSQL.",
			),
			Some("42501") => (
				"permission_denied",
				"The login may not read pg_stat_statements; see docs/QUERY-PERFORMANCE.md for the grants.",
			),
			_ => return Err(error),
		};
		self.state = state;
		self.schema = None;
		self.notes = vec![note.into()];
		Ok(())
	}
}

async fn unused_indexes(db: &mut PgConnection, bytes: i64) -> Result<Vec<UnusedIndex>> {
	sqlx::query(include_str!("unused_indexes.sql"))
		.bind(bytes)
		.fetch_all(db)
		.await?
		.into_iter()
		.map(|row| {
			Ok(UnusedIndex {
				name: row.try_get("name")?,
				table: row.try_get("table_name")?,
				bytes: row.try_get("bytes")?,
				watched_since: row.try_get("watched_since")?,
			})
		})
		.collect()
}

async fn redundant_indexes(db: &mut PgConnection, bytes: i64) -> Result<Vec<RedundantIndex>> {
	sqlx::query(include_str!("redundant_indexes.sql"))
		.bind(bytes)
		.fetch_all(db)
		.await?
		.into_iter()
		.map(|row| {
			Ok(RedundantIndex {
				name: row.try_get("name")?,
				table: row.try_get("table_name")?,
				covered_by: row.try_get("covered_by")?,
				bytes: row.try_get("bytes")?,
			})
		})
		.collect()
}

/// Reads the catalog, which needs no privilege on the schema or the tables.
async fn migrated(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT /* edda-performance */ EXISTS (SELECT 1 FROM pg_catalog.pg_class c
			JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
			WHERE n.nspname = 'edda_galaxy' AND c.relname = 'query_collector_status')",
	)
	.fetch_one(db)
	.await?)
}

fn sqlstate(error: &sqlx::Error) -> Option<String> {
	error
		.as_database_error()
		.and_then(sqlx::error::DatabaseError::code)
		.map(std::borrow::Cow::into_owned)
}

/// Describes an error the server reported. Any other one means the connection is
/// unusable, and is passed on.
fn refusal(error: anyhow::Error) -> Result<String> {
	match error.downcast_ref::<sqlx::Error>() {
		Some(sqlx::Error::Database(_)) => Ok(describe(&error)),
		_ => Err(error),
	}
}

/// An error without the server's message, which can quote values.
fn describe(error: &anyhow::Error) -> String {
	match error.downcast_ref::<sqlx::Error>() {
		Some(sqlx::Error::Database(error)) => {
			let code = error.code().unwrap_or_default();
			let reason = match code.as_ref() {
				"42501" => "permission denied",
				"57014" | "55P03" => "a statement or lock timeout expired",
				_ => "the database refused a statement",
			};
			format!("{reason} (SQLSTATE {code})")
		}
		Some(sqlx::Error::Io(error)) => format!("connection failed ({})", error.kind()),
		Some(_) => "database client error".into(),
		None if error.is::<tokio::time::error::Elapsed>() => error.to_string(),
		None => "internal error".into(),
	}
}
