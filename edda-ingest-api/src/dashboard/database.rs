//! Bounded storage monitoring and explicit operator maintenance. No arbitrary SQL.
use super::{Options, secured};
use crate::Credential;
use anyhow::Context as _;
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, State},
	http::{HeaderMap, StatusCode},
	response::Response,
	routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{
	Connection, PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
	sync::Arc,
	time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};

#[derive(Clone)]
struct Database {
	credential: Credential,
	pool: Option<PgPool>,
	operations: Arc<Semaphore>,
	cached: Arc<Mutex<Option<(Instant, Value)>>>,
}

pub(super) fn pool(options: &Options) -> anyhow::Result<Option<PgPool>> {
	Ok(connect_options(options)?.map(|options| {
		PgPoolOptions::new()
			.max_connections(2)
			.acquire_timeout(Duration::from_secs(3))
			.connect_lazy_with(options)
	}))
}

fn connect_options(options: &Options) -> anyhow::Result<Option<PgConnectOptions>> {
	let (Some(database), Some(user)) = (&options.database, &options.maintenance_user) else {
		anyhow::ensure!(
			options.database.is_none()
				&& options.maintenance_user.is_none()
				&& options.database_host.is_none()
				&& options.database_port.is_none(),
			"dashboard database and maintenance user must be configured together"
		);
		return Ok(None);
	};
	anyhow::ensure!(
		!["postgres", "template0", "template1", ""].contains(&database.as_str())
			&& !user.is_empty()
			&& [database, user].into_iter().all(|part| {
				!part
					.chars()
					.any(|ch| ch.is_control() || matches!(ch, ':' | '=' | '/' | '?' | '#'))
			}),
		"select a dashboard database and existing maintenance login using plain names"
	);
	let connection = crate::postgres_options::connect_options(
		"dashboard",
		database,
		user,
		options.database_host.as_deref(),
		options.database_port,
	)?;
	Ok(Some(
		connection
			.application_name("edda-dashboard-maintenance")
			.options([
				("statement_timeout", "30000"),
				("lock_timeout", "1000"),
				("search_path", "pg_catalog,pg_temp"),
			]),
	))
}

pub(super) fn router(credential: Credential, pool: Option<PgPool>) -> Router {
	let state = Database {
		credential,
		pool,
		operations: Arc::new(Semaphore::new(1)),
		cached: Arc::new(Mutex::new(None)),
	};
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/dashboard/database", get(snapshot))
			.route("/v1/dashboard/maintenance", post(maintenance))
			.layer(DefaultBodyLimit::max(4096)),
		credential,
		4096,
	)
	.with_state(state)
}

