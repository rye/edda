//! The first full dump in an empty database, which `edd-galaxy-store` loads.
use super::Connection;
use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::{Connection as _, Postgres, Transaction};

/// The transaction that creates the galaxy tables and binds them to their owner.
pub(crate) struct Creation<'a> {
	tx: Transaction<'a, Postgres>,
	created_at: DateTime<Utc>,
}

impl<'a> Creation<'a> {
	pub(crate) async fn start(db: &'a mut Connection) -> Result<Self> {
		let mut tx = db.begin().await?;
		edd_galaxy_store::create_tables(&mut tx).await?;
		let created_at = created_at(&mut tx).await?;
		Ok(Self { tx, created_at })
	}

	pub(crate) fn created_at(&self) -> DateTime<Utc> {
		self.created_at
	}

	pub(crate) async fn bind(&mut self, identity: &str) -> Result<()> {
		edd_galaxy_store::baseline::bind(&mut self.tx, identity, true).await
	}

	pub(crate) async fn commit(self) -> Result<()> {
		Ok(self.tx.commit().await?)
	}
}

pub(crate) async fn exists(db: &mut Connection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT to_regnamespace('galaxy') IS NOT NULL")
			.fetch_one(db)
			.await?,
	)
}

/// When the galaxy tables were created, which tells one database from another.
pub(crate) async fn created_at(db: &mut Connection) -> Result<DateTime<Utc>> {
	Ok(
		sqlx::query_scalar("SELECT applied_at FROM galaxy.migration WHERE version = 69")
			.fetch_one(db)
			.await?,
	)
}

/// Whether a full sync has the database already.
pub(crate) async fn is_claimed(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT EXISTS (SELECT FROM galaxy.progress WHERE task LIKE 'full-sync %')",
	)
	.fetch_one(db)
	.await?)
}

/// Lets the server notice a disconnected client during a long index build.
pub(crate) async fn notice_disconnects(db: &mut Connection) -> Result<()> {
	sqlx::query("SET client_connection_check_interval = '5s'")
		.execute(db)
		.await?;
	Ok(())
}

/// How far a source is merged. None if nothing of it is.
pub(crate) async fn position(db: &mut Connection, source: &str) -> Result<Option<i64>> {
	Ok(
		sqlx::query_scalar("SELECT position FROM galaxy.source_position WHERE source = $1")
			.bind(source)
			.fetch_optional(db)
			.await?,
	)
}

pub(crate) async fn forget_position(db: &mut Connection, source: &str) -> Result<()> {
	sqlx::query("DELETE FROM galaxy.source_position WHERE source = $1")
		.bind(source)
		.execute(db)
		.await?;
	Ok(())
}

/// The newest time of a system up to `until`.
pub(crate) async fn newest_system(
	db: &mut Connection,
	until: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
	Ok(
		sqlx::query_scalar("SELECT max(updated_at) FROM galaxy.system WHERE updated_at <= $1")
			.bind(until)
			.fetch_one(db)
			.await?,
	)
}

/// Batches of the dump that are committed.
pub(crate) async fn batches(db: &mut Connection) -> Result<i64> {
	Ok(
		sqlx::query_scalar("SELECT count(*) FROM galaxy.progress WHERE task = 'load'")
			.fetch_one(db)
			.await?,
	)
}

/// The receipt and the batches of a dump that was loaded completely.
pub(crate) async fn sealed_stream(db: &mut Connection) -> Result<Option<(String, i64)>> {
	Ok(sqlx::query_as(
		"SELECT task, step FROM galaxy.progress WHERE task LIKE 'verified-stream %' LIMIT 1",
	)
	.fetch_optional(db)
	.await?)
}
