//! Things that tests need and that clean up after themselves: databases and a mail server.
//!
//! # Which database to use
//!
//! - [`TestDatabase`] is an empty database on a PostgreSQL server that already runs. It is
//!   quick, but the server must be there, and its roles are shared with everything else on
//!   it.
//! - `IsolatedPostgres` (Unix only) starts a PostgreSQL server that belongs to the test
//!   alone, in a new directory. It needs the PostgreSQL programs, but no running server. Use
//!   it for tests that stop or crash the server, change its settings, or must not touch the
//!   server of the computer. Its `create_database` returns an `IsolatedDatabase`.
//!
//! Both start empty. The test applies the migrations that it needs. The random names let
//! tests run beside each other.
//!
//! Cleaning up happens when the values are dropped, which includes a test that panics. It
//! does not happen if the test process is killed. Then the database or the directory
//! remains.
//!
//! # Other parts
//!
//! - [`MailServer`] receives the mail that the code under test sends.
//! - `signal` (Unix only) sends a signal to a program that the test started.
//! - `src/eddington.rs` is not part of this crate. Tests include it with `#[path]`, and call
//!   its function `command` to start the `eddington` program. It does not build the program,
//!   so run `cargo build -p eddington` before. The program is looked for in the folder of the
//!   build, or is the one that `EDDINGTON_TEST_BINARY` names.
use anyhow::{Context, Result, ensure};
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::time::Duration;
#[cfg(unix)]
mod isolated_postgres;
mod mail;
#[cfg(unix)]
mod signal;
#[cfg(unix)]
pub use isolated_postgres::{IsolatedDatabase, IsolatedPostgres};
pub use mail::{Mail, MailServer};
#[cfg(unix)]
pub use signal::signal;

/// A database for one test, on the PostgreSQL server that the environment names.
///
/// The server is the one that `PGHOST`, `PGPORT`, `PGUSER` and the other PostgreSQL
/// variables select, or the local one without them. The user must be allowed to create
/// databases.
///
/// Dropping the value deletes the database, even if there are still connections to it, and
/// then the roles of [`register_role_cleanup`](Self::register_role_cleanup). It blocks
/// until that is done, for at most about 8 seconds. If it fails, it only prints a message to
/// the standard error output.
#[derive(Debug)]
pub struct TestDatabase {
	name: String,
	roles: Vec<String>,
}
impl TestDatabase {
	/// Creates an empty database with a random name.
	///
	/// It connects to the database `postgres` of the server to do so.
	///
	/// # Errors
	///
	/// Returns an error if the server can't be reached, or refuses to create a database.
	pub async fn create() -> Result<Self> {
		let name = format!("edd_test_{}", uuid::Uuid::new_v4().simple());
		let mut admin = PgConnection::connect_with(&PgConnectOptions::new().database("postgres"))
			.await
			.context("connect test database administrator")?;
		sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
			.execute(&mut admin)
			.await?;
		Ok(Self {
			name,
			roles: vec![],
		})
	}
	/// The name of the database: `edd_test_` and 32 hexadecimal digits.
	#[must_use]
	pub fn name(&self) -> &str {
		&self.name
	}
	/// How to connect to the database, for example to open a pool.
	///
	/// The server and the user come from the environment, as for [`create`](Self::create).
	/// Change the user to test what a restricted role may do.
	#[must_use]
	pub fn options(&self) -> PgConnectOptions {
		PgConnectOptions::new().database(&self.name)
	}
	/// Opens a connection with these [`options`](Self::options).
	///
	/// # Errors
	///
	/// Returns an error if the connection fails.
	pub async fn connect(&self) -> Result<PgConnection> {
		Ok(PgConnection::connect_with(&self.options()).await?)
	}
	/// Has these roles deleted together with the database.
	///
	/// Roles belong to the whole server, so those that a test creates would remain. Call it
	/// before you create them. A role that does not exist in the end is no problem.
	///
	/// The list replaces an earlier one. So that no other role can be deleted by mistake,
	/// each name must begin with the [`name`](Self::name) of the database and an underscore.
	///
	/// # Errors
	///
	/// Returns an error, and keeps the earlier list, if there are more than 16 names, or one
	/// lacks that beginning, is longer than 63 bytes, or contains anything but lowercase
	/// ASCII letters, digits and underscores.
	pub fn register_role_cleanup(&mut self, names: Vec<String>) -> Result<()> {
		ensure!(
			names.len() <= 16
				&& names
					.iter()
					.all(|name| name.starts_with(&format!("{}_", self.name))
						&& name.len() <= 63
						&& name
							.bytes()
							.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')),
			"test role cleanup must be scoped to this disposable database"
		);
		self.roles = names;
		Ok(())
	}
}
impl Drop for TestDatabase {
	fn drop(&mut self) {
		let name = self.name.clone();
		let roles = self.roles.clone();
		// Cleanup runs even after a panic and never targets a caller-provided name.
		// A separate thread permits cleanup from within an async test runtime.
		let result = std::thread::spawn(move || -> Result<()> {
			let runtime = tokio::runtime::Builder::new_current_thread()
				.enable_all()
				.build()?;
			runtime.block_on(async {
				tokio::time::timeout(Duration::from_secs(8), async {
					let mut admin =
						PgConnection::connect_with(&PgConnectOptions::new().database("postgres"))
							.await?;
					sqlx::query(sqlx::AssertSqlSafe(format!(
						"DROP DATABASE {name} WITH (FORCE)"
					)))
					.execute(&mut admin)
					.await?;
					for role in roles {
						sqlx::query(sqlx::AssertSqlSafe(format!("DROP ROLE IF EXISTS {role}")))
							.execute(&mut admin)
							.await?;
					}
					Ok::<_, anyhow::Error>(())
				})
				.await
				.context("temporary database cleanup timed out")?
			})
		})
		.join();
		if !matches!(result, Ok(Ok(()))) {
			eprintln!(
				"Temporary Eddington test database cleanup failed; inspect test diagnostics."
			);
		}
	}
}
