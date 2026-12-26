//! Generic PostgreSQL session boundaries, and descriptions of errors that are
//! safe to print. No component locks, role policy, application schemas, GUC
//! changes, migration or transaction mutation.
use anyhow::{Context, Result, ensure};
use sqlx::{Connection, PgConnection, Postgres, Row, Transaction};

mod cause_log;
mod connect;
mod safe_cause;
pub use cause_log::CauseLog;
pub use connect::{connect_options, set_default_application_name};
pub use safe_cause::safe_cause;

fn idle_samples(first: (i32, &str), second: (i32, &str)) -> Result<()> {
	ensure!(
		first.0 == second.0 && !first.1.is_empty() && !second.1.is_empty() && first.1 != second.1,
		"operation requires one stable idle PostgreSQL backend, without an outer transaction"
	);
	Ok(())
}

/// Require an idle backend before opening an operation's own transaction.
/// Two independent autocommit statements have different virtual transaction
/// IDs; `SQLx` or literal BEGIN retains one. Missing/ambiguous metadata and a
/// changed backend PID fail closed. Qualified metadata operators do not depend
/// on the caller's search path. No global XID is assigned and none of the
/// caller's work is committed or rolled back.
///
/// # Errors
/// Returns an error if the connection already has a transaction or the backend probe fails.
pub async fn ensure_idle_connection(db: &mut PgConnection) -> Result<()> {
	ensure!(
		!db.is_in_transaction(),
		"operation requires its own idle SQL connection"
	);
	let first = sample(db).await?;
	let second = sample(db).await?;
	idle_samples((first.0, &first.1), (second.0, &second.1))
}

async fn sample(db: &mut PgConnection) -> Result<(i32, String)> {
	let rows = sqlx::query(
		"SELECT pg_catalog.pg_backend_pid() AS pid,
                    l.virtualtransaction::pg_catalog.text AS vxid
             FROM pg_catalog.pg_locks l
             WHERE l.pid OPERATOR(pg_catalog.=) pg_catalog.pg_backend_pid()
               AND l.locktype OPERATOR(pg_catalog.=) 'virtualxid'::pg_catalog.text
               AND l.mode OPERATOR(pg_catalog.=) 'ExclusiveLock'::pg_catalog.text
               AND l.granted
             LIMIT 2",
	)
	.fetch_all(db)
	.await?;
	ensure!(
		rows.len() == 1,
		"operation requires unambiguous own virtual transaction metadata"
	);
	Ok((
		rows[0].try_get("pid")?,
		rows[0]
			.try_get::<Option<String>, _>("vxid")?
			.context("own virtual transaction is missing")?,
	))
}

fn active_samples(first: (i32, &str), second: (i32, &str)) -> Result<()> {
	ensure!(
		first.0 == second.0 && !first.1.is_empty() && first.1 == second.1,
		"operation requires one stable active PostgreSQL transaction"
	);
	Ok(())
}

/// Check actual backend transaction continuity through a typed borrow. Tracking
/// depth alone is insufficient after caller-issued literal COMMIT/ROLLBACK.
/// This performs two bounded SELECT result reads; it opens/closes no transaction,
/// changes no GUC and assigns no global XID. It does not attest top-level ownership,
/// isolation, read-only mode, snapshot import/export, role, quiescence or deadlines.
///
/// # Errors
/// Returns an error if the `SQLx` transaction cannot be confirmed on the PostgreSQL backend.
pub async fn ensure_active_transaction(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
	let first = sample(tx).await?;
	let second = sample(tx).await?;
	active_samples((first.0, &first.1), (second.0, &second.1))
}

/// Component workflows may join an explicitly SQLx-owned transaction.
/// An untracked literal BEGIN must still be refused before begin/commit could
/// accidentally commit the caller's work. The component chooses whether this
/// composition is appropriate; this helper does not open a transaction.
///
/// # Errors
/// Returns an error if the session is in an unmanaged transaction or the backend probe
/// fails.
pub async fn ensure_typed_or_idle_connection(db: &mut PgConnection) -> Result<()> {
	if !db.is_in_transaction() {
		ensure_idle_connection(db).await?;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::{active_samples, idle_samples};
	#[test]
	fn transaction_probe_refuses_outer_transaction_or_backend_switch() {
		assert!(idle_samples((1, "3/1"), (1, "3/2")).is_ok());
		assert!(idle_samples((1, "3/1"), (1, "3/1")).is_err());
		assert!(idle_samples((1, "3/1"), (2, "4/2")).is_err());
		assert!(idle_samples((1, ""), (1, "3/2")).is_err());
	}
	#[test]
	fn active_probe_requires_matching_nonempty_backend_transaction_samples() {
		assert!(active_samples((1, "3/1"), (1, "3/1")).is_ok());
		assert!(active_samples((1, "3/1"), (1, "3/2")).is_err());
		assert!(active_samples((1, "3/1"), (2, "3/1")).is_err());
		assert!(active_samples((1, ""), (1, "")).is_err());
		assert!(active_samples((1, "3/1"), (1, "")).is_err());
	}
}
