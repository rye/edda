//! What the server says about its work: `pg_stat_statements`, sessions, storage and the
//! statistics of tables and indexes.
use crate::{
	database::Connection,
	performance::{
		rules::{RedundantIndex, UnusedIndex},
		statements::{Counters, Entry, Key, Snapshot},
	},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Connection as _, Executor, Row};
use std::collections::HashMap;

/// Statements read per snapshot. The extension keeps 5000 entries by default.
const STATEMENTS: i64 = 20_000;
/// Sessions read per sample. Active sessions come first.
const SESSIONS: i64 = 200;
/// Longest original text taken from a session.
const ORIGINAL_BYTES: i32 = 64 * 1024;

#[derive(sqlx::FromRow)]
pub(crate) struct Settings {
	pub(crate) block_bytes: i32,
	pub(crate) relation_timing: bool,
	pub(crate) wal_timing: bool,
	/// PostgreSQL 17 added the views that [`storage`] reads.
	pub(crate) storage_views: bool,
}

pub(crate) async fn settings(db: &mut Connection) -> Result<Settings> {
	Ok(sqlx::query_as(
		"SELECT /* edd-performance */ current_setting('block_size')::integer AS block_bytes,
			current_setting('track_io_timing') = 'on' AS relation_timing,
			current_setting('track_wal_io_timing', true) IS NOT DISTINCT FROM 'on' AS wal_timing,
			current_setting('server_version_num')::integer >= 170000 AS storage_views",
	)
	.fetch_one(db)
	.await?)
}

pub(crate) async fn now(db: &mut Connection) -> Result<DateTime<Utc>> {
	Ok(
		sqlx::query_scalar("SELECT /* edd-performance */ clock_timestamp()")
			.fetch_one(db)
			.await?,
	)
}

/// The columns of `extension.sql`, which says what they mean.
#[derive(sqlx::FromRow)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is an independent column"
)]
pub(crate) struct Extension {
	pub(crate) schema: Option<String>,
	pub(crate) can_reset: bool,
	pub(crate) current: bool,
	pub(crate) blind: bool,
	pub(crate) no_io_timing: bool,
	pub(crate) top_only: bool,
	pub(crate) short_text: bool,
}

/// How usable `pg_stat_statements` is.
pub(crate) async fn extension(db: &mut Connection) -> Result<Extension> {
	Ok(sqlx::query_as(include_str!("extension.sql"))
		.fetch_one(db)
		.await?)
}

/// Reads the counters of the current database. `schema` is the extension's
/// schema as a quoted identifier from the server.
pub(crate) async fn statements(db: &mut Connection, schema: &str) -> Result<Snapshot> {
	let taken_at = sqlx::query_scalar("SELECT /* edd-performance */ pg_catalog.clock_timestamp()")
		.fetch_one(&mut *db)
		.await?;
	let sql = format!(
		"SELECT /* edd-performance */ userid::bigint AS user_id, queryid, toplevel, calls,
			total_exec_time, max_exec_time, rows, shared_blks_hit, shared_blks_read,
			shared_blk_read_time, temp_blks_read, temp_blks_written,
			least(wal_bytes, 9223372036854775807)::bigint AS wal_bytes, stats_since, minmax_stats_since
		FROM {schema}.pg_stat_statements(false)
		WHERE dbid = (SELECT oid FROM pg_catalog.pg_database WHERE datname = current_database())
		ORDER BY total_exec_time DESC LIMIT $1"
	);
	let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
		.bind(STATEMENTS)
		.fetch_all(&mut *db)
		.await?;
	let mut complete = i64::try_from(rows.len())? < STATEMENTS;
	let mut entries = HashMap::with_capacity(rows.len());
	for row in rows {
		let Some(query_id) = row.try_get("queryid")? else {
			complete = false;
			continue;
		};
		entries.insert(
			(
				row.try_get("user_id")?,
				Key {
					query_id,
					toplevel: row.try_get("toplevel")?,
				},
			),
			Entry {
				counters: Counters {
					calls: row.try_get("calls")?,
					total_ms: row.try_get("total_exec_time")?,
					rows: row.try_get("rows")?,
					shared_hit: row.try_get("shared_blks_hit")?,
					shared_read: row.try_get("shared_blks_read")?,
					read_ms: row.try_get("shared_blk_read_time")?,
					temp_read: row.try_get("temp_blks_read")?,
					temp_written: row.try_get("temp_blks_written")?,
					wal_bytes: row.try_get("wal_bytes")?,
				},
				max_ms: row.try_get("max_exec_time")?,
				stats_since: row.try_get("stats_since")?,
				minmax_since: row.try_get("minmax_stats_since")?,
			},
		);
	}
	Ok(Snapshot {
		taken_at,
		complete,
		entries,
	})
}

/// Starts a new min/max period, so the next window's maximum is its own.
pub(crate) async fn reset_maxima(db: &mut Connection, schema: &str) -> Result<()> {
	let sql = format!(
		"SELECT /* edd-performance */ {schema}.pg_stat_statements_reset(0, oid, 0, true) IS NOT NULL
		FROM pg_catalog.pg_database WHERE datname = current_database()"
	);
	sqlx::query(sqlx::AssertSqlSafe(sql)).execute(db).await?;
	Ok(())
}

