//! Reads of the typed `galaxy` tables through a login that cannot write.
use super::{Connection, options};
use anyhow::Result;
use chrono::{DateTime, Utc};
use edd_catalog::reader_scope::IDLE_TRANSACTION_TIMEOUT;
use edd_galaxy_model::address::SystemAddress;
use edd_galaxy_search::{
	BatchRead, CatalogBody, CatalogMark, CatalogRead, DEFAULT_TIME, is_ready, mark_catalog,
	read_catalog, read_catalog_bodies,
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
	/// The oldest first. Another process may face another database, so they are only
	/// in memory.
	marks: Arc<Mutex<VecDeque<CatalogMark>>>,
}

impl GalaxyReader {
	/// None when no database is configured.
	pub(crate) fn new(config: GalaxyConfig<'_>) -> Result<Option<Self>> {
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
				Ok(Some(Self::with_options(
					options::connect_options("galaxy", database, user, config.host, config.port)?,
					config.allow_privileged_login,
				)))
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
		Self::over(edd_catalog::reader_scope::public_reader_pool(
			options.options([("edda.galaxy_layout", "legacy"), ("work_mem", "4MB")]),
			"galaxy reader capability audit refused",
			Some(|db| Box::pin(verify_legacy_galaxy_reader(db))),
		))
	}

	fn over(pool: PgPool) -> Self {
		Self {
			pool,
			marks: Arc::default(),
		}
	}

	/// A connection that may lead to a database without the typed tables.
	pub(crate) async fn acquire(&self) -> Result<Connection> {
		Ok(self.pool.acquire().await?)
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
impl From<PgPool> for GalaxyReader {
	fn from(pool: PgPool) -> Self {
		Self::over(pool)
	}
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
