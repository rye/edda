//! Nearest systems by cutoffs, for API readers and the dashboard.
use super::{Error, Galaxy, error, query_failure, resolve_center};
use axum::{Json, extract::State, http::StatusCode};
use edda_domain::query::SystemQuery;
use edda_galaxy::SystemSearchBudget;
use serde_json::Value;
use std::time::{Duration, Instant};

/// Bounds the whole request, including resolving the commander position.
pub(super) const DEADLINE: Duration = Duration::from_secs(7);
/// When the search must stop starting batches. The last one can take two
/// seconds, and the partial answer still has to arrive before the deadline.
const LAST_BATCH: Duration = Duration::from_millis(4500);

pub(super) async fn find(
	State(state): State<Galaxy>,
	body: axum::body::Bytes,
) -> Result<Json<Value>, Error> {
	tokio::time::timeout(DEADLINE, search(state, body))
		.await
		.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout"))?
}

async fn search(state: Galaxy, body: axum::body::Bytes) -> Result<Json<Value>, Error> {
	let started = Instant::now();
	let invalid = || error(StatusCode::BAD_REQUEST, "invalid_system_query");
	let query: SystemQuery = serde_json::from_slice(&body).map_err(|_| invalid())?;
	if !query.is_valid() {
		return Err(invalid());
	}
	let (center, context) = resolve_center(&state, query.center).await?;
	let pool = state
		.pool
		.as_ref()
		.ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_unavailable"))?;
	let operation = async {
		let mut db = pool.acquire().await?;
		let mut budget = SystemSearchBudget::default();
		budget.time = budget
			.time
			.min(LAST_BATCH.saturating_sub(started.elapsed()));
		edda_galaxy::find_system(&mut db, &query, center, budget).await
	};
	let mut value = operation.await.map_err(|error| query_failure(&error))?;
	value["center_context"] = context;
	Ok(Json(value))
}

#[cfg(test)]
pub(super) mod tests;
