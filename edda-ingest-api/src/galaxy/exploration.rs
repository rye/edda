//! Nearest exploration targets, for API readers and the dashboard.
use super::{Error, Galaxy, error, query_failure, resolve_center, system_search::DEADLINE};
use axum::{Json, extract::State, http::StatusCode};
use edda_domain::query::ExplorationQuery;
use edda_galaxy::ExplorationSearchBudget;
use serde_json::Value;
use std::time::{Duration, Instant};

/// When the search must stop starting batches. The last one can take two
/// seconds and the read of names one, and the answer still has to arrive before
/// the deadline.
const LAST_BATCH: Duration = Duration::from_millis(3500);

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
	let invalid = || error(StatusCode::BAD_REQUEST, "invalid_exploration_query");
	let query: ExplorationQuery = serde_json::from_slice(&body).map_err(|_| invalid())?;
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
		let mut budget = ExplorationSearchBudget::default();
		budget.time = budget
			.time
			.min(LAST_BATCH.saturating_sub(started.elapsed()));
		edda_galaxy::find_exploration_target(&mut db, &query, center, budget).await
	};
	let mut value = operation.await.map_err(|error| query_failure(&error))?;
	value["center_context"] = context;
	Ok(Json(value))
}

#[cfg(test)]
mod tests;