fn failure(code: &str) -> Response {
	secured((StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error":code}))))
}
async fn snapshot(State(state): State<Database>, headers: HeaderMap) -> Response {
	if !state.credential.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	let Some(pool) = &state.pool else {
		return secured(Json(json!({"status":"not_configured"})));
	};
	let Ok(mut cached) = state.cached.try_lock() else {
		return failure("storage_snapshot_busy");
	};
	if let Some((at, value)) = &*cached
		&& at.elapsed() < Duration::from_secs(10)
	{
		return secured(Json(value.clone()));
	}
	match tokio::time::timeout(Duration::from_secs(8), read_snapshot(pool)).await {
		Ok(Ok(value)) => {
			*cached = Some((Instant::now(), value.clone()));
			secured(Json(value))
		}
		_ => failure("storage_snapshot_unavailable"),
	}
}

fn describe(rows: &mut [Value], description: fn(&str) -> Option<&'static str>) {
	for row in rows {
		row["description"] = json!(row["name"].as_str().and_then(description));
	}
}

async fn read_snapshot(pool: &PgPool) -> anyhow::Result<Value> {
	let mut db = pool.acquire().await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5000ms'")
		.execute(&mut *tx)
		.await?;
	let database:Value=sqlx::query_scalar("SELECT jsonb_build_object('name',d.datname,'size_bytes',pg_database_size(d.datname),'connections',d.numbackends,'commits',d.xact_commit,'rollbacks',d.xact_rollback,'deadlocks',d.deadlocks,'stats_reset',d.stats_reset,'cache_hit_ratio',CASE WHEN d.blks_hit+d.blks_read>0 THEN d.blks_hit::numeric/(d.blks_hit+d.blks_read) ELSE NULL END,'maintenance_user',current_user) FROM pg_stat_database d WHERE datname=current_database()").fetch_one(&mut *tx).await?;
	let mut tables:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('name',s.relname,'table_bytes',pg_table_size(s.relid),'index_bytes',pg_indexes_size(s.relid),'total_bytes',pg_total_relation_size(s.relid),'live_rows_estimate',s.n_live_tup,'dead_rows_estimate',s.n_dead_tup,'last_vacuum',s.last_vacuum,'last_autovacuum',s.last_autovacuum,'last_analyze',s.last_analyze,'last_autoanalyze',s.last_autoanalyze,'inserts_since_stats_reset',s.n_tup_ins,'updates_since_stats_reset',s.n_tup_upd,'deletes_since_stats_reset',s.n_tup_del,'can_maintain',pg_has_role(c.relowner,'USAGE') OR EXISTS(SELECT 1 FROM pg_roles r WHERE r.rolname=current_user AND r.rolsuper)) FROM pg_stat_user_tables s JOIN pg_class c ON c.oid=s.relid WHERE s.schemaname='edda_galaxy' ORDER BY pg_total_relation_size(s.relid) DESC LIMIT 64").fetch_all(&mut *tx).await?;
	let mut indexes:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('name',indexrelname,'table',relname,'bytes',pg_relation_size(indexrelid),'scans',idx_scan) FROM pg_stat_user_indexes WHERE schemaname='edda_galaxy' ORDER BY pg_relation_size(indexrelid) DESC LIMIT 64").fetch_all(&mut *tx).await?;
	describe(&mut tables, edda_galaxy::table_description);
	describe(&mut indexes, edda_galaxy::index_description);
	let activity:Value=sqlx::query_scalar("SELECT jsonb_build_object('active',count(*) FILTER(WHERE state='active'),'idle_in_transaction',count(*) FILTER(WHERE state LIKE 'idle in transaction%'),'waiting',count(*) FILTER(WHERE wait_event_type='Lock'),'autovacuum',count(*) FILTER(WHERE backend_type='autovacuum worker'),'longest_transaction_seconds',max(extract(epoch from clock_timestamp()-xact_start))) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()").fetch_one(&mut *tx).await?;
	let capabilities: Value = sqlx::query_scalar(
		"SELECT jsonb_build_object(
			'purge_evidence', (
				SELECT bool_and(has_table_privilege('edda_galaxy.evidence', p.privilege))
				FROM unnest(ARRAY['DELETE','SELECT','UPDATE']) AS p(privilege)
			),
			'compact_records', (
				SELECT bool_and(has_table_privilege(relation, p.privilege))
				FROM (VALUES
					('edda_galaxy.system_record_chunk', ARRAY['SELECT','INSERT','UPDATE','DELETE']),
					('edda_galaxy.system_record_location', ARRAY['SELECT','UPDATE']),
					('edda_galaxy.entity', ARRAY['SELECT','INSERT','UPDATE']),
					('edda_galaxy.evidence', ARRAY['SELECT','INSERT','UPDATE'])
				) AS required(relation, privileges)
				CROSS JOIN LATERAL unnest(privileges) AS p(privilege)
			)
		)",
	)
	.fetch_one(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(
		json!({"status":"available","sampled_at_unix":crate::now(),"database":database,"tables":tables,"indexes":indexes,"activity":activity,"capabilities":capabilities,
		"accounting":"Table bytes include TOAST; indexes are added once. Database size excludes source files, raw queue, WAL and backups. Row/dead-row counts are PostgreSQL estimates; dead rows are not a bloat measurement."}),
	)
}

const TABLES: &[&str] = &[
	"entity",
	"evidence",
	"system_record_chunk",
	"system_record_location",
];
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
	Analyze,
	Vacuum,
	PurgeEvidence,
	// The embedded dashboard sends the old name.
	#[serde(alias = "compact_baseline")]
	CompactRecords,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaintenanceRequest {
	action: Action,
	#[serde(default)]
	table: Option<String>,
	#[serde(default = "batch_limit")]
	limit: i64,
	#[serde(default)]
	apply: bool,
}
fn batch_limit() -> i64 {
	1000
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MaintenanceTable(&'static str);

impl MaintenanceTable {
	fn new(name: &str) -> Option<Self> {
		// The embedded dashboard sends the old names. Maintenance must reach the
		// tables: VACUUM and ANALYZE only warn when given the compatibility views.
		let name = match name {
			"baseline_chunk" => "system_record_chunk",
			"baseline_system" => "system_record_location",
			name => name,
		};
		TABLES
			.iter()
			.copied()
			.find(|&table| table == name)
			.map(Self)
	}
}

#[derive(Debug, PartialEq, Eq)]
struct BatchLimit<const MAX: i64>(i64);

impl<const MAX: i64> BatchLimit<MAX> {
	fn new(limit: i64) -> Option<Self> {
		(1..=MAX).contains(&limit).then_some(Self(limit))
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableCommand {
	Analyze,
	Vacuum,
}

#[derive(Debug, PartialEq, Eq)]
enum Operation {
	Table(TableCommand, MaintenanceTable),
	PurgeEvidence(BatchLimit<10_000>),
	CompactRecords(BatchLimit<5>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
	Preview,
	Apply,
}

impl Mode {
	fn dry_run(self) -> bool {
		matches!(self, Self::Preview)
	}

	fn status(self) -> &'static str {
		match self {
			Self::Preview => "preview",
			Self::Apply => "completed",
		}
	}
}

#[derive(Debug)]
struct InvalidMaintenanceOperation;

fn decode_operation(body: &[u8]) -> Result<(Operation, Mode), InvalidMaintenanceOperation> {
	let request: MaintenanceRequest =
		serde_json::from_slice(body).map_err(|_| InvalidMaintenanceOperation)?;
	// Table operations have always accepted and ignored any signed integer limit.
	let table = || {
		request
			.table
			.as_deref()
			.and_then(MaintenanceTable::new)
			.ok_or(InvalidMaintenanceOperation)
	};
	let operation = match request.action {
		Action::Analyze => Operation::Table(TableCommand::Analyze, table()?),
		Action::Vacuum => Operation::Table(TableCommand::Vacuum, table()?),
		Action::PurgeEvidence if request.table.is_none() => Operation::PurgeEvidence(
			BatchLimit::new(request.limit).ok_or(InvalidMaintenanceOperation)?,
		),
		Action::CompactRecords if request.table.is_none() => Operation::CompactRecords(
			BatchLimit::new(request.limit).ok_or(InvalidMaintenanceOperation)?,
		),
		_ => return Err(InvalidMaintenanceOperation),
	};
	let mode = if request.apply {
		Mode::Apply
	} else {
		Mode::Preview
	};
	Ok((operation, mode))
}

async fn maintenance(
	State(state): State<Database>,
	headers: HeaderMap,
	body: axum::body::Bytes,
) -> Response {
	if !state.credential.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	// All mutations use a JSON POST with explicit preview/apply. No browser GET
	// or form submission can execute a maintenance command.
	if !headers.get("content-type").is_some_and(|h| {
		h.to_str()
			.is_ok_and(|s| s.split(';').next() == Some("application/json"))
	}) {
		return secured(StatusCode::UNSUPPORTED_MEDIA_TYPE);
	}
	let (operation, mode) = match decode_operation(&body) {
		Ok(decoded) => decoded,
		Err(InvalidMaintenanceOperation) => {
			return secured((
				StatusCode::BAD_REQUEST,
				Json(json!({"error":"invalid_maintenance_operation"})),
			));
		}
	};
	let Some(pool) = &state.pool else {
		return failure("database_not_configured");
	};
	let Ok(_permit) = state.operations.try_acquire() else {
		return secured((
			StatusCode::TOO_MANY_REQUESTS,
			Json(json!({"error":"maintenance_busy"})),
		));
	};
	match tokio::time::timeout(
		Duration::from_secs(35),
		run_operation(pool, operation, mode),
	)
	.await
	{
		Ok(Ok(result)) => {
			*state.cached.lock().await = None;
			secured(Json(result))
		}
		Ok(Err(error)) => failure(failure_code(&error)),
		Err(_) => failure("maintenance_failed_or_timed_out_refresh_before_retry"),
	}
}

/// PostgreSQL rolls back or stops the statement in both named cases. Any other
/// failure, such as a lost connection, can hide a completed operation.
fn failure_code(error: &anyhow::Error) -> &'static str {
	let state = error
		.chain()
		.find_map(|cause| cause.downcast_ref::<sqlx::Error>())
		.and_then(sqlx::Error::as_database_error)
		.and_then(sqlx::error::DatabaseError::code);
	match state.as_deref() {
		Some("42501") => "maintenance_permission_required",
		Some("57014") => "maintenance_timed_out",
		_ => "maintenance_failed_or_timed_out_refresh_before_retry",
	}
}

fn table_maintenance(
	command: TableCommand,
	table: MaintenanceTable,
	mode: Mode,
) -> (Option<String>, Value) {
	let command = match command {
		TableCommand::Analyze => "ANALYZE",
		TableCommand::Vacuum => "VACUUM (ANALYZE)",
	};
	let table = table.0;
	let sql = match mode {
		Mode::Preview => None,
		Mode::Apply => Some(format!("{command} edda_galaxy.\"{table}\"")),
	};
	let result = json!({"status":mode.status(),"operation":command,"table":table,"applied":!mode.dry_run(),"effect":"ANALYZE refreshes planner statistics. Ordinary VACUUM makes dead space reusable; it does not shrink the database file. No VACUUM FULL or service restart is performed."});
	(sql, result)
}

async fn run_operation(pool: &PgPool, operation: Operation, mode: Mode) -> anyhow::Result<Value> {
	let mut db = pool.acquire().await?;
	match operation {
		Operation::Table(command, table) => {
			let (sql, result) = table_maintenance(command, table, mode);
			if let Some(sql) = sql {
				sqlx::query(&sql).execute(&mut *db).await?;
			}
			Ok(result)
		}
		Operation::PurgeEvidence(limit) => {
			let before =
				chrono::DateTime::from_timestamp(i64::try_from(crate::now())? - 30 * 86_400, 0)
					.context("evidence purge cutoff is outside the timestamp range")?
					.to_rfc3339();
			let mut result =
				edda_galaxy::purge_evidence(&mut db, &before, limit.0, mode.dry_run()).await?;
			result["status"] = json!(mode.status());
			result["effect"] = json!(
				"Only evidence with zero references older than 30 days. Current entity winners and private journals are preserved. Vacuum afterward to reuse dead space."
			);
			Ok(result)
		}
		Operation::CompactRecords(limit) => {
			let unused: i64 = sqlx::query_scalar(
				"SELECT count(*) FROM (SELECT 1 FROM edda_galaxy.system_record_chunk WHERE refs=0 LIMIT $1) c",
			)
			.bind(limit.0)
			.fetch_one(&mut *db)
			.await?;
			let mut result = edda_galaxy::compact_records(&mut db, limit.0, mode.dry_run()).await?;
			result["status"] = json!(mode.status());
			result["eligible_unreferenced"] = json!(unused);
			result["effect"] = json!(
				"Repack partially referenced compressed chunks and delete unreferenced chunks. Current system record references are preserved. Bounded to 5 chunks; may temporarily require extra memory and disk space."
			);
			Ok(result)
		}
	}
}

#[cfg(test)]
mod tests;
