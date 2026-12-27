//! Everything here that talks to PostgreSQL. The rest of the crate asks these types for
//! what it needs and doesn't use `sqlx`, which `scripts/verify.py boundaries` checks.
mod commander;
mod dashboard;
mod failure;
mod galaxy;
mod options;

pub(crate) use commander::{CommanderDatabase, FenceRow, InterestRow, ScopedPool};
#[cfg(test)]
pub(crate) use dashboard::TABLES;
pub(crate) use dashboard::{
	Command, DashboardDatabase, EddnWorker, Feed, Requested, Table, TileCommand,
};
pub(crate) use failure::Cause;
#[cfg(test)]
pub(crate) use galaxy::{COMPARISON, DEEP_SEARCH};
pub(crate) use galaxy::{GalaxyConfig, GalaxyReader, Snapshot};

/// A connection borrowed from one of the pools.
pub(crate) type Connection = sqlx::pool::PoolConnection<sqlx::Postgres>;

/// Any connection, also one with a transaction that somebody else began.
pub(crate) type Session = sqlx::PgConnection;
