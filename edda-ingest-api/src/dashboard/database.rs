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
	anyhow::ensure!(
		options.database_port != Some(0),
		"invalid dashboard database port"
	);
	let connection = if options.database_host.is_none() && options.database_port.is_none() {
		PgConnectOptions::new().database(database).username(user)
	} else {
		// SQLx resolves pgpass after applying the URL's database, login, host and port.
		remote_url(
			user,
			database,
			options.database_host.as_deref(),
			options.database_port,
		)?
		.parse::<PgConnectOptions>()
		.map_err(|_| anyhow::anyhow!("invalid dashboard database connection options"))?
	};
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

fn remote_url(
	user: &str,
	database: &str,
	host: Option<&str>,
	port: Option<u16>,
) -> anyhow::Result<String> {
	use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
	let user = utf8_percent_encode(user, NON_ALPHANUMERIC);
	let database = utf8_percent_encode(database, NON_ALPHANUMERIC);
	let mut url = format!("postgres:///?user={user}&dbname={database}");
	if let Some(host) = host {
		anyhow::ensure!(
			host.parse::<std::net::IpAddr>().is_ok()
				|| (!host.is_empty()
					&& host
						.bytes()
						.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'-' | b'_'))),
			"invalid dashboard database host"
		);
		// A query parameter also preserves bare IPv6 addresses for SQLx's pgpass key.
		url.push_str(&format!(
			"&host={}",
			utf8_percent_encode(host, NON_ALPHANUMERIC)
		));
	}
	if let Some(port) = port {
		url.push_str(&format!("&port={port}"));
	}
	Ok(url)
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
	let tables:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('name',s.relname,'table_bytes',pg_table_size(s.relid),'index_bytes',pg_indexes_size(s.relid),'total_bytes',pg_total_relation_size(s.relid),'live_rows_estimate',s.n_live_tup,'dead_rows_estimate',s.n_dead_tup,'last_vacuum',s.last_vacuum,'last_autovacuum',s.last_autovacuum,'last_analyze',s.last_analyze,'last_autoanalyze',s.last_autoanalyze,'inserts_since_stats_reset',s.n_tup_ins,'updates_since_stats_reset',s.n_tup_upd,'deletes_since_stats_reset',s.n_tup_del,'can_maintain',pg_has_role(c.relowner,'USAGE') OR EXISTS(SELECT 1 FROM pg_roles r WHERE r.rolname=current_user AND r.rolsuper)) FROM pg_stat_user_tables s JOIN pg_class c ON c.oid=s.relid WHERE s.schemaname='edda_galaxy' ORDER BY pg_total_relation_size(s.relid) DESC LIMIT 32").fetch_all(&mut *tx).await?;
	let indexes:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('name',indexrelname,'table',relname,'bytes',pg_relation_size(indexrelid),'scans',idx_scan) FROM pg_stat_user_indexes WHERE schemaname='edda_galaxy' ORDER BY pg_relation_size(indexrelid) DESC LIMIT 32").fetch_all(&mut *tx).await?;
	let activity:Value=sqlx::query_scalar("SELECT jsonb_build_object('active',count(*) FILTER(WHERE state='active'),'idle_in_transaction',count(*) FILTER(WHERE state LIKE 'idle in transaction%'),'waiting',count(*) FILTER(WHERE wait_event_type='Lock'),'autovacuum',count(*) FILTER(WHERE backend_type='autovacuum worker'),'longest_transaction_seconds',max(extract(epoch from clock_timestamp()-xact_start))) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()").fetch_one(&mut *tx).await?;
	let capabilities:Value=sqlx::query_scalar("SELECT jsonb_build_object('purge_evidence',has_table_privilege('edda_galaxy.evidence','DELETE') AND has_table_privilege('edda_galaxy.evidence','SELECT') AND has_table_privilege('edda_galaxy.evidence','UPDATE'),'compact_baseline',has_table_privilege('edda_galaxy.baseline_chunk','DELETE') AND has_table_privilege('edda_galaxy.baseline_chunk','INSERT') AND has_table_privilege('edda_galaxy.baseline_chunk','UPDATE') AND has_table_privilege('edda_galaxy.baseline_system','UPDATE'))").fetch_one(&mut *tx).await?;
	tx.commit().await?;
	Ok(
		json!({"status":"available","sampled_at_unix":crate::now(),"database":database,"tables":tables,"indexes":indexes,"activity":activity,"capabilities":capabilities,
		"accounting":"Table bytes include TOAST; indexes are added once. Database size excludes source files, raw queue, WAL and backups. Row/dead-row counts are PostgreSQL estimates; dead rows are not a bloat measurement."}),
	)
}

