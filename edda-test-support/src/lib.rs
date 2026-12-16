//! Disposable PostgreSQL test lifecycle; no business SQL or live database names.
use anyhow::{Context, Result, ensure};
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::time::Duration;
#[cfg(unix)]
mod isolated_postgres;
#[cfg(unix)]
pub use isolated_postgres::{IsolatedDatabase, IsolatedPostgres};

/// Drops the tables of `edda_galaxy` that hold facts about the galaxy, so that a
/// test proves that nothing reads them. Tiles, status and snapshots stay.
///
/// # Errors
///
/// Returns an error if a table is missing already.
pub async fn drop_retained_tables(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(
		"DROP TABLE edda_galaxy.entity, edda_galaxy.evidence, edda_galaxy.system_record_chunk,
			edda_galaxy.system_record_location, edda_galaxy.body_signal, edda_galaxy.body_value,
			edda_galaxy.body_footfall, edda_galaxy.body_organic, edda_galaxy.station_stock",
	)
	.execute(db)
	.await?;
	Ok(())
}

pub struct TestDatabase {
	name: String,
	roles: Vec<String>,
}
impl TestDatabase {
	/// # Errors
	///
	/// Returns an error if the disposable database cannot be created.
	pub async fn create() -> Result<Self> {
		let name = format!("edda_test_{}", uuid::Uuid::new_v4().simple());
		let mut admin = PgConnection::connect_with(&PgConnectOptions::new().database("postgres"))
			.await
			.context("connect test database administrator")?;
		sqlx::query(&format!("CREATE DATABASE {name}"))
			.execute(&mut admin)
			.await?;
		Ok(Self {
			name,
			roles: vec![],
		})
	}
	#[must_use]
	pub fn name(&self) -> &str {
		&self.name
	}
	#[must_use]
	pub fn options(&self) -> PgConnectOptions {
		PgConnectOptions::new().database(&self.name)
	}
	/// # Errors
	///
	/// Returns an error if the database connection fails or times out.
	pub async fn connect(&self) -> Result<PgConnection> {
		Ok(PgConnection::connect_with(&self.options()).await?)
	}
	/// Only roles derived from this program-generated disposable DB may be
	/// registered. Cleanup never targets caller-selected live role names.
	///
	/// # Errors
	///
	/// Returns an error if the role does not satisfy the disposable cleanup naming policy.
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
					sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
						.execute(&mut admin)
						.await?;
					for role in roles {
						sqlx::query(&format!("DROP ROLE IF EXISTS {role}"))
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
			eprintln!("Temporary Edda test database cleanup failed; inspect test diagnostics.");
		}
	}
}
