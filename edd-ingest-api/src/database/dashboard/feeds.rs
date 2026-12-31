use super::DashboardDatabase;
use anyhow::Result;
use edd_domain::query::QueryPerformanceBounds;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Postgres, Transaction};

/// What galaxy sync publishes for the dashboard.
#[derive(Clone, Copy)]
pub(crate) enum Feed {
	Progress,
	Coverage,
	WriteTiming,
	/// The map's tiles, and the work on them.
	Tiles,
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
	/// It takes every request in its turn, however long it is busy before, and also those
	/// for a month. An earlier version, or a database without migration 0094, lets a request
	/// expire after 15 minutes.
	keeps_queue: bool,
	/// It takes requests, and has coverage that they can add to.
	ready: bool,
}

async fn worker(db: &mut PgConnection) -> Result<Worker> {
	Ok(sqlx::query_as(
		"SELECT coalesce(alive, false) AS alive, coalesce(keeps_queue, false) AS keeps_queue,
			coalesce(alive AND covers AND (keeps_queue OR next_poll > clock_timestamp()), false) AS ready
		FROM (SELECT) AS one LEFT JOIN (
			SELECT EXISTS (SELECT FROM edda_galaxy.maintenance_lease l
					WHERE l.holder = s.lease_holder AND l.expires_at > clock_timestamp()) AS alive,
				s.chain_state->'queues_requests' = 'true' AND EXISTS (SELECT FROM pg_attribute
					WHERE attrelid = 'edda_galaxy.spansh_request'::regclass
						AND attname = 'attempts' AND NOT attisdropped) AS keeps_queue,
				s.chain_state->'chain'->>'covered_until' IS NOT NULL AS covers, s.next_poll
			FROM edda_galaxy.maintenance_status s
		) AS status ON true",
	)
	.fetch_one(db)
	.await?)
}

/// What became of a request for a dump or for map tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Requested {
	Queued,
	/// An earlier one waits, or runs for the same kind of dump.
	Pending,
	/// No worker takes it.
	Unavailable,
}

impl DashboardDatabase {
	pub(crate) async fn request_spansh(&self, tier: &str) -> Result<Requested> {
		let mut db = self.0.acquire().await?;
		if !can_request(&mut db).await? {
			return Ok(Requested::Unavailable);
		}
		let worker = worker(&mut db).await?;
		if !worker.ready || (tier == "month" && !worker.keeps_queue) {
			return Ok(Requested::Unavailable);
		}
		if tier == "month" {
			let permitted: bool = sqlx::query_scalar(
				"SELECT has_column_privilege('edda_galaxy.spansh_request', 'tier', \
				'INSERT')",
			)
			.fetch_one(&mut *db)
			.await?;
			if permitted {
				// An earlier dashboard reads two rows, so it must not find a third.
				sqlx::query(
					"INSERT INTO edda_galaxy.spansh_request (tier) \
					VALUES ('month') ON CONFLICT DO NOTHING",
				)
				.execute(&mut *db)
				.await?;
			}
		}
		let queued = sqlx::query(
			"UPDATE edda_galaxy.spansh_request SET requested_at = clock_timestamp()
			WHERE tier=$1 AND outcome IS DISTINCT FROM 'running'
				AND (requested_at IS NULL OR requested_at <= started_at
					OR (NOT $2 AND requested_at <= clock_timestamp() - interval '15 minutes'))",
		)
		.bind(tier)
		.bind(worker.keeps_queue)
		.execute(&mut *db)
		.await?;
		if queued.rows_affected() == 1 {
			return Ok(Requested::Queued);
		}
		let exists: bool = sqlx::query_scalar(
			"SELECT EXISTS (SELECT FROM edda_galaxy.spansh_request WHERE tier = $1)",
		)
		.bind(tier)
		.fetch_one(&mut *db)
		.await?;
		Ok(if exists {
			Requested::Pending
		} else {
			Requested::Unavailable
		})
	}

	pub(crate) async fn feed(&self, feed: Feed) -> Result<Value> {
		let mut db = self.0.acquire().await?;
		let mut tx = begin_snapshot(&mut db).await?;
		let sampled_at = crate::now();
		let mut value = match feed {
			Feed::Progress => read_progress(&mut tx).await?,
			Feed::Coverage => read_coverage(&mut tx).await?,
			Feed::WriteTiming => read_write_timing(&mut tx).await?,
			Feed::Tiles => super::tiles::read(&mut tx).await?,
		};
		tx.commit().await?;
		value["sampled_at_unix"] = json!(sampled_at);
		Ok(value)
	}

	/// The stored query performance report.
	pub(crate) async fn query_performance(
		&self,
		bounds: QueryPerformanceBounds,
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
			.bind(bounds.hours)
			.bind(bounds.limit)
			.bind(rule)
			.bind(bounds.query_id)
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

/// How far the import of a dump is, from its newest sample.
fn add_progress(dump: &mut Value, scope: &Value, imports: &[Value]) {
	if dump["progress"]["phase"] != "importing" {
		return;
	}
	let artifact = &dump["latest"]["artifact"];
	let Some(import) = imports.iter().find(|import| {
		artifact.is_string() && import["source"] == *artifact && import["scope_hash"] == *scope
	}) else {
		return;
	};
	for field in [
		"ordinal",
		"source_position",
		"source_total",
		"eta_seconds",
		"observed_at",
	] {
		dump["progress"][field] = import["latest"][field].clone();
	}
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
			"SELECT has_table_privilege(to_regclass('edda_galaxy.maintenance_status'), \
			'SELECT')",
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
		if let Some(maintenance) = &maintenance {
			value["maintenance"] = serde_json::from_str(maintenance)?;
			if can_request(tx).await? {
				let worker = worker(tx).await?;
				let mut dumps: Vec<Value> =
					sqlx::query_scalar(include_str!("../../dashboard/galaxy/spansh_dumps.sql"))
						.bind(worker.alive)
						.bind(worker.keeps_queue)
						.bind(worker.ready)
						.bind(maintenance)
						.fetch_all(&mut **tx)
						.await?;
				for dump in &mut dumps {
					let scope = &value["maintenance"]["chain_state"]["scope_hash"];
					add_progress(dump, scope, &imports);
				}
				value["spansh_dumps"] = json!(dumps);
				value["spansh_worker_ready"] = json!(worker.ready);
			}
		}
		value["imports"] = json!(imports);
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
