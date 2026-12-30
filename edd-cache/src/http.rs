//! The HTTP service that accepts demands and reports their progress.
//!
//! `edd-cache-client` has the client and describes the messages. The routes are:
//!
//! - `POST /internal/v1/hydration-demands` takes a `DemandRequest` and answers with a
//!   `DemandReceipt`.
//! - `GET /internal/v1/hydration-demands/{demand_id}` answers with a `DemandStatus`.
//! - `GET /health/live` says that the service runs.
//! - `GET /health/ready` says whether new work can be accepted: status 200, or 503 if resources
//!   do not allow it or the database does not answer.
//!
//! The first two need the bearer token. The service answers 401 to a wrong token and 400 to
//! values outside their ranges. A refused demand is not an HTTP error: the receipt says why it
//! was refused.
//!
//! The service works on two of these requests at a time and gives each 2 seconds. If it cannot
//! answer in that way, it sends a receipt or a status with the value `unavailable`.
use crate::AuthScope;
use anyhow::{Result, ensure};
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, Path, Query, Request, State},
	http::{HeaderMap, StatusCode},
	middleware::{self, Next},
	response::Response,
	routing::{get, post},
};
use edd_cache_client::{DemandReceipt, DemandRequest};
use serde_json::json;
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
struct App {
	pool: PgPool,
	scope: AuthScope,
	credential: [u8; 32],
	slots: Arc<tokio::sync::Semaphore>,
}
fn hash(token: &str) -> [u8; 32] {
	use sha2::{Digest, Sha256};
	Sha256::digest(token.as_bytes()).into()
}
fn authorized(headers: &HeaderMap, app: &App) -> bool {
	let Some(token) = headers
		.get("authorization")
		.and_then(|v| v.to_str().ok())
		.and_then(|v| v.strip_prefix("Bearer "))
	else {
		return false;
	};
	let other = hash(token);
	other
		.iter()
		.zip(app.credential)
		.fold(0u8, |sum, (a, b)| sum | (a ^ b))
		== 0
}
async fn auth(
	State(app): State<App>,
	request: Request,
	next: Next,
) -> std::result::Result<Response, StatusCode> {
	if !authorized(request.headers(), &app) {
		return Err(StatusCode::UNAUTHORIZED);
	}
	Ok(next.run(request).await)
}
/// Creates the routes for one caller, who proves itself with a bearer token.
///
/// The token has 24 to 4096 bytes. A policy for the commander of `scope` must be stored already.
///
/// # Errors
/// Returns an error if the bearer token is invalid or the configured scope is refused by
/// the database.
pub async fn router(pool: PgPool, scope: AuthScope, token: &str) -> Result<Router> {
	ensure!(
		(24..=4096).contains(&token.len()) && !token.chars().any(char::is_control),
		"invalid demand credential"
	);
	let (policy, _) = crate::read_policy(&mut *pool.acquire().await?).await?;
	ensure!(
		&policy.commander_id == scope.commander(),
		"demand principal is outside configured scope"
	);
	let app = App {
		pool,
		scope,
		credential: hash(token),
		slots: Arc::new(tokio::sync::Semaphore::new(2)),
	};
	Ok(Router::new()
		.route("/internal/v1/hydration-demands", post(demand))
		.route(
			"/internal/v1/hydration-demands/{demand_id}",
			get(read_status),
		)
		.route_layer(middleware::from_fn_with_state(app.clone(), auth))
		.route(
			"/health/live",
			get(|| async { Json(json!({"status":"ok"})) }),
		)
		.route("/health/ready", get(ready))
		.layer(DefaultBodyLimit::max(16384))
		.with_state(app))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
	clippy::empty_structs_with_brackets,
	reason = "serde reads a query string into a struct with fields, even with none"
)]
struct StatusQuery {}
async fn read_status(
	State(app): State<App>,
	Path(id): Path<String>,
	Query(_query): Query<StatusQuery>,
) -> std::result::Result<Json<edd_cache_client::DemandStatus>, StatusCode> {
	let id = uuid::Uuid::parse_str(&id).map_err(|_invalid| StatusCode::BAD_REQUEST)?;
	let Ok(_slot) = app.slots.try_acquire() else {
		return Ok(Json(edd_cache_client::DemandStatus::unavailable(
			"demand_store_unavailable",
		)));
	};
	let result = tokio::time::timeout(Duration::from_secs(2), async {
		let mut db = tokio::time::timeout(Duration::from_millis(500), app.pool.acquire()).await??;
		crate::demand_status(&mut db, &app.scope, id).await
	})
	.await;
	Ok(Json(match result {
		Ok(Ok(value)) => value,
		_ => edd_cache_client::DemandStatus::unavailable("demand_store_unavailable"),
	}))
}
async fn ready(State(app): State<App>) -> StatusCode {
	match tokio::time::timeout(Duration::from_millis(500), async {
		let mut db = app.pool.acquire().await?;
		let resources = crate::resource_readiness(&mut db).await?;
		ensure!(resources.allowed, "resource admission is unavailable");
		Ok::<_, anyhow::Error>(())
	})
	.await
	{
		Ok(Ok(())) => StatusCode::OK,
		_ => StatusCode::SERVICE_UNAVAILABLE,
	}
}
async fn demand(
	State(app): State<App>,
	Json(request): Json<DemandRequest>,
) -> std::result::Result<Json<DemandReceipt>, StatusCode> {
	request
		.validate()
		.map_err(|_invalid| StatusCode::BAD_REQUEST)?;
	let Ok(_slot) = app.slots.try_acquire() else {
		return Ok(Json(DemandReceipt::unavailable()));
	};
	let response = tokio::time::timeout(Duration::from_secs(2), async {
		let mut db = tokio::time::timeout(Duration::from_millis(500), app.pool.acquire()).await??;
		crate::admit(&mut db, &app.scope, &request).await
	})
	.await;
	Ok(Json(match response {
		Ok(Ok(value)) => value,
		_ => DemandReceipt::unavailable(),
	}))
}
