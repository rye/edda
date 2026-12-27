//! What administrators ask of the map's tiles, and what the maintenance service answers.
//! Only the holder of the lease writes.
use super::{Connection, Fence};
use crate::maintenance::tiles::{Command, Kept};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::Connection as _;

/// Whether migration 0099 has been applied, and this login may answer requests and build.
pub(crate) async fn is_available(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT coalesce(has_table_privilege(job, 'SELECT') AND has_table_privilege(job, 'UPDATE')
			AND has_table_privilege(generation, 'SELECT'), false)
		FROM (SELECT to_regclass('edda_galaxy.tile_job') AS job,
			to_regclass('edda_galaxy.explorer_generation') AS generation) AS relation",
	)
	.fetch_one(db)
	.await?)
}

pub(crate) struct Stored {
	pub(crate) command: Option<Command>,
	pub(crate) every_days: Option<i16>,
	pub(crate) kept: Kept,
}

#[derive(sqlx::FromRow)]
struct Row {
	command: Option<String>,
	generation: Option<i64>,
	unscanned_check: Option<String>,
	commanded_at: Option<DateTime<Utc>>,
	every_days: Option<i16>,
	answered_at: Option<DateTime<Utc>>,
	refusal: Option<String>,
	is_wanted: bool,
	wanted_generation: Option<i64>,
	is_automatic: bool,
	wanted_check: Option<String>,
	is_running: bool,
	attempts: i16,
	tried_at: Option<DateTime<Utc>>,
	failure: Option<String>,
	retry_at: Option<DateTime<Utc>>,
	estimate: Option<Value>,
}

/// A name that this version doesn't know counts as none.
fn named<T: DeserializeOwned>(name: Option<String>) -> Option<T> {
	serde_json::from_value(Value::String(name?)).ok()
}

fn name<T: Serialize>(value: Option<T>) -> Result<Option<String>> {
	value
		.map(|value| {
			let name = serde_json::to_value(value)?;
			Ok(name.as_str().context("not a name")?.to_owned())
		})
		.transpose()
}

pub(crate) async fn read(db: &mut Connection) -> Result<Stored> {
	let row: Row = sqlx::query_as(
		"SELECT command, generation, unscanned_check, commanded_at, every_days, answered_at, refusal,
			is_wanted, wanted_generation, is_automatic, wanted_check, is_running, attempts, tried_at,
			failure, retry_at, estimate
		FROM edda_galaxy.tile_job",
	)
	.fetch_one(db)
	.await?;
	let command = row.commanded_at.and_then(|at| {
		Some(Command {
			asked: named(row.command)?,
			generation: row.generation,
			check: named(row.unscanned_check),
			at,
		})
	});
	Ok(Stored {
		command,
		every_days: row.every_days,
		kept: Kept {
			answered_at: row.answered_at,
			refusal: named(row.refusal),
			is_wanted: row.is_wanted,
			wanted_generation: row.wanted_generation,
			is_automatic: row.is_automatic,
			check: named(row.wanted_check),
			is_running: row.is_running,
			attempts: row.attempts,
			tried_at: row.tried_at,
			failure: named(row.failure),
			retry_at: row.retry_at,
			estimate: row
				.estimate
				.and_then(|value| serde_json::from_value(value).ok()),
		},
	})
}

pub(crate) async fn save(
	db: &mut Connection,
	fence: &Fence,
	kept: &Kept,
	status: &Value,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.tile_job SET answered_at = $1, refusal = $2, is_wanted = $3,
			wanted_generation = $4, is_automatic = $5, wanted_check = $6, is_running = $7,
			attempts = $8, tried_at = $9, failure = $10, retry_at = $11,
			estimate = $12, status = $13 || jsonb_build_object('holder', $14::uuid)",
	)
	.bind(kept.answered_at)
	.bind(name(kept.refusal)?)
	.bind(kept.is_wanted)
	.bind(kept.wanted_generation)
	.bind(kept.is_automatic)
	.bind(name(kept.check)?)
	.bind(kept.is_running)
	.bind(kept.attempts)
	.bind(kept.tried_at)
	.bind(name(kept.failure)?)
	.bind(kept.retry_at)
	.bind(kept.estimate.map(serde_json::to_value).transpose()?)
	.bind(status)
	.bind(fence.holder())
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}