/// The columns of `activity.sql`.
#[derive(sqlx::FromRow)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is an independent column"
)]
pub(crate) struct Session {
	pub(crate) sampled_at: DateTime<Utc>,
	pub(crate) pid: i32,
	pub(crate) application_name: Option<String>,
	pub(crate) query_id: Option<i64>,
	/// Only if it was asked for.
	pub(crate) query: Option<String>,
	pub(crate) truncated: Option<bool>,
	pub(crate) own: Option<bool>,
	pub(crate) active: bool,
	pub(crate) recent: bool,
	pub(crate) query_start: Option<DateTime<Utc>>,
	pub(crate) running_ms: f64,
	pub(crate) transaction_ms: Option<f64>,
	pub(crate) idle_in_transaction_ms: Option<f64>,
	pub(crate) waiting: bool,
	pub(crate) storage_wait: bool,
	pub(crate) committing: bool,
	pub(crate) blocked_by: Vec<i32>,
}

/// What sessions do now. Their text comes only for statements that are not `known`, or
/// may now be planned and are not `plannable` yet.
pub(crate) async fn sessions(
	db: &mut Connection,
	known: &[i64],
	plannable: &[i64],
	since: Option<DateTime<Utc>>,
) -> Result<Vec<Session>> {
	Ok(sqlx::query_as(include_str!("activity.sql"))
		.bind(known)
		.bind(plannable)
		.bind(since)
		.bind(ORIGINAL_BYTES)
		.bind(SESSIONS)
		.fetch_all(db)
		.await?)
}

/// Cumulative counters and times of the server's storage, by column of `storage.sql`.
pub(crate) async fn storage<const C: usize, const T: usize>(
	db: &mut Connection,
	counts: &[&str; C],
	times: &[&str; T],
) -> Result<([Option<i64>; C], [Option<f64>; T])> {
	let row = sqlx::query(include_str!("storage.sql"))
		.fetch_one(db)
		.await?;
	let mut found = ([None; C], [None; T]);
	for (value, name) in found.0.iter_mut().zip(counts) {
		*value = row.try_get(*name)?;
	}
	for (value, name) in found.1.iter_mut().zip(times) {
		*value = row.try_get(*name)?;
	}
	Ok(found)
}

/// The columns of `tables.sql`.
#[derive(sqlx::FromRow)]
pub(crate) struct Table {
	pub(crate) id: i64,
	pub(crate) name: String,
	pub(crate) bytes: i64,
	pub(crate) live_rows: i64,
	pub(crate) dead_rows: i64,
	pub(crate) modified_rows: i64,
	pub(crate) analyzed: bool,
	pub(crate) scans: i64,
	pub(crate) scanned_rows: i64,
}

/// Cumulative statistics of the tables.
pub(crate) async fn tables(db: &mut Connection) -> Result<Vec<Table>> {
	Ok(sqlx::query_as(include_str!("tables.sql"))
		.fetch_all(db)
		.await?)
}

pub(crate) async fn unused_indexes(db: &mut Connection, bytes: i64) -> Result<Vec<UnusedIndex>> {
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

pub(crate) async fn redundant_indexes(
	db: &mut Connection,
	bytes: i64,
) -> Result<Vec<RedundantIndex>> {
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

pub(crate) enum Explained {
	Plan(Value),
	/// Not tried: the login can't keep a failed attempt out of the server's log.
	Logged,
	/// The server reported this code.
	Refused(String),
}

/// Plans one statement without running it. The caller has checked that `text` is a
/// single plannable statement.
pub(crate) async fn explain(db: &mut Connection, text: &str) -> Result<Explained> {
	let mut tx = db.begin().await?;
	tx.execute(
		"SET /* edd-performance */ TRANSACTION READ ONLY; SET LOCAL statement_timeout = '2s'; SET LOCAL lock_timeout = '250ms'",
	)
	.await?;
	let outcome = if let Err(error) = silence(&mut tx).await {
		refused(error).map(|_| Explained::Logged)
	} else {
		// The extended protocol would resolve `$1` as a parameter to bind, which
		// EXPLAIN (GENERIC_PLAN) exists to avoid, so this uses the simple one.
		// The text is one plannable statement, as the caller checked, so nothing
		// can follow it, and EXPLAIN without ANALYZE doesn't run it.
		let sql =
			format!("EXPLAIN /* edd-performance */ (GENERIC_PLAN, VERBOSE, FORMAT JSON) {text}");
		match (&mut *tx).fetch_one(sqlx::AssertSqlSafe(sql)).await {
			Ok(row) => Ok(Explained::Plan(row.try_get(0)?)),
			Err(error) => refused(error).map(Explained::Refused),
		}
	};
	tx.rollback().await?;
	outcome
}

/// The code of an error that the server reported, which is a reason to store. Anything
/// else means the connection is unusable.
fn refused(error: sqlx::Error) -> Result<String> {
	match error.as_database_error() {
		Some(reported) => Ok(reported.code().unwrap_or_default().into_owned()),
		None => Err(error.into()),
	}
}

/// The server logs the text of a statement that fails, and its error message
/// can quote a value. Both stay out of the log for the rest of the transaction.
async fn silence(db: &mut Connection) -> sqlx::Result<()> {
	db.execute(
		"SET /* edd-performance */ LOCAL log_min_error_statement = 'panic'; SET LOCAL log_min_messages = 'panic'",
	)
	.await?;
	Ok(())
}