const TABLES: &[&str] = &["entity", "evidence", "baseline_chunk", "baseline_system"];
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
	Analyze,
	Vacuum,
	PurgeEvidence,
	CompactBaseline,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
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
impl Operation {
	fn valid(&self) -> bool {
		match self.action {
			Action::Analyze | Action::Vacuum => {
				self.table.as_deref().is_some_and(|t| TABLES.contains(&t))
			}
			Action::PurgeEvidence => self.table.is_none() && (1..=10000).contains(&self.limit),
			Action::CompactBaseline => self.table.is_none() && (1..=5).contains(&self.limit),
		}
	}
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
	let operation = match serde_json::from_slice::<Operation>(&body) {
		Ok(op) if op.valid() => op,
		_ => {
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
	match tokio::time::timeout(Duration::from_secs(35), run_operation(pool, operation)).await {
		Ok(Ok(result)) => {
			*state.cached.lock().await = None;
			secured(Json(result))
		}
		_ => failure("maintenance_failed_or_timed_out_refresh_before_retry"),
	}
}

async fn run_operation(pool: &PgPool, operation: Operation) -> anyhow::Result<Value> {
	anyhow::ensure!(operation.valid(), "invalid maintenance operation");
	let mut db = pool.acquire().await?;
	match operation.action {
		Action::Analyze | Action::Vacuum => {
			let table = operation.table.unwrap();
			let command = if matches!(operation.action, Action::Vacuum) {
				"VACUUM (ANALYZE)"
			} else {
				"ANALYZE"
			};
			if operation.apply {
				sqlx::query(&format!("{command} edda_galaxy.\"{table}\""))
					.execute(&mut *db)
					.await?;
			}
			Ok(
				json!({"status":if operation.apply{"completed"}else{"preview"},"operation":command,"table":table,"applied":operation.apply,"effect":"ANALYZE refreshes planner statistics. Ordinary VACUUM makes dead space reusable; it does not shrink the database file. No VACUUM FULL or service restart is performed."}),
			)
		}
		Action::PurgeEvidence => {
			let before = chrono::DateTime::from_timestamp(crate::now() as i64 - 30 * 86400, 0)
				.unwrap()
				.to_rfc3339();
			let mut result =
				edda_galaxy::purge_evidence(&mut db, &before, operation.limit, !operation.apply)
					.await?;
			result["status"] = json!(if operation.apply {
				"completed"
			} else {
				"preview"
			});
			result["effect"] = json!(
				"Only evidence with zero references older than 30 days. Current entity winners and private journals are preserved. Vacuum afterward to reuse dead space."
			);
			Ok(result)
		}
		Action::CompactBaseline => {
			let unused: i64 = sqlx::query_scalar(
				"SELECT count(*) FROM (SELECT 1 FROM edda_galaxy.baseline_chunk WHERE refs=0 LIMIT $1) c",
			)
			.bind(operation.limit)
			.fetch_one(&mut *db)
			.await?;
			let mut result =
				edda_galaxy::compact_baseline(&mut db, operation.limit, !operation.apply).await?;
			result["status"] = json!(if operation.apply {
				"completed"
			} else {
				"preview"
			});
			result["eligible_unreferenced"] = json!(unused);
			result["effect"] = json!(
				"Repack partially referenced compressed chunks and delete unreferenced chunks. Current baseline system references are preserved. Bounded to 5 chunks; may temporarily require extra memory and disk space."
			);
			Ok(result)
		}
	}
}

#[cfg(test)]
mod tests;
