//! Receipts of the EDDN archives that were read.
use super::{Connection, Fence};
use anyhow::Result;
use chrono::NaiveDate;
use sqlx::Connection as _;
use std::collections::HashSet;

/// The days and families that a scope has.
pub(crate) type Receipts = HashSet<(NaiveDate, String)>;

/// None without the table for them.
pub(crate) async fn receipts(db: &mut Connection, scope_hash: &str) -> Result<Option<Receipts>> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.archive_receipt') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	if !exists {
		return Ok(None);
	}
	let rows =
		sqlx::query_as("SELECT day, family FROM edda_galaxy.archive_receipt WHERE scope_hash = $1")
			.bind(scope_hash)
			.fetch_all(db)
			.await?;
	Ok(Some(rows.into_iter().collect()))
}

/// Whether this connection now is the only one that fills the scope's gaps. It stays so
/// until it disconnects.
pub(crate) async fn lock(db: &mut Connection, scope_hash: &str) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
			.bind(format!("edda archive gaps:{scope_hash}"))
			.fetch_one(db)
			.await?,
	)
}

pub(crate) async fn save_receipt(
	db: &mut Connection,
	fence: Option<&Fence>,
	scope_hash: &str,
	(day, family): (NaiveDate, &str),
	artifact: &str,
	duplicates: i64,
) -> Result<()> {
	let mut tx = db.begin().await?;
	if let Some(fence) = fence {
		fence.check(&mut tx).await?;
	}
	sqlx::query(
		"INSERT INTO edda_galaxy.archive_receipt (scope_hash,day,family,artifact_id,\
		duplicate_messages) VALUES ($1,$2,$3,$4,$5)",
	)
	.bind(scope_hash)
	.bind(day)
	.bind(family)
	.bind(artifact)
	.bind(duplicates)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// The start of the first day that any scope has, and the end of the last one.
pub(crate) async fn span(db: &mut Connection) -> Result<(Option<String>, Option<String>)> {
	Ok(sqlx::query_as(
		"SELECT to_char(min(day), 'YYYY-MM-DD\"T00:00:00.000000Z\"'),
			to_char(max(day) + 1, 'YYYY-MM-DD\"T00:00:00.000000Z\"')
		FROM edda_galaxy.archive_receipt",
	)
	.fetch_one(db)
	.await?)
}
