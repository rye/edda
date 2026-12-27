//! Everything in this crate that talks to PostgreSQL with SQL of its own. The rest calls
//! these functions and doesn't use `sqlx`, which `scripts/verify.py boundaries` checks.
//!
//! Merging into the `galaxy` tables is the work of `edd-galaxy-store`.
use anyhow::{Context, Result};
use sqlx::{Connection as _, postgres::PgConnectOptions};

pub(crate) mod archives;
pub(crate) mod baseline;
pub(crate) mod coverage;
mod failure;
pub(crate) mod import_progress;
pub(crate) mod imports;
mod lease;
pub(crate) mod maintenance;
pub(crate) mod performance;
pub(crate) mod schema;
pub(crate) mod sizes;
pub(crate) mod tile_job;
pub(crate) mod tiles;
mod wal;
pub(crate) mod worker_status;
pub(crate) mod write_timing;

pub(crate) use failure::Cause;
pub(crate) use lease::{Fence, Fenced, Lost, TTL};
pub(crate) use wal::{WalFlushed, flush_wal};

pub(crate) type Connection = sqlx::PgConnection;

/// Where a database is, and the login to use there.
#[derive(Clone)]
pub(crate) struct Address(PgConnectOptions);

impl Address {
	pub(crate) fn new(url: Option<&str>) -> Result<Self> {
		let url = url.context("--database-url or DATABASE_URL required")?;
		Ok(Self(edd_pg_session::connect_options(Some(url))?))
	}

	/// The name that PostgreSQL shows for the connections.
	pub(crate) fn named(self, application: &str) -> Self {
		Self(self.0.application_name(application))
	}

	pub(crate) async fn connect(&self) -> Result<Connection> {
		Ok(Connection::connect_with(&self.0).await?)
	}
}

#[cfg(test)]
impl From<PgConnectOptions> for Address {
	fn from(options: PgConnectOptions) -> Self {
		Self(options)
	}
}

pub(crate) async fn connect(url: Option<&str>) -> Result<Connection> {
	Address::new(url)?.connect().await
}

/// The EDDN worker's connection commits asynchronously; `checkpoint::Worker`
/// flushes WAL with one synchronous commit before each ACK publication.
pub(crate) async fn connect_asynchronous(url: Option<&str>) -> Result<Connection> {
	let mut connection = connect(url).await?;
	sqlx::query("SELECT pg_catalog.set_config('synchronous_commit', 'off', false)")
		.execute(&mut connection)
		.await?;
	Ok(connection)
}

/// Sends the queued rollback of a failed transaction now, not with the next query.
pub(crate) async fn settle(db: &mut Connection) {
	let _ = db.ping().await;
}

pub(crate) async fn close(db: Connection) -> Result<()> {
	Ok(db.close().await?)
}

async fn short_timeout(db: &mut Connection) -> Result<()> {
	sqlx::query("SET LOCAL statement_timeout = '1s'")
		.execute(db)
		.await?;
	Ok(())
}
