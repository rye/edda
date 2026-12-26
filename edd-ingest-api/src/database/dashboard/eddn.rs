use super::DashboardDatabase;
use anyhow::Result;
use serde_json::Value;
use sqlx::Connection;

/// Worker rows considered per read; more live workers than this are unusual.
const WORKERS: i64 = 32;

/// One worker's published status. `age_seconds` is measured by the database
/// clock against the database's own `updated_at`, so no clocks are compared
/// across hosts.
#[derive(Clone)]
pub(crate) struct EddnWorker {
	pub(crate) host: String,
	pub(crate) root: String,
	pub(crate) ack: i64,
	pub(crate) age_seconds: f64,
	pub(crate) status: Value,
}

/// What a worker made of one message.
pub(crate) struct EddnOutcome {
	pub(crate) sequence: i64,
	pub(crate) schema: Option<String>,
	pub(crate) classification: String,
	pub(crate) report: Value,
	pub(crate) excerpt: Value,
	/// In seconds since 1970.
	pub(crate) recorded_at: f64,
}

impl DashboardDatabase {
	/// The published workers, newest first. None when the table is missing.
	pub(crate) async fn eddn_workers(&self) -> Result<Option<Vec<EddnWorker>>> {
		let mut db = self.0.acquire().await?;
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL statement_timeout = '1s'")
			.execute(&mut *tx)
			.await?;
		let exists: bool =
			sqlx::query_scalar("SELECT to_regclass('edda_galaxy.eddn_worker_status') IS NOT NULL")
				.fetch_one(&mut *tx)
				.await?;
		if !exists {
			return Ok(None);
		}
		let rows: Vec<(String, String, i64, f64, Value)> = sqlx::query_as(
			"SELECT host, root, ack,
				greatest(extract(epoch FROM clock_timestamp() - updated_at)::float8, 0),
				jsonb_build_object(
					'host', host, 'root', root, 'scope_hash', scope_hash, 'ack', ack::text,
					'captured_through', captured_through::text,
					'pending', (captured_through - ack)::text, 'listener', listener,
					'started_at', started_at, 'updated_at', updated_at)
			FROM edda_galaxy.eddn_worker_status ORDER BY updated_at DESC, host, root LIMIT $1",
		)
		.bind(WORKERS)
		.fetch_all(&mut *tx)
		.await?;
		tx.commit().await?;
		let workers = rows
			.into_iter()
			.map(|(host, root, ack, age_seconds, status)| EddnWorker {
				host,
				root,
				ack,
				age_seconds,
				status,
			})
			.collect();
		Ok(Some(workers))
	}

	/// The retained outcomes after `start`, up to and including `through`.
	pub(crate) async fn eddn_outcomes(
		&self,
		worker: &EddnWorker,
		start: i64,
		through: i64,
		limit: i64,
	) -> Result<Vec<EddnOutcome>> {
		let mut db = self.0.acquire().await?;
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION READ ONLY")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL statement_timeout = '2s'")
			.execute(&mut *tx)
			.await?;
		let rows: Vec<(i64, Option<String>, String, Value, Value, f64)> = sqlx::query_as(
			"SELECT sequence, schema_ref, classification, report, excerpt,
				extract(epoch FROM recorded_at)::float8
			FROM edda_galaxy.eddn_recent_outcome
			WHERE host = $1 AND root = $2 AND sequence > $3 AND sequence <= $4
			ORDER BY sequence LIMIT $5",
		)
		.bind(&worker.host)
		.bind(&worker.root)
		.bind(start)
		.bind(through)
		.bind(limit)
		.fetch_all(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok(rows
			.into_iter()
			.map(
				|(sequence, schema, classification, report, excerpt, recorded_at)| EddnOutcome {
					sequence,
					schema,
					classification,
					report,
					excerpt,
					recorded_at,
				},
			)
			.collect())
	}
}
