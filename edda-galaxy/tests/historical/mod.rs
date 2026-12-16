//! Build a galaxy schema the way an earlier release did: run the original
//! migration files and record each shape with the query that release used.
use anyhow::{Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

/// `shape.sql` as it was before migration 0059 renamed any relation.
pub const SHAPE: &str = include_str!("../fixtures/shape-0058.sql");
pub const TRANSACTIONAL: [i32; 13] = [36, 44, 45, 47, 48, 49, 51, 52, 53, 54, 56, 57, 58];

pub fn migration(version: i32) -> Result<String> {
	let prefix = format!("{version:04}_galaxy_");
	let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/../migrations");
	for entry in std::fs::read_dir(directory)? {
		let path = entry?.path();
		if path
			.file_name()
			.and_then(|name| name.to_str())
			.is_some_and(|name| name.starts_with(&prefix))
		{
			return Ok(std::fs::read_to_string(path)?);
		}
	}
	None.with_context(|| format!("no galaxy migration {version}"))
}

pub async fn shape(db: &mut PgConnection, version: i32) -> Result<Value> {
	Ok(sqlx::query_scalar(SHAPE)
		.bind(version)
		.fetch_one(db)
		.await?)
}

pub async fn record(db: &mut PgConnection, version: i32, shape: Value) -> Result<()> {
	let checksum = format!("{:x}", Sha256::digest(migration(version)?.as_bytes()));
	sqlx::query("INSERT INTO edda_galaxy.migration(version,checksum,shape) VALUES($1,$2,$3)")
		.bind(version)
		.bind(checksum)
		.bind(shape)
		.execute(db)
		.await?;
	Ok(())
}

/// Install every transactional migration up to and including `through`.
pub async fn install(db: &mut PgConnection, through: i32) -> Result<()> {
	let mut tx = db.begin().await?;
	for version in TRANSACTIONAL {
		if version > through {
			break;
		}
		sqlx::raw_sql(sqlx::AssertSqlSafe(migration(version)?))
			.execute(&mut *tx)
			.await?;
		let shape = shape(&mut tx, version).await?;
		record(&mut tx, version, shape).await?;
	}
	tx.commit().await?;
	Ok(())
}

/// Run the documented rollback of migration 0064. It sets its own timeouts and
/// expects its session to end, so put the caller's back.
pub async fn undo_drop(db: &mut PgConnection) -> Result<()> {
	let (lock, statement): (String, String) = sqlx::query_as(
		"SELECT current_setting('lock_timeout'),current_setting('statement_timeout')",
	)
	.fetch_one(&mut *db)
	.await?;
	// Each concurrent statement needs a message of its own.
	let (indexes, views) = include_str!("../../src/rollback_0064.sql")
		.split_once("BEGIN;")
		.context("rollback statements")?;
	for statement in indexes.split_inclusive(";\n") {
		sqlx::raw_sql(statement).execute(&mut *db).await?;
	}
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("BEGIN;{views}")))
		.execute(&mut *db)
		.await?;
	sqlx::query(
		"SELECT set_config('lock_timeout',$1,false),set_config('statement_timeout',$2,false)",
	)
	.bind(lock)
	.bind(statement)
	.execute(db)
	.await?;
	Ok(())
}

/// Complete one online index migration.
pub async fn install_online(db: &mut PgConnection, version: i32) -> Result<()> {
	// Only 0050 builds two indexes, and each needs its own statement.
	let sql = migration(version)?;
	let statements: Vec<_> = match version {
		50 => sql.split_inclusive(';').collect(),
		_ => vec![sql.as_str()],
	};
	for statement in statements {
		if !statement.trim().is_empty() {
			sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
				.execute(&mut *db)
				.await?;
		}
	}
	let shape = shape(db, 36).await?;
	record(db, version, shape).await
}
