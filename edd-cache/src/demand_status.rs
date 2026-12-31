//! Read-only receipt progress. Principal/commander scope comes from server auth.
use crate::{AuthScope, store::named};
use anyhow::{Result, ensure};
use edd_cache_client::{Availability, DemandStatus};
use sqlx::{Connection, PgConnection, Row};

/// Reads the status of one demand of the caller.
///
/// A demand of another caller or commander is reported as not found. The call changes nothing in
/// the database. A demand whose time is over is reported as expired even if no
/// [`tick`](crate::tick) has marked it yet.
///
/// # Errors
/// Returns an error for an invalid demand identifier, invalid status data, or a database
/// failure.
pub async fn demand_status(
	db: &mut PgConnection,
	scope: &AuthScope,
	id: uuid::Uuid,
) -> Result<DemandStatus> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='1000ms'")
		.execute(&mut *tx)
		.await?;
	let (policy, _) = crate::read_policy(&mut tx).await?;
	ensure!(
		&policy.commander_id == scope.commander(),
		"demand status outside configured commander"
	);
	let row = sqlx::query(
		"WITH ts AS (SELECT pg_catalog.clock_timestamp() AS at) \
		SELECT d.id::text,CASE WHEN d.state='expired' \
		OR d.expires_at<=ts.at THEN 'expired' ELSE 'active' END AS state,d.phase,\
		pg_catalog.to_char(d.expires_at AT TIME ZONE 'UTC',\
		'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS expires_at,\
		pg_catalog.to_char(d.checked_at AT TIME ZONE 'UTC',\
		'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS checked_at,pg_catalog.to_char(ts.at AT \
		TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS snapshot_at,\
		pg_catalog.cardinality(d.systems) AS admitted_systems \
		FROM edda_cache.demand d CROSS JOIN ts WHERE d.id=$1 \
		AND d.principal_id=$2",
	)
	.bind(id.to_string())
	.bind(scope.principal())
	.fetch_optional(&mut *tx)
	.await?;
	let Some(row) = row else {
		tx.commit().await?;
		return Ok(DemandStatus::not_found());
	};
	let jobs: Vec<String> = sqlx::query_scalar(
		"SELECT DISTINCT job_id FROM edda_cache.demand_work \
		WHERE demand_id=$1 ORDER BY job_id LIMIT 65",
	)
	.bind(id.to_string())
	.fetch_all(&mut *tx)
	.await?;
	ensure!(jobs.len() <= 64, "demand status work exceeds scope");
	let states = edd_ingestion::work_states(&mut tx, &jobs).await?;
	let mut counts = std::collections::BTreeMap::new();
	for state in states {
		*counts.entry(state).or_insert(0) += 1;
	}
	let result = DemandStatus {
		status: Availability::Available,
		demand_id: Some(row.get("id")),
		state: Some(named(&row, "state")?),
		phase: Some(named(&row, "phase")?),
		expires_at: Some(row.get("expires_at")),
		checked_at: Some(row.get("checked_at")),
		snapshot_at: Some(row.get("snapshot_at")),
		admitted_systems: u32::try_from(row.get::<i32, _>("admitted_systems"))?,
		work_counts: counts,
		reason: "receipt_snapshot".into(),
	};
	result.validate()?;
	tx.commit().await?;
	Ok(result)
}
