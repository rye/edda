//! Reads of the typed `galaxy` tables through a login that cannot write.
use super::{Connection, options};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use edd_catalog::reader_scope::IDLE_TRANSACTION_TIMEOUT;
use edd_galaxy_model::address::SystemAddress;
use edd_galaxy_search::{
	BatchRead, CatalogBody, CatalogMark, CatalogRead, DEFAULT_TIME, is_ready, mark_catalog,
	measure, qualify::Environment, read_catalog, read_catalog_bodies,
};
use serde_json::{Map, Value};
use sqlx::{
	Connection as _, PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
	collections::{HashMap, VecDeque},
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::sync::watch;

#[derive(Clone, Copy, Default)]
pub(crate) struct GalaxyConfig<'a> {
	pub(crate) database: Option<&'a str>,
	pub(crate) user: Option<&'a str>,
	pub(crate) host: Option<&'a str>,
	pub(crate) port: Option<u16>,
	pub(crate) allow_privileged_login: bool,
}

/// How often to mark the catalog. It bounds how recently something can have been
/// stored and still be known to be older than a plot.
const MARK_EVERY: Duration = Duration::from_secs(60);
/// A day of marks, for routes that arrive late.
const MARKS: usize = 24 * 60;

/// The galaxy database, as a login that may only read. It connects when first used.
#[derive(Clone)]
pub(crate) struct GalaxyReader {
	pool: PgPool,
	sessions: Sessions,
	/// The oldest first. Another process may face another database, so they are only
	/// in memory.
	marks: Arc<Mutex<VecDeque<CatalogMark>>>,
}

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
		Ok(Self::single_use(audited_pool(options)))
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
			return Self::over(pool);
		}
		Self::over(audited_pool(options))
	}

	/// How many connections are in use or being opened.
	pub(crate) fn in_use(&self) -> usize {
		(self.pool.size() as usize).saturating_sub(self.pool.num_idle())
	}

	/// Whether the next one who needs a connection has to wait for it.
	pub(crate) fn is_exhausted(&self) -> bool {
		self.in_use() >= self.pool.options().get_max_connections() as usize
	}

	fn single_use(pool: PgPool) -> Self {
		Self {
			sessions: Sessions::SingleUse,
			..Self::over(pool)
		}
	}

	fn over(pool: PgPool) -> Self {
		Self {
			pool,
			sessions: Sessions::Kept,
			marks: Arc::default(),
		}
	}

	/// A connection that may lead to a database without the typed tables.
	pub(crate) async fn acquire(&self) -> Result<Connection> {
		let _waiting = measure::pool_wait();
		let mut db = self.pool.acquire().await?;
		if self.sessions == Sessions::SingleUse {
			db.close_on_drop();
		}
		Ok(db)
	}

	/// A connection to a database that has the typed tables, or None.
	pub(crate) async fn connect(&self) -> Result<Option<Connection>> {
		let mut db = self.acquire().await?;
		Ok(is_ready(&mut db).await?.then_some(db))
	}

	/// What the database looks like to searches. It reads only catalogs.
	pub(crate) async fn environment(&self, deployment: &str) -> Result<Environment> {
		Environment::read(&mut *self.acquire().await?, deployment).await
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

	/// Marks the catalog until the shutdown, so that [`Self::catalog`] can tell what
	/// was in it before. A mark that fails leaves a gap, which proves nothing.
	pub(crate) async fn keep_marks(self, mut shutdown: watch::Receiver<bool>) {
		let mut every = tokio::time::interval(MARK_EVERY);
		every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
		loop {
			tokio::select! {
				_ = shutdown.wait_for(|stop| *stop) => return,
				_ = every.tick() => {}
			}
			// The pool logs why it can't connect.
			let _unmarked = self.mark().await;
		}
	}

	pub(crate) async fn mark(&self) -> Result<()> {
		let mark = mark_catalog(&mut *self.acquire().await?).await?;
		if let Ok(mut marks) = self.marks.lock() {
			if marks.len() == MARKS {
				marks.pop_front();
			}
			marks.push_back(mark);
		}
		Ok(())
	}

	/// The newest mark that is not after `until`.
	fn marked(&self, until: DateTime<Utc>) -> Option<CatalogMark> {
		let marks = self.marks.lock().ok()?;
		marks.iter().rev().find(|mark| mark.at() <= until).cloned()
	}

	/// What the catalog has about the systems now, and whether it had them at a mark
	/// that is not after `before`.
	pub(crate) async fn catalog(
		&self,
		addresses: &[i64],
		before: DateTime<Utc>,
		most_bytes: usize,
	) -> Result<CatalogRead> {
		let mark = self.marked(before);
		let mut db = self
			.connect()
			.await?
			.ok_or_else(|| anyhow::anyhow!("the galaxy tables are not ready"))?;
		let mut tx = db
			.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.await?;
		let read = read_catalog(&mut tx, addresses, mark.as_ref(), most_bytes).await?;
		tx.commit().await?;
		read.ok_or_else(|| anyhow::anyhow!("the catalog's answer is too large"))
	}

	/// What the catalog has about the systems now, with each star and planet.
	pub(crate) async fn catalog_with_bodies(
		&self,
		addresses: &[i64],
		most_bytes: usize,
	) -> Result<(CatalogRead, HashMap<i64, Vec<CatalogBody>>)> {
		let mut db = self
			.connect()
			.await?
			.ok_or_else(|| anyhow::anyhow!("the galaxy tables are not ready"))?;
		let mut tx = db
			.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.await?;
		let read = read_catalog(&mut tx, addresses, None, most_bytes).await?;
		let bodies = read_catalog_bodies(&mut tx, addresses, most_bytes).await?;
		tx.commit().await?;
		read.zip(bodies)
			.ok_or_else(|| anyhow::anyhow!("the catalog's answer is too large"))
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
		Self::single_use(pool.connect_lazy_with(options))
	}
}

#[cfg(test)]
impl From<PgPool> for GalaxyReader {
	fn from(pool: PgPool) -> Self {
		Self::over(pool)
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
