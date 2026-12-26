//! Bounded storage monitoring and explicit operator maintenance. No arbitrary SQL.
use super::{Options, secured};
use crate::Credential;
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
			.application_name("edd-dashboard-maintenance")
			.options([
				("statement_timeout", "30000"),
				("lock_timeout", "1000"),
				// A request canceled during BEGIN can leave its transaction open.
				// Longer than any request may take, so it never ends one in use.
				("idle_in_transaction_session_timeout", "40000"),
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

/// Adds what each table or index is for, and whether maintenance may run on it.
fn describe(rows: &mut [Value]) {
	for row in rows {
		let name = row["name"].as_str().unwrap_or_default();
		let typed = row["schema"] == "galaxy";
		let description = if typed {
			edd_galaxy_store::description(name)
		} else {
			edd_galaxy::table_description(name).or_else(|| edd_galaxy::index_description(name))
		};
		let offered = typed && TABLES.contains(&name);
		if let Some(description) = description {
			row["description"] = json!(description);
		}
		if let Some(owner) = row["can_maintain"].as_bool() {
			row["can_maintain"] = json!(owner && offered);
		}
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
	let mut tables:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('schema',s.schemaname,'name',s.relname,'description',obj_description(s.relid,'pg_class'),'table_bytes',pg_table_size(s.relid),'index_bytes',pg_indexes_size(s.relid),'total_bytes',pg_total_relation_size(s.relid),'live_rows_estimate',s.n_live_tup,'dead_rows_estimate',s.n_dead_tup,'last_vacuum',s.last_vacuum,'last_autovacuum',s.last_autovacuum,'last_analyze',s.last_analyze,'last_autoanalyze',s.last_autoanalyze,'inserts_since_stats_reset',s.n_tup_ins,'updates_since_stats_reset',s.n_tup_upd,'deletes_since_stats_reset',s.n_tup_del,'can_maintain',pg_has_role(c.relowner,'USAGE') OR EXISTS(SELECT 1 FROM pg_roles r WHERE r.rolname=current_user AND r.rolsuper)) FROM pg_stat_user_tables s JOIN pg_class c ON c.oid=s.relid WHERE s.schemaname IN ('galaxy','edda_galaxy') ORDER BY pg_total_relation_size(s.relid) DESC LIMIT 128").fetch_all(&mut *tx).await?;
	let mut indexes:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('schema',schemaname,'name',indexrelname,'table',relname,'bytes',pg_relation_size(indexrelid),'scans',idx_scan) FROM pg_stat_user_indexes WHERE schemaname IN ('galaxy','edda_galaxy') ORDER BY pg_relation_size(indexrelid) DESC LIMIT 128").fetch_all(&mut *tx).await?;
	describe(&mut tables);
	describe(&mut indexes);
	let activity:Value=sqlx::query_scalar("SELECT jsonb_build_object('active',count(*) FILTER(WHERE state='active'),'idle_in_transaction',count(*) FILTER(WHERE state LIKE 'idle in transaction%'),'waiting',count(*) FILTER(WHERE wait_event_type='Lock'),'autovacuum',count(*) FILTER(WHERE backend_type='autovacuum worker'),'longest_transaction_seconds',max(extract(epoch from clock_timestamp()-xact_start))) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()").fetch_one(&mut *tx).await?;
	tx.commit().await?;
	Ok(
		json!({"status":"available","sampled_at_unix":crate::now(),"database":database,"tables":tables,"indexes":indexes,"activity":activity,
		"accounting":"Table bytes include TOAST; indexes are added once. Database size excludes source files, raw queue, WAL and backups. Row/dead-row counts are PostgreSQL estimates; dead rows are not a bloat measurement."}),
	)
}

/// The tables that merges change. The others hardly ever change.
const TABLES: [&str; 17] = [
	"system",
	"system_faction",
	"system_conflict",
	"system_power",
	"system_signal",
	"body",
	"ring",
	"body_signal",
	"body_claim",
	"body_organism",
	"station",
	"market",
	"faction",
	"price_history",
	"population_history",
	"influence_history",
	"unmapped_fact",
];

/// The name of a table in the typed `galaxy` schema.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
struct Table(String);

impl TryFrom<String> for Table {
	type Error = &'static str;

	fn try_from(name: String) -> Result<Self, Self::Error> {
		if TABLES.contains(&&*name) {
			Ok(Self(name))
		} else {
			Err("not a table to maintain")
		}
	}
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Command {
	Analyze,
	Vacuum,
}

impl Command {
	fn sql(self) -> &'static str {
		match self {
			Self::Analyze => "ANALYZE",
			Self::Vacuum => "VACUUM (ANALYZE)",
		}
	}
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Operation {
	#[serde(rename = "action")]
	command: Command,
	table: Table,
	/// Without it, the answer only says what would run.
	#[serde(default)]
	apply: bool,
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
	let Ok(operation) = serde_json::from_slice::<Operation>(&body) else {
		return secured((
			StatusCode::BAD_REQUEST,
			Json(json!({"error":"invalid_maintenance_operation"})),
		));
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
	match tokio::time::timeout(Duration::from_secs(35), run(pool, &operation)).await {
		Ok(Ok(result)) => {
			*state.cached.lock().await = None;
			secured(Json(result))
		}
		Ok(Err(error)) => {
			let code = failure_code(&error);
			crate::failure::log_cause(code, error);
			failure(code)
		}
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

async fn run(pool: &PgPool, operation: &Operation) -> anyhow::Result<Value> {
	let (command, table) = (operation.command.sql(), &operation.table.0);
	if operation.apply {
		sqlx::query(sqlx::AssertSqlSafe(format!("{command} galaxy.\"{table}\"")))
			.execute(pool)
			.await?;
	}
	Ok(
		json!({"status":if operation.apply { "completed" } else { "preview" },"operation":command,"table":table,"applied":operation.apply,"effect":"ANALYZE refreshes planner statistics. Ordinary VACUUM makes dead space reusable; it does not shrink the database file. No VACUUM FULL or service restart is performed."}),
	)
}

#[cfg(test)]
mod tests;
