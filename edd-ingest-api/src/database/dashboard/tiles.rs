//! What the page about the map's tiles shows, and what administrators ask of them there.
//! The maintenance service does the work.
use super::{DashboardDatabase, Requested};
use anyhow::Result;
use edd_galaxy::explorer::v3::UnscannedCheck;
use serde_json::{Value, json};
use sqlx::PgConnection;

/// Commands that wait their turn. The names are those of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TileCommand {
	Measure { check: UnscannedCheck },
	Build { check: UnscannedCheck },
	Stop,
	Discard { generation: i64 },
	Publish { generation: i64 },
	RollBack { generation: i64 },
	Remove { generation: i64 },
}

impl TileCommand {
	fn columns(self) -> (&'static str, Option<i64>, Option<UnscannedCheck>) {
		match self {
			Self::Measure { check } => ("measure", None, Some(check)),
			Self::Build { check } => ("build", None, Some(check)),
			Self::Stop => ("stop", None, None),
			Self::Discard { generation } => ("discard", Some(generation), None),
			Self::Publish { generation } => ("publish", Some(generation), None),
			Self::RollBack { generation } => ("roll_back", Some(generation), None),
			Self::Remove { generation } => ("remove", Some(generation), None),
		}
	}
}

/// Migration 0099 creates the table, and grants it to the logins that may ask for dumps.
async fn exists(db: &mut PgConnection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.tile_job') IS NOT NULL")
			.fetch_one(db)
			.await?,
	)
}

async fn can_ask(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT coalesce(has_table_privilege(job, 'SELECT')
			AND has_column_privilege(job, 'commanded_at', 'UPDATE')
			AND has_table_privilege('edda_galaxy.explorer_generation', 'SELECT')
			AND has_column_privilege('edda_galaxy.maintenance_lease', 'holder', 'SELECT'), false)
		FROM (SELECT to_regclass('edda_galaxy.tile_job') AS job) AS relation",
	)
	.fetch_one(db)
	.await?)
}

/// Whether the holder of the lease has written the status. An earlier version of the
/// service, or one that has just started, has not.
const IS_ANSWERED: &str = "EXISTS (SELECT FROM edda_galaxy.maintenance_lease l
	WHERE l.holder::text = j.status->>'holder' AND l.expires_at > clock_timestamp())";

pub(super) async fn read(db: &mut PgConnection) -> Result<Value> {
	if !exists(db).await? {
		return Ok(json!({"status":"migration_required"}));
	}
	if !can_ask(db).await? {
		return Ok(json!({"status":"permission_required"}));
	}
	let job: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"SELECT to_jsonb(j) - 'singleton' || jsonb_build_object('worker_ready', {IS_ANSWERED},
			'is_waiting', coalesce(commanded_at > answered_at, commanded_at IS NOT NULL))
		FROM edda_galaxy.tile_job j"
	)))
	.fetch_one(&mut *db)
	.await?;
	let generations: Vec<(i64, i16, Value, Value, Value)> = sqlx::query_as(
		"SELECT generation, format, to_jsonb(started_at), to_jsonb(completed_at), manifest
		FROM edda_galaxy.explorer_generation WHERE status = 'ready' ORDER BY generation DESC",
	)
	.fetch_all(db)
	.await?;
	let mut visible = ["live", "kept"].into_iter();
	let maps: Vec<Value> = generations
		.into_iter()
		.map(|(generation, format, started_at, completed_at, manifest)| {
			// Going back withdraws a map. Those behind the second one only take space.
			let state = if manifest["withdrawn"] == true {
				"withdrawn"
			} else {
				visible.next().unwrap_or("old")
			};
			json!({
				"generation": generation.to_string(),
				"state": state,
				"format": format,
				"started_at": started_at,
				"completed_at": completed_at,
				"unscanned_check": manifest["unscanned_check"],
				"numbers": edd_galaxy_sync::map_numbers(&manifest),
			})
		})
		.collect();
	Ok(json!({"status":"available","job":job,"maps":maps}))
}

impl DashboardDatabase {
	/// Leaves a command for the maintenance service. Only `Stop` replaces one that waits,
	/// or withdraws it, so that a second administrator can't change what the first asked.
	pub(crate) async fn ask_for_tiles(&self, command: TileCommand) -> Result<Requested> {
		let mut db = self.0.acquire().await?;
		if !can_ask(&mut db).await? {
			return Ok(Requested::Unavailable);
		}
		let (name, generation, check) = command.columns();
		let asked = sqlx::query(sqlx::AssertSqlSafe(format!(
			"UPDATE edda_galaxy.tile_job j SET command = $1, generation = $2, unscanned_check = $3,
				commanded_at = greatest(clock_timestamp(), answered_at + interval '1 microsecond')
			WHERE {IS_ANSWERED}
				AND ($1 = 'stop' OR commanded_at IS NULL OR answered_at >= commanded_at)"
		)))
		.bind(name)
		.bind(generation)
		.bind(check.map(UnscannedCheck::as_str))
		.execute(&mut *db)
		.await?;
		if asked.rows_affected() == 1 {
			return Ok(Requested::Queued);
		}
		let is_answered: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT {IS_ANSWERED} FROM edda_galaxy.tile_job j"
		)))
		.fetch_one(&mut *db)
		.await?;
		Ok(if is_answered {
			Requested::Pending
		} else {
			Requested::Unavailable
		})
	}

	/// How old the map may get before it is built again without a request. None is never.
	/// The service reads it when it runs, so it need not run now.
	pub(crate) async fn schedule_tiles(&self, every_days: Option<i16>) -> Result<Requested> {
		let mut db = self.0.acquire().await?;
		if !can_ask(&mut db).await? {
			return Ok(Requested::Unavailable);
		}
		sqlx::query("UPDATE edda_galaxy.tile_job SET every_days = $1")
			.bind(every_days)
			.execute(&mut *db)
			.await?;
		Ok(Requested::Queued)
	}
}
