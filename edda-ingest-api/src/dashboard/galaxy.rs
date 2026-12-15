//! Read-only observations published by galaxy-sync.
use super::secured;
use crate::App;
use axum::{
	Json, Router,
	extract::{Query, State, rejection::QueryRejection},
	http::{HeaderMap, StatusCode, header},
	response::Response,
	routing::get,
};
use edda_domain::query::QueryPerformanceQuery;
use serde_json::{Value, json};
use sqlx::{Connection, PgPool, Postgres, Transaction};
use std::{
	path::PathBuf,
	sync::Arc,
	time::{Duration, Instant},
};
use tokio::sync::Mutex;

mod imports;
#[cfg(test)]
mod tests;

const CACHE_TTL: Duration = Duration::from_secs(20);
type Cache = Arc<Mutex<Option<(Instant, Value)>>>;
type ReportCache = Arc<Mutex<Option<(Instant, QueryPerformanceQuery, Value)>>>;

#[derive(Clone, Copy)]
enum Feed {
	Progress,
	Coverage,
	WriteTiming,
}

#[derive(Clone)]
struct Galaxy {
	app: App,
	root: Option<PathBuf>,
	pool: Option<PgPool>,
	progress: Arc<Mutex<imports::Tracker>>,
	database_progress: Cache,
	coverage: Cache,
	write_timing: Cache,
	query_performance: ReportCache,
}

pub(super) fn router(app: App, root: Option<PathBuf>, pool: Option<PgPool>) -> Router {
	let credential = app.credentials.reader;
	crate::http_boundary::protect(
		Router::new()
			.route("/v1/dashboard/galaxy/imports", get(progress))
			.route("/v1/dashboard/galaxy/coverage", get(coverage))
			.route("/v1/dashboard/galaxy/write-timing", get(write_timing))
			.route(
				"/v1/dashboard/galaxy/query-performance",
				get(query_performance),
			),
		credential,
	)
	.with_state(Galaxy {
		app,
		root,
		pool,
		progress: Arc::default(),
		database_progress: Arc::default(),
		coverage: Arc::default(),
		write_timing: Arc::default(),
		query_performance: Arc::default(),
	})
}

