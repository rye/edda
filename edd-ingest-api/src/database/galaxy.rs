//! Reads of the typed `galaxy` tables through a login that cannot write.
use super::{Connection, options};
use anyhow::{Context, Result};
use edd_catalog::reader_scope::IDLE_TRANSACTION_TIMEOUT;
use edd_galaxy_model::address::SystemAddress;
use edd_galaxy_search::{BatchRead, DEFAULT_TIME, is_ready, measure};
use serde_json::{Map, Value};
use sqlx::{
	Connection as _, PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{collections::HashMap, time::Duration};

#[derive(Clone, Copy, Default)]
pub(crate) struct GalaxyConfig<'a> {
	pub(crate) database: Option<&'a str>,
	pub(crate) user: Option<&'a str>,
	pub(crate) host: Option<&'a str>,
	pub(crate) port: Option<u16>,
	pub(crate) allow_privileged_login: bool,
}

/// The galaxy database, as a login that may only read. It connects when first used.
#[derive(Clone)]
pub(crate) struct GalaxyReader(PgPool, Sessions);

/// What becomes of a connection after its use.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sessions {
	Kept,
	/// It is closed, also in the middle of a statement, which then ends soon.
	SingleUse,
}

/// What the sessions of comparisons are called.
pub(crate) const COMPARISON: &str = "edd-api-galaxy-comparison";
/// How often the server looks whether anybody still waits for a comparison.
const CHECK_CLIENT: (&str, &str) = ("client_connection_check_interval", "500");

impl GalaxyReader {
	/// None when no database is configured.
	pub(crate) fn new(config: GalaxyConfig<'_>) -> Result<Option<Self>> {
		Ok(Self::options(config)?
			.map(|options| Self::with_options(options, config.allow_privileged_login)))
	}

	/// The same database for comparisons that nobody waits for, with connections of
	/// their own. The login has to pass the audit.
	pub(crate) fn for_comparisons(config: GalaxyConfig<'_>) -> Result<Self> {
		anyhow::ensure!(
			!config.allow_privileged_login,
			"search comparisons need a galaxy login that can only read: remove galaxy_allow_privileged_login"
		);
		let options = Self::options(config)?
			.context("search comparisons need galaxy_database and galaxy_user")?
			.application_name(COMPARISON)
			.options([CHECK_CLIENT]);
		Ok(Self(audited_pool(options), Sessions::SingleUse))
	}

	fn options(config: GalaxyConfig<'_>) -> Result<Option<PgConnectOptions>> {
		match (config.database, config.user) {
			(None, None)
				if config.host.is_none()
					&& config.port.is_none()
					&& !config.allow_privileged_login =>
			{
				Ok(None)
			}
			(Some(database), Some(user)) => {
				anyhow::ensure!(
					!database.is_empty()
						&& !["postgres", "template0", "template1"].contains(&database)
						&& !user.is_empty(),
					"use a dedicated galaxy database and an existing login"
				);
				options::connect_options("galaxy", database, user, config.host, config.port)
					.map(Some)
			}
			_ => anyhow::bail!("galaxy database and reader user must be configured together"),
		}
	}

	pub(crate) fn with_options(options: PgConnectOptions, allow_privileged_login: bool) -> Self {
		let options = options.application_name("edd-api-galaxy-reader");
		if allow_privileged_login {
			let pool = PgPoolOptions::new()
				.max_connections(2)
				.acquire_timeout(Duration::from_secs(3))
				.connect_lazy_with(options.options([
					("default_transaction_read_only", "on"),
					("edda.galaxy_layout", "legacy"),
					("statement_timeout", "5000"),
					IDLE_TRANSACTION_TIMEOUT,
					("work_mem", "4MB"),
					("search_path", "pg_catalog,public"),
				]));
			return Self(pool, Sessions::Kept);
		}
		Self(audited_pool(options), Sessions::Kept)
	}

	/// How many connections are in use or being opened.
	pub(crate) fn in_use(&self) -> usize {
		(self.0.size() as usize).saturating_sub(self.0.num_idle())
	}

	/// A connection that may lead to a database without the typed tables.
	pub(crate) async fn acquire(&self) -> Result<Connection> {
		let _waiting = measure::pool_wait();
		let mut db = self.0.acquire().await?;
		if self.1 == Sessions::SingleUse {
			db.close_on_drop();
		}
		Ok(db)
	}

	/// A connection to a database that has the typed tables, or None.
	pub(crate) async fn connect(&self) -> Result<Option<Connection>> {
		let mut db = self.acquire().await?;
		Ok(is_ready(&mut db).await?.then_some(db))
	}

	/// Where each system is, in the order asked.
	pub(crate) async fn positions(
		&self,
		systems: &[(String, Option<SystemAddress>)],
	) -> Result<Vec<Option<[f64; 3]>>> {
		edd_galaxy_search::positions(&mut *self.acquire().await?, systems).await
	}

	/// Facts about many systems, all from one moment. None when they would take more
	/// than `most_bytes`.
	pub(crate) async fn batch(
		db: &mut Connection,
		batch: &BatchRead,
		most_bytes: usize,
	) -> Result<Option<HashMap<i64, Map<String, Value>>>> {
		let mut tx = db
			.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.await?;
		sqlx::query("SELECT set_config('statement_timeout', $1, true)")
			.bind(DEFAULT_TIME.as_millis().to_string())
			.execute(&mut *tx)
			.await?;
		let found = edd_galaxy_search::read_batch(&mut tx, batch, most_bytes).await?;
		tx.commit().await?;
		Ok(found)
	}
}

#[cfg(test)]
impl GalaxyReader {
	/// As [`Self::for_comparisons`], without the audit.
	pub(crate) fn unaudited_for_comparisons(options: PgConnectOptions) -> Self {
		let options = options
			.application_name(COMPARISON)
			.options([("default_transaction_read_only", "on"), CHECK_CLIENT]);
		let pool = PgPoolOptions::new().max_connections(2);
		Self(pool.connect_lazy_with(options), Sessions::SingleUse)
	}
}

#[cfg(test)]
impl From<PgPool> for GalaxyReader {
	fn from(pool: PgPool) -> Self {
		Self(pool, Sessions::Kept)
	}
}

/// A pool whose logins cannot do more than read the galaxy.
fn audited_pool(options: PgConnectOptions) -> PgPool {
	edd_catalog::reader_scope::public_reader_pool(
		options.options([("edda.galaxy_layout", "legacy"), ("work_mem", "4MB")]),
		"galaxy reader capability audit refused",
		Some(|db| Box::pin(verify_legacy_galaxy_reader(db))),
	)
}

async fn verify_legacy_galaxy_reader(db: &mut sqlx::PgConnection) -> Result<()> {
	let unsafe_function: bool = sqlx::query_scalar("WITH RECURSIVE reachable(oid) AS (SELECT oid FROM pg_catalog.pg_roles WHERE rolname IN(current_user,session_user) UNION SELECT m.roleid FROM pg_catalog.pg_auth_members m JOIN reachable r ON m.member=r.oid) SELECT EXISTS(SELECT 1 FROM reachable r JOIN pg_catalog.pg_roles role ON role.oid=r.oid CROSS JOIN pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_galaxy' AND p.prosecdef AND pg_catalog.has_function_privilege(role.rolname,p.oid,'EXECUTE'))")
		.fetch_one(db)
		.await?;
	anyhow::ensure!(!unsafe_function, "galaxy reader definer capability refused");
	Ok(())
}

#[cfg(test)]
mod tests;
