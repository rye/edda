//! What the query performance collector reads from the server and stores.
use super::{Cause, Connection};
use crate::performance::report::SQL;
use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{Connection as _, Executor};

pub(crate) mod server;
mod store;

#[cfg(test)]
pub(crate) use store::RESOLVE_AFTER;
pub(crate) use store::{
	Span, Status, cleanup_failed, findings, history, plans, retain, scanned_tables, status,
	summary, window,
};

/// Session advisory lock held by the one collector of a database.
const COLLECTOR_LOCK: i64 = 3_671_360_060;

/// Bounds what the collector can cost.
pub(crate) async fn configure(db: &mut Connection) -> Result<()> {
	// Losing the last rows in a crash is fine, waiting for a flush is
	// not. The scrubber relies on standard_conforming_strings.
	db.execute(
		"SET /* edd-performance */ statement_timeout = '5s'; SET lock_timeout = '1s';
		SET idle_in_transaction_session_timeout = '10s'; SET synchronous_commit = off;
		SET search_path = pg_catalog, public; SET standard_conforming_strings = on;
		SET max_parallel_workers_per_gather = 0; SET jit = off",
	)
	.await?;
	Ok(())
}

/// Whether this connection now is the one collector. It stays so until it disconnects.
pub(crate) async fn lock(db: &mut Connection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT /* edd-performance */ pg_try_advisory_lock($1)")
			.bind(COLLECTOR_LOCK)
			.fetch_one(db)
			.await?,
	)
}

/// Whether the tables exist. It reads the catalog, which needs no privilege on the
/// schema or the tables.
pub(crate) async fn is_migrated(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT /* edd-performance */ EXISTS (SELECT 1 FROM pg_catalog.pg_class c
			JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
			WHERE n.nspname = 'edda_galaxy' AND c.relname = 'query_collector_status')",
	)
	.fetch_one(db)
	.await?)
}

/// The whole report, as `report.sql` builds it.
pub(crate) async fn report(
	db: &mut Connection,
	hours: i32,
	limit: i64,
	rule: Option<&str>,
) -> Result<Value> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql(
		"SET /* edd-performance */ TRANSACTION READ ONLY; SET LOCAL statement_timeout = '15s'; SET LOCAL lock_timeout = '2s'",
	)
	.execute(&mut *tx)
	.await?;
	if !is_migrated(&mut tx).await? {
		return Ok(json!({
			"collector": {"state": "migration_missing"}, "hours": hours, "windows": 0,
			"finding_counts": {"critical": 0, "warning": 0, "info": 0},
			"findings": [], "statements": [], "storage": null,
		}));
	}
	let report = sqlx::query_scalar(SQL)
		.bind(hours)
		.bind(limit)
		.bind(rule)
		.bind(None::<i64>)
		.fetch_one(&mut *tx)
		.await
		.map_err(|error| {
			if Cause::from(&error) == Cause::NotPermitted {
				anyhow::anyhow!(
					"this login may not read the query performance tables; grant it USAGE on schema edda_galaxy and SELECT on the edda_galaxy.query_* tables"
				)
			} else {
				error.into()
			}
		})?;
	tx.rollback().await?;
	Ok(report)
}

/// The code of an error that the server reported.
pub(crate) fn sqlstate(error: &anyhow::Error) -> Option<String> {
	let error = error.downcast_ref::<sqlx::Error>()?.as_database_error()?;
	error.code().map(std::borrow::Cow::into_owned)
}

/// Describes an error the server reported. Any other one means the connection is
/// unusable, and is passed on.
pub(crate) fn refusal(error: anyhow::Error) -> Result<String> {
	match error.downcast_ref::<sqlx::Error>() {
		Some(sqlx::Error::Database(_)) => Ok(describe(&error)),
		_ => Err(error),
	}
}

/// An error without the server's message, which can quote values.
pub(crate) fn describe(error: &anyhow::Error) -> String {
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
