//! The database that galaxy sync writes, as the dashboard shows and maintains it.
use super::options;
use crate::dashboard::Options;
use anyhow::Result;
use sqlx::{
	PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::time::Duration;

mod eddn;
mod feeds;
mod storage;
mod tiles;

pub(crate) use eddn::EddnWorker;
pub(crate) use feeds::{Feed, Requested};
#[cfg(test)]
pub(crate) use storage::TABLES;
pub(crate) use storage::{Command, Table};
pub(crate) use tiles::TileCommand;

/// It connects when first used.
#[derive(Clone)]
pub(crate) struct DashboardDatabase(PgPool);

impl DashboardDatabase {
	/// None when no database is configured.
	pub(crate) fn new(options: &Options) -> Result<Option<Self>> {
		Ok(connect_options(options)?.map(|options| {
			Self(
				PgPoolOptions::new()
					.max_connections(2)
					.acquire_timeout(Duration::from_secs(3))
					.connect_lazy_with(options),
			)
		}))
	}
}

#[cfg(test)]
impl From<PgPool> for DashboardDatabase {
	fn from(pool: PgPool) -> Self {
		Self(pool)
	}
}

fn connect_options(chosen: &Options) -> Result<Option<PgConnectOptions>> {
	let (Some(database), Some(user)) = (&chosen.database, &chosen.maintenance_user) else {
		anyhow::ensure!(
			chosen.database.is_none()
				&& chosen.maintenance_user.is_none()
				&& chosen.database_host.is_none()
				&& chosen.database_port.is_none(),
			"dashboard database and maintenance user must be configured together"
		);
		return Ok(None);
	};
	anyhow::ensure!(
		!["postgres", "template0", "template1", ""].contains(&database.as_str())
			&& !user.is_empty()
			&& [database, user].into_iter().all(|part| {
				!part
					.chars()
					.any(|ch| ch.is_control() || matches!(ch, ':' | '=' | '/' | '?' | '#'))
			}),
		"select a dashboard database and existing maintenance login using plain names"
	);
	let connection = options::connect_options(
		"dashboard",
		database,
		user,
		chosen.database_host.as_deref(),
		chosen.database_port,
	)?;
	Ok(Some(
		connection
			.application_name("edd-dashboard-maintenance")
			.options([
				// The login may be one that otherwise only reads.
				("default_transaction_read_only", "off"),
				("statement_timeout", "30000"),
				("lock_timeout", "1000"),
				// A request canceled during BEGIN can leave its transaction open.
				// Longer than any request may take, so it never ends one in use.
				("idle_in_transaction_session_timeout", "40000"),
				("search_path", "pg_catalog,pg_temp"),
			]),
	))
}

#[cfg(test)]
mod tests;