pub(super) async fn script() -> Response {
	secured((
		[(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
		include_str!("galaxy.js"),
	))
}

async fn progress(State(state): State<Galaxy>, headers: HeaderMap) -> Response {
	if !state.app.credentials.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	let mut value = snapshot(
		state.pool.as_ref(),
		&state.database_progress,
		Feed::Progress,
	)
	.await;
	let empty = value["imports"].as_array().is_some_and(Vec::is_empty);
	if let Some(root) = state.root
		&& (empty
			|| matches!(
				value["status"].as_str(),
				Some("not_configured" | "migration_required")
			)) {
		let local = if let Ok(mut tracker) = state.progress.try_lock() {
			match crate::store_reads::offload(&state.app, move || Ok(imports::scan(&root))).await {
				Ok(scan) => tracker.record(scan, Instant::now()),
				Err(_) => json!({"status":"unavailable","imports":[]}),
			}
		} else {
			json!({"status":"busy","imports":[]})
		};
		value["local"] = local;
	}
	secured(Json(value))
}

async fn coverage(State(state): State<Galaxy>, headers: HeaderMap) -> Response {
	if !state.app.credentials.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	secured(Json(
		snapshot(state.pool.as_ref(), &state.coverage, Feed::Coverage).await,
	))
}

/// The available response contains `status`, `sampled_at_unix` and `phases`.
/// Each phase has `source_kind` (eddn/import), `phase`, a `latest` minute
/// (nullable), and up to 288 five-minute `trend` points ordered by window end.
/// Each point contains `window_end` (Unix seconds), `minutes` sampled,
/// `operations_per_second`, `rows_per_second`, `errors` (decimal string),
/// and `p50_micros`, `p90_micros`, `p95_micros`, `p99_micros`, `max_micros`.
/// Percentiles are nearest ranks from summed histogram buckets with factor-of-two
/// resolution. Estimates report the bucket's inclusive upper bound clamped to
/// the observed maximum. The overflow bucket reports that maximum.
/// Non-available reads return a status such as `not_configured` or `busy`.
async fn write_timing(State(state): State<Galaxy>, headers: HeaderMap) -> Response {
	if !state.app.credentials.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	secured(Json(
		snapshot(state.pool.as_ref(), &state.write_timing, Feed::WriteTiming).await,
	))
}

/// The stored query performance report, as `edda-galaxy-sync performance report
/// --format json` prints it, under `report`. Without parameters it is the
/// document that the dashboard shows.
async fn query_performance(
	State(state): State<Galaxy>,
	headers: HeaderMap,
	query: Result<Query<QueryPerformanceQuery>, QueryRejection>,
) -> Response {
	if !state.app.credentials.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	let Some((query, bounds)) = query
		.ok()
		.and_then(|Query(query)| query.bounds().map(|bounds| (query, bounds)))
	else {
		return secured((
			StatusCode::BAD_REQUEST,
			Json(json!({"error":"invalid_query_performance_query"})),
		));
	};
	let Some(pool) = &state.pool else {
		return secured(Json(json!({"status":"not_configured"})));
	};
	let Ok(mut cached) = state.query_performance.try_lock() else {
		return secured(Json(json!({"status":"busy"})));
	};
	if let Some((at, key, value)) = &*cached
		&& *key == query
		&& at.elapsed() < CACHE_TTL
	{
		return secured(Json(value.clone()));
	}
	let rule = query.rule.map(edda_domain::query::PerformanceRule::name);
	let read = read_query_performance(pool, bounds, rule);
	let mut value = match tokio::time::timeout(Duration::from_secs(7), read).await {
		Ok(Ok(value)) => value,
		Ok(Err(error)) if insufficient_privilege(&error) => {
			json!({"status":"permission_required"})
		}
		_ => json!({"status":"unavailable"}),
	};
	value["sampled_at_unix"] = json!(crate::now());
	*cached = Some((Instant::now(), query, value.clone()));
	secured(Json(value))
}

/// The login lacks a grant, which no retry will fix.
fn insufficient_privilege(error: &sqlx::Error) -> bool {
	error
		.as_database_error()
		.and_then(sqlx::error::DatabaseError::code)
		.is_some_and(|code| code == "42501")
}

async fn read_query_performance(
	pool: &PgPool,
	(hours, limit, query_id): (i32, i64, Option<i64>),
	rule: Option<&str>,
) -> sqlx::Result<Value> {
	let mut db = pool.acquire().await?;
	let mut tx = begin_snapshot(&mut db).await?;
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.query_collector_status') IS NOT NULL")
			.fetch_one(&mut *tx)
			.await?;
	if !exists {
		return Ok(json!({"status":"migration_required"}));
	}
	let report: Value = sqlx::query_scalar(edda_galaxy_sync::PERFORMANCE_REPORT_SQL)
		.bind(hours)
		.bind(limit)
		.bind(rule)
		.bind(query_id)
		.fetch_one(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(json!({"status":"available","report":report}))
}

async fn snapshot(pool: Option<&PgPool>, cache: &Cache, feed: Feed) -> Value {
	let Some(pool) = pool else {
		return json!({"status":"not_configured"});
	};
	let Ok(mut cached) = cache.try_lock() else {
		return json!({"status":"busy"});
	};
	if let Some((at, value)) = &*cached
		&& at.elapsed() < CACHE_TTL
	{
		return value.clone();
	}
	let value = match tokio::time::timeout(Duration::from_secs(8), read_snapshot(pool, feed)).await
	{
		Ok(Ok(value)) => value,
		_ => json!({"status":"unavailable","sampled_at_unix":crate::now()}),
	};
	*cached = Some((Instant::now(), value.clone()));
	value
}

async fn begin_snapshot(db: &mut sqlx::PgConnection) -> sqlx::Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout = '5s'")
		.execute(&mut *tx)
		.await?;
	Ok(tx)
}

async fn read_snapshot(pool: &PgPool, feed: Feed) -> sqlx::Result<Value> {
	let mut db = pool.acquire().await?;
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

async fn read_progress(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<Value> {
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
		let imports: Vec<Value> = sqlx::query_scalar(include_str!("galaxy/progress.sql"))
			.bind(maintenance.as_deref())
			.fetch_all(&mut **tx)
			.await?;
		value["status"] = json!("available");
		value["imports"] = json!(imports);
		if let Some(maintenance) = maintenance {
			value["maintenance"] = serde_json::from_str(&maintenance)
				.map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
		}
	}
	Ok(value)
}

async fn read_coverage(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<Value> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.coverage_snapshot') IS NOT NULL")
			.fetch_one(&mut **tx)
			.await?;
	if !exists {
		return Ok(json!({"status":"migration_required"}));
	}
	let snapshots: Value = sqlx::query_scalar(include_str!("galaxy/snapshots.sql"))
		.fetch_one(&mut **tx)
		.await?;
	Ok(json!({"status":"available","snapshots":snapshots}))
}

async fn read_write_timing(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<Value> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.write_timing') IS NOT NULL")
			.fetch_one(&mut **tx)
			.await?;
	if !exists {
		return Ok(json!({"status":"migration_required"}));
	}
	let phases: Value = sqlx::query_scalar(include_str!("galaxy/write_timing.sql"))
		.fetch_one(&mut **tx)
		.await?;
	Ok(json!({"status":"available","phases":phases}))
}
