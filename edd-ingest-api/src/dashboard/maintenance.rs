//! Bounded storage monitoring and explicit operator maintenance. No arbitrary SQL.
use super::secured;
use crate::{
	Credential,
	database::{Cause, Command, DashboardDatabase, Requested, Table},
};
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, State},
	http::{HeaderMap, StatusCode},
	response::Response,
	routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	sync::Arc,
	time::{Duration, Instant},
};
use tiles::{Request, TileRequest};
use tokio::sync::{Mutex, Semaphore};

mod tiles;

#[derive(Clone)]
struct Maintenance {
	credential: Credential,
	database: Option<DashboardDatabase>,
	operations: Arc<Semaphore>,
	cached: Arc<Mutex<Option<(Instant, Value)>>>,
}

pub(super) fn router(credential: Credential, database: Option<DashboardDatabase>) -> Router {
	let state = Maintenance {
		credential,
		database,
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
async fn snapshot(State(state): State<Maintenance>, headers: HeaderMap) -> Response {
	if !state.credential.authorizes(&headers) {
		return secured(StatusCode::UNAUTHORIZED);
	}
	let Some(database) = &state.database else {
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
	match tokio::time::timeout(Duration::from_secs(8), database.storage()).await {
		Ok(Ok(value)) => {
			*cached = Some((Instant::now(), value.clone()));
			secured(Json(value))
		}
		_ => failure("storage_snapshot_unavailable"),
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

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Tier {
	Day,
	Week,
	Month,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpanshRequest {
	spansh: Tier,
	apply: bool,
}

/// Answers a request that the maintenance service takes in its turn.
async fn answer(
	queued: Value,
	unconfirmed: &'static str,
	requested: impl Future<Output = anyhow::Result<Requested>>,
) -> Response {
	let refused = |code| secured((StatusCode::CONFLICT, Json(json!({"error":code}))));
	match tokio::time::timeout(Duration::from_secs(5), requested).await {
		Ok(Ok(Requested::Queued)) => secured((StatusCode::ACCEPTED, Json(queued))),
		Ok(Ok(Requested::Pending)) => refused("request_pending"),
		Ok(Ok(Requested::Unavailable)) => refused("request_unavailable"),
		Ok(Err(error)) => {
			crate::failure::log_cause(unconfirmed, error);
			failure(unconfirmed)
		}
		Err(_) => failure(unconfirmed),
	}
}

async fn maintenance(
	State(state): State<Maintenance>,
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
	if let Ok(request) = serde_json::from_slice::<SpanshRequest>(&body)
		&& request.apply
	{
		let Some(database) = &state.database else {
			return failure("database_not_configured");
		};
		let tier = match request.spansh {
			Tier::Day => "day",
			Tier::Week => "week",
			Tier::Month => "month",
		};
		let requested = database.request_spansh(tier);
		return answer(
			json!({"status":"queued","tier":tier}),
			"spansh_request_unconfirmed",
			requested,
		)
		.await;
	}
	if let Ok(request) = serde_json::from_slice::<TileRequest>(&body)
		&& request.apply
		&& let Some(request) = request.request()
	{
		let Some(database) = &state.database else {
			return failure("database_not_configured");
		};
		let requested = async {
			match request {
				Request::Command(command) => database.ask_for_tiles(command).await,
				Request::Schedule(every_days) => database.schedule_tiles(every_days).await,
			}
		};
		return answer(
			json!({"status":"queued"}),
			"tile_request_unconfirmed",
			requested,
		)
		.await;
	}
	let Ok(operation) = serde_json::from_slice::<Operation>(&body) else {
		return secured((
			StatusCode::BAD_REQUEST,
			Json(json!({"error":"invalid_maintenance_operation"})),
		));
	};
	let Some(database) = &state.database else {
		return failure("database_not_configured");
	};
	let Ok(_permit) = state.operations.try_acquire() else {
		return secured((
			StatusCode::TOO_MANY_REQUESTS,
			Json(json!({"error":"maintenance_busy"})),
		));
	};
	match tokio::time::timeout(Duration::from_secs(35), run(database, &operation)).await {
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
	match Cause::from(error) {
		Cause::NotPermitted => "maintenance_permission_required",
		Cause::Canceled => "maintenance_timed_out",
		Cause::Busy | Cause::Other => "maintenance_failed_or_timed_out_refresh_before_retry",
	}
}

async fn run(database: &DashboardDatabase, operation: &Operation) -> anyhow::Result<Value> {
	let (command, table) = (operation.command.sql(), operation.table.name());
	if operation.apply {
		database
			.maintain(operation.command, &operation.table)
			.await?;
	}
	Ok(
		json!({"status":if operation.apply { "completed" } else { "preview" },"operation":command,"table":table,"applied":operation.apply,"effect":"ANALYZE refreshes planner statistics. Ordinary VACUUM makes dead space reusable; it does not shrink the database file. No VACUUM FULL or service restart is performed."}),
	)
}

#[cfg(test)]
mod tests;
