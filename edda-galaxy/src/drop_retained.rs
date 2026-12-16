//! Migration 0082, which drops the tables that the typed `galaxy` schema
//! replaces. Only an explicit command runs it. Whoever calls [`drop_retained`]
//! has to make sure first that nothing needs the tables any more.
use super::{Connection, Context, PgConnection, Result, Value, ensure, json};
use crate::migration::{check, checksum, has_pending, is_complete};

pub(crate) const VERSION: i32 = 82;
pub(crate) const SQL: &str = include_str!("../../migrations/0082_galaxy_drop_retained.sql");
/// The dropped tables. The cursors only point into the record chunks.
pub const RETAINED_TABLES: [&str; 11] = [
	"entity",
	"evidence",
	"system_record_chunk",
	"system_record_location",
	"body_signal",
	"body_value",
	"body_footfall",
	"body_organic",
	"station_stock",
	"backfill_cursor",
	"backfill_toast_cursor",
];

/// Whether migration 0082 has dropped the tables.
///
/// # Errors
/// Returns an error if the database cannot be read.
pub async fn is_retained_dropped(db: &mut PgConnection) -> Result<bool> {
	let installed: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.migration') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	if !installed {
		return Ok(false);
	}
	Ok(
		sqlx::query_scalar("SELECT EXISTS(SELECT FROM edda_galaxy.migration WHERE version=$1)")
			.bind(VERSION)
			.fetch_one(db)
			.await?,
	)
}

/// # Errors
/// Returns an error that names the cause if the tables were dropped, or if the
/// database cannot be read.
pub async fn ensure_retained(db: &mut PgConnection) -> Result<()> {
	ensure!(
		!is_retained_dropped(db).await?,
		"the retained galaxy tables were dropped from this database (migration {VERSION}); \
		 only the typed tables are left, which a root uses after configure-store typed"
	);
	Ok(())
}

/// What [`drop_retained`] would drop, with sizes, writes and the last read.
///
/// # Errors
/// Returns an error if the database cannot be read.
pub async fn retained_tables(db: &mut PgConnection) -> Result<Vec<Value>> {
	// The times of the last scans are there since PostgreSQL 16.
	Ok(sqlx::query_scalar(
		"SELECT jsonb_build_object(
			'table', 'edda_galaxy.' || c.relname,
			'bytes', pg_total_relation_size(c.oid),
			'estimated_rows', greatest(c.reltuples, 0)::bigint,
			'writes', s.n_tup_ins + s.n_tup_upd + s.n_tup_del,
			'reads', s.seq_scan + coalesce(s.idx_scan, 0),
			'last_read', greatest(to_jsonb(s)->>'last_seq_scan', to_jsonb(s)->>'last_idx_scan'))
		FROM pg_class c JOIN pg_stat_all_tables s ON s.relid = c.oid
		WHERE c.relnamespace = to_regnamespace('edda_galaxy') AND c.relname = ANY($1)
		ORDER BY pg_total_relation_size(c.oid) DESC, c.relname",
	)
	.bind(&RETAINED_TABLES[..])
	.fetch_all(db)
	.await?)
}

/// # Errors
/// Returns an error if the schema is not as recorded, or if one of its migrations
/// is missing or half done.
pub async fn ensure_droppable(db: &mut PgConnection) -> Result<()> {
	ensure_retained(db).await?;
	ensure!(
		is_complete(db).await?,
		"the edda_galaxy schema lacks a migration; run migrate first"
	);
	ensure!(
		!has_pending(db).await?,
		"a migration is half done; finish it with the example migrate-online first"
	);
	// Its adapters read the retained tables.
	let tiered: bool = sqlx::query_scalar(
		"SELECT to_regnamespace('edda_galaxy_v1') IS NOT NULL
			OR to_regnamespace('edda_market') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!tiered,
		"this database has the tiered layout, which needs the retained tables"
	);
	check(db).await
}

/// Drops the tables and records it with `evidence`, or changes nothing. It locks
/// no other table, and gives up if one stays in use for two seconds.
///
/// # Errors
/// As for [`ensure_droppable`], and if a table is in use or something unknown
/// depends on it.
pub async fn drop_retained(db: &mut PgConnection, evidence: &Value) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET LOCAL lock_timeout = '2s'; SET LOCAL search_path = pg_catalog, public")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT pg_advisory_xact_lock(3671360036)")
		.execute(&mut *tx)
		.await
		.context("another galaxy migration is running")?;
	ensure_droppable(&mut tx).await?;
	sqlx::raw_sql(SQL)
		.execute(&mut *tx)
		.await
		.context("the retained tables were not dropped; nothing has changed")?;
	sqlx::query("INSERT INTO edda_galaxy.migration(version,checksum,shape) VALUES($1,$2,$3)")
		.bind(VERSION)
		.bind(checksum(SQL))
		.bind(json!({"dropped": evidence}))
		.execute(&mut *tx)
		.await?;
	check(&mut tx).await?;
	tx.commit().await?;
	Ok(())
}
