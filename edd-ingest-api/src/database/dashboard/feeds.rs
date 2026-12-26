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

impl DashboardDatabase {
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
