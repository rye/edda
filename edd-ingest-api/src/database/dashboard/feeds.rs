use super::DashboardDatabase;
use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Postgres, Transaction};

/// What galaxy sync publishes for the dashboard.
#[derive(Clone, Copy)]
pub(crate) enum Feed {
	Progress,
	Coverage,
	WriteTiming,
}

async fn can_request(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT coalesce(has_table_privilege(request, 'SELECT')
			AND has_column_privilege(request, 'requested_at', 'UPDATE')
			AND has_table_privilege(status, 'SELECT')
			AND has_column_privilege(lease, 'holder', 'SELECT')
			AND has_column_privilege(lease, 'expires_at', 'SELECT'), false)
		FROM (SELECT to_regclass('edda_galaxy.spansh_request') AS request,
			to_regclass('edda_galaxy.maintenance_status') AS status,
			to_regclass('edda_galaxy.maintenance_lease') AS lease) AS relations",
	)
	.fetch_one(db)
	.await?)
}

/// The scheduled worker, by the lease that it has to renew and the database's clock. A
/// process that died leaves its name and next check in the status row.
#[derive(sqlx::FromRow)]
struct Worker {
	alive: bool,
	/// It is between two scheduled passes and has coverage that a request can extend.
	ready: bool,
}

async fn worker(db: &mut PgConnection) -> Result<Worker> {
	Ok(sqlx::query_as(
		"SELECT count(*) > 0 AS alive,
			coalesce(bool_or(s.next_poll > clock_timestamp()
				AND s.chain_state->'chain'->>'covered_until' IS NOT NULL), false) AS ready
		FROM edda_galaxy.maintenance_status s
		JOIN edda_galaxy.maintenance_lease l ON l.holder = s.lease_holder
		WHERE l.expires_at > clock_timestamp()",
	)
	.fetch_one(db)
	.await?)
}

impl DashboardDatabase {
	pub(crate) async fn request_spansh(&self, tier: &str) -> Result<bool> {
		let mut db = self.0.acquire().await?;
		if !can_request(&mut db).await? || !worker(&mut db).await?.ready {
			return Ok(false);
		}
		let queued = sqlx::query(
			"UPDATE edda_galaxy.spansh_request SET requested_at = clock_timestamp()
			WHERE tier=$1 AND outcome IS DISTINCT FROM 'running'
				AND (requested_at IS NULL OR requested_at <= started_at OR requested_at <= clock_timestamp() - interval '15 minutes')"
		).bind(tier).execute(&mut *db).await?;
		Ok(queued.rows_affected() == 1)
	}

	pub(crate) async fn feed(&self, feed: Feed) -> Result<Value> {
		let mut db = self.0.acquire().await?;
		let mut tx = begin_snapshot(&mut db).await?;
		let sampled_at = crate::now();
		let mut value = match feed {
			Feed::Progress => read_progress(&mut tx).await?,
			Feed::Coverage => read_coverage(&mut tx).await?,
			Feed::WriteTiming => read_write_timing(&mut tx).await?,
		};
		tx.commit().await?;
		value["sampled_at_unix"] = json!(sampled_at);
		Ok(value)
	}

	/// The stored query performance report.
	pub(crate) async fn query_performance(
		&self,
		(hours, limit, query_id): (i32, i64, Option<i64>),
		rule: Option<&str>,
	) -> Result<Value> {
		let mut db = self.0.acquire().await?;
		let mut tx = begin_snapshot(&mut db).await?;
		let exists: bool = sqlx::query_scalar(
			"SELECT to_regclass('edda_galaxy.query_collector_status') IS NOT NULL",
		)
		.fetch_one(&mut *tx)
		.await?;
		if !exists {
			return Ok(json!({"status":"migration_required"}));
		}
		let report: Value = sqlx::query_scalar(edd_galaxy_sync::PERFORMANCE_REPORT_SQL)
			.bind(hours)
			.bind(limit)
			.bind(rule)
			.bind(query_id)
			.fetch_one(&mut *tx)
			.await?;
		tx.commit().await?;
		Ok(json!({"status":"available","report":report}))
	}
}

async fn begin_snapshot(db: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout = '5s'")
		.execute(&mut *tx)
		.await?;
	Ok(tx)
}

async fn read_progress(tx: &mut Transaction<'_, Postgres>) -> Result<Value> {
	let (exists, size): (bool, i64) = sqlx::query_as(
		"SELECT to_regclass('edda_galaxy.import_progress') IS NOT NULL,
			pg_database_size(current_database())",
	)
	.fetch_one(&mut **tx)
	.await?;
	let mut value = json!({"status":"migration_required","database_bytes":size});
	if exists {
		// The status row classifies imports; the dashboard reader may lack access to it.
		let readable: Option<bool> = sqlx::query_scalar(
			"SELECT has_table_privilege(to_regclass('edda_galaxy.maintenance_status'), 'SELECT')",
		)
		.fetch_one(&mut **tx)
		.await?;
		let maintenance: Option<String> = if readable == Some(true) {
			sqlx::query_scalar(
				"SELECT (to_jsonb(s) - 'singleton')::text
				FROM edda_galaxy.maintenance_status s WHERE singleton",
			)
			.fetch_optional(&mut **tx)
			.await?
		} else {
			None
		};
		let imports: Vec<Value> =
			sqlx::query_scalar(include_str!("../../dashboard/galaxy/progress.sql"))
				.bind(maintenance.as_deref())
				.fetch_all(&mut **tx)
				.await?;
		value["status"] = json!("available");
		value["imports"] = json!(imports);
		if let Some(maintenance) = maintenance {
			value["maintenance"] = serde_json::from_str(&maintenance)?;
			if can_request(tx).await? {
				let worker = worker(tx).await?;
				// Nobody finishes a request that ran under an expired lease.
				let requests: Vec<Value> = sqlx::query_scalar(
					"SELECT jsonb_build_object('tier', tier, 'requested_at', requested_at,
						'state', CASE WHEN requested_at IS NULL THEN 'ready'
							WHEN started_at >= requested_at THEN
								CASE WHEN outcome = 'running' AND NOT $1 THEN 'interrupted' ELSE outcome END
							WHEN requested_at <= clock_timestamp() - interval '15 minutes' THEN 'expired'
							ELSE 'queued' END)
					FROM edda_galaxy.spansh_request ORDER BY tier LIMIT 2",
				)
				.bind(worker.alive)
				.fetch_all(&mut **tx)
				.await?;
				value["spansh_requests"] = json!(requests);
				value["spansh_worker_ready"] = json!(worker.ready);
			}
		}
	}
	Ok(value)
}

async fn read_coverage(tx: &mut Transaction<'_, Postgres>) -> Result<Value> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.coverage_snapshot') IS NOT NULL")
			.fetch_one(&mut **tx)
			.await?;
	if !exists {
		return Ok(json!({"status":"migration_required"}));
	}
	let snapshots: Value = sqlx::query_scalar(include_str!("../../dashboard/galaxy/snapshots.sql"))
		.fetch_one(&mut **tx)
		.await?;
	Ok(json!({"status":"available","snapshots":snapshots}))
}

async fn read_write_timing(tx: &mut Transaction<'_, Postgres>) -> Result<Value> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.write_timing') IS NOT NULL")
			.fetch_one(&mut **tx)
			.await?;
	if !exists {
		return Ok(json!({"status":"migration_required"}));
	}
	let phases: Value = sqlx::query_scalar(include_str!("../../dashboard/galaxy/write_timing.sql"))
		.fetch_one(&mut **tx)
		.await?;
	Ok(json!({"status":"available","phases":phases}))
}
