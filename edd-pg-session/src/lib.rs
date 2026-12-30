//! Helpers for programs that use PostgreSQL through the crate `sqlx`.
//!
//! They solve three problems that several Eddington programs have:
//!
//! - **Connecting.** [`connect_options`] takes the settings from a URL, the environment
//!   and the password file, mostly as `psql` does. [`set_default_application_name`] gives
//!   the connections a name.
//! - **Transactions.** A function that gets a connection from its caller and commits its
//!   own work must not commit the caller's work too. [`ensure_idle_connection`] and
//!   [`ensure_typed_or_idle_connection`] refuse a connection on which a transaction is
//!   already open.
//! - **Errors in logs.** The text of an error can quote private data. [`safe_cause`]
//!   describes an error without it, and [`CauseLog`] keeps a log from repeating the same
//!   cause.
//!
//! The crate opens no connection itself, and it knows nothing about schemas, logins or
//! migrations.
//!
//! ```
//! use anyhow::anyhow;
//! use edd_pg_session::{CauseLog, safe_cause};
//!
//! let refused = || anyhow!("cannot reach the database");
//! assert_eq!(safe_cause(&refused()), "cannot reach the database");
//! // This message was put together from run-time text, which may be private.
//! let path = "/home/example";
//! assert_eq!(safe_cause(&anyhow!("cannot read {path}")), "internal error");
//!
//! let log = CauseLog::default();
//! assert!(log.failed(&refused()).is_some());
//! assert!(log.failed(&refused()).is_none(), "the log has this cause already");
//! assert!(log.succeeded(), "it works again");
//! ```
use anyhow::{Context, Result, ensure};
use sqlx::{Connection, PgConnection, Row};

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

/// Checks that no transaction is open on a connection.
///
/// Call it in a function that begins and commits its own transaction on a connection from
/// its caller. It also finds a transaction that was begun with a literal `BEGIN`, which
/// `SQLx` does not know about. For that it sends two short queries. It changes nothing,
/// and ends no transaction.
///
/// # Errors
/// Returns an error if a transaction is open, if a query fails, or if the answers don't
/// show clearly that no transaction is open. That can happen behind a proxy that gives
/// each query another server process.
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

/// Checks that a connection has no open transaction, except one that `SQLx` began.
///
/// A function that may also run inside its caller's transaction uses this one. If `SQLx`
/// began the transaction, a further `begin` makes only a savepoint in it, and the caller
/// still decides about the whole. A transaction from a literal `BEGIN` is refused,
/// because the function's own commit would end it.
///
/// # Errors
/// Returns an error if there is a transaction that `SQLx` did not begin, or if
/// [`ensure_idle_connection`] can't tell.
pub async fn ensure_typed_or_idle_connection(db: &mut PgConnection) -> Result<()> {
	if !db.is_in_transaction() {
		ensure_idle_connection(db).await?;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::idle_samples;
	#[test]
	fn transaction_probe_refuses_outer_transaction_or_backend_switch() {
		idle_samples((1, "3/1"), (1, "3/2")).unwrap();
		assert!(idle_samples((1, "3/1"), (1, "3/1")).is_err());
		assert!(idle_samples((1, "3/1"), (2, "4/2")).is_err());
		assert!(idle_samples((1, ""), (1, "3/2")).is_err());
	}
}
