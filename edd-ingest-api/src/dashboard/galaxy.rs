//! Read-only observations published by galaxy-sync.
use super::secured;
use crate::{
	commanders::Commanders,
	database::{Cause, DashboardDatabase, Feed},
};
use axum::{
	Json, Router,
	extract::{Query, State, rejection::QueryRejection},
	http::{HeaderMap, StatusCode, header},
	response::Response,
	routing::get,
};
use edd_domain::query::QueryPerformanceQuery;
use serde_json::{Value, json};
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
/// An administrator watches what becomes of a request there.
const TILES_TTL: Duration = Duration::from_secs(2);
type Cache = Arc<Mutex<Option<(Instant, Value)>>>;
type ReportCache = Arc<Mutex<Option<(Instant, QueryPerformanceQuery, Value)>>>;

#[derive(Clone)]
struct Galaxy {
	commanders: Commanders,
	root: Option<PathBuf>,
	database: Option<DashboardDatabase>,
	progress: Arc<Mutex<imports::Tracker>>,
	database_progress: Cache,
	coverage: Cache,
	write_timing: Cache,
	tiles: Cache,
	query_performance: ReportCache,
}

pub(super) fn router(
	commanders: impl Into<Commanders>,
	root: Option<PathBuf>,
	database: Option<DashboardDatabase>,
) -> Router {
	let commanders = commanders.into();
	let credential = commanders.reader;
	crate::http_boundary::protect(
		Router::new()
			.route("/v1/dashboard/galaxy/imports", get(progress))
			.route("/v1/dashboard/galaxy/coverage", get(coverage))
			.route(DENSITY, get(density))
			.route("/v1/dashboard/galaxy/tiles", get(tiles))
			.route("/v1/dashboard/galaxy/write-timing", get(write_timing))
			.route(
				"/v1/dashboard/galaxy/query-performance",
				get(query_performance),
			),
		credential,
	)
	.with_state(Galaxy {
		commanders,
		root,
		database,
		progress: Arc::default(),
		database_progress: Arc::default(),
		coverage: Arc::default(),
		write_timing: Arc::default(),
		tiles: Arc::default(),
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
	if !state.commanders.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	let mut value = snapshot(
		state.database.as_ref(),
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
			match crate::store_reads::offload(&state.commanders.read_slots, move || {
				Ok(imports::scan(&root))
			})
			.await
			{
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
	if !state.commanders.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	secured(Json(
		snapshot(state.database.as_ref(), &state.coverage, Feed::Coverage).await,
	))
}

/// The map in the coverage snapshots, which everyone with access to the dashboard may read.
pub(super) const DENSITY: &str = "/v1/dashboard/galaxy/density";

/// What the map is drawn from. The rest tells of imports, capture and the host.
const MAP: [&str; 12] = [
	"schema",
	"age_reference",
	"age_months",
	"age_edges",
	"systems",
	"populated",
	"population_unknown",
	"people",
	"truncated",
	"detail_grid",
	"galaxy_grid",
	"landmarks",
];

async fn density(State(state): State<Galaxy>, headers: HeaderMap) -> Response {
	if !state.commanders.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	let feed = snapshot(state.database.as_ref(), &state.coverage, Feed::Coverage).await;
	secured(Json(map_of(feed)))
}

fn map_of(mut feed: Value) -> Value {
	for snapshot in feed
		.get_mut("snapshots")
		.and_then(Value::as_object_mut)
		.into_iter()
		.flat_map(serde_json::Map::values_mut)
	{
		if let Some(snapshot) = snapshot.as_object_mut() {
			snapshot
				.retain(|field, _| matches!(field.as_str(), "observed_at" | "complete" | "data"));
			if let Some(data) = snapshot.get_mut("data").and_then(Value::as_object_mut) {
				data.retain(|field, _| MAP.contains(&field.as_str()));
			}
		}
	}
	feed
}

/// The published maps, the unfinished one, and what was asked (apps/edd-ui/README.md, "Map
/// tiles").
async fn tiles(State(state): State<Galaxy>, headers: HeaderMap) -> Response {
	if !state.commanders.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	secured(Json(
		snapshot(state.database.as_ref(), &state.tiles, Feed::Tiles).await,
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
	if !state.commanders.reader.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	secured(Json(
		snapshot(
			state.database.as_ref(),
			&state.write_timing,
			Feed::WriteTiming,
		)
		.await,
	))
}

/// The stored query performance report, as `eddington galaxy performance report
/// --format json` prints it, under `report`. Without parameters it is the
/// document that the dashboard shows.
async fn query_performance(
	State(state): State<Galaxy>,
	headers: HeaderMap,
	query: Result<Query<QueryPerformanceQuery>, QueryRejection>,
) -> Response {
	if !state.commanders.reader.authorizes(&headers) {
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
	let Some(database) = &state.database else {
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
	let rule = query.rule.map(edd_domain::query::PerformanceRule::name);
	let read = database.query_performance(bounds, rule);
	let mut value = match tokio::time::timeout(Duration::from_secs(7), read).await {
		Ok(Ok(value)) => value,
		Ok(Err(error)) if Cause::from(&error) == Cause::NotPermitted => {
			json!({"status":"permission_required"})
		}
		_ => json!({"status":"unavailable"}),
	};
	value["sampled_at_unix"] = json!(crate::now());
	*cached = Some((Instant::now(), query, value.clone()));
	secured(Json(value))
}

async fn snapshot(database: Option<&DashboardDatabase>, cache: &Cache, feed: Feed) -> Value {
	let Some(database) = database else {
		return json!({"status":"not_configured"});
	};
	let Ok(mut cached) = cache.try_lock() else {
		return json!({"status":"busy"});
	};
	let ttl = if matches!(feed, Feed::Tiles) {
		TILES_TTL
	} else {
		CACHE_TTL
	};
	if let Some((at, value)) = &*cached
		&& at.elapsed() < ttl
	{
		return value.clone();
	}
	let value = match tokio::time::timeout(Duration::from_secs(8), database.feed(feed)).await {
		Ok(Ok(value)) => value,
		_ => json!({"status":"unavailable","sampled_at_unix":crate::now()}),
	};
	*cached = Some((Instant::now(), value.clone()));
	value
}
