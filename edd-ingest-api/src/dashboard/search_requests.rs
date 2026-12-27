//! The operators' report about galaxy searches.
use super::secured;
use crate::{
	Credential,
	search_metrics::{MOST_HOURS, SearchMetrics},
};
use axum::{
	Json, Router,
	extract::{Query, State, rejection::QueryRejection},
	http::StatusCode,
	response::Response,
	routing::get,
};
use serde::Deserialize;
use serde_json::json;

/// Among the reports about the installation, which only administrators read.
pub(super) const PATH: &str = "/v1/dashboard/galaxy/search-requests";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
	/// Clock hours, the current one included.
	hours: Option<u64>,
	/// Most groups to list.
	limit: Option<usize>,
}

pub(super) fn router(reader: Credential, metrics: SearchMetrics) -> Router {
	crate::http_boundary::protect(Router::new().route(PATH, get(report)), reader)
		.with_state(metrics)
}

async fn report(
	State(metrics): State<SearchMetrics>,
	asked: Result<Query<Asked>, QueryRejection>,
) -> Response {
	let bounds = asked.ok().and_then(|Query(asked)| {
		let (hours, limit) = (asked.hours.unwrap_or(MOST_HOURS), asked.limit.unwrap_or(50));
		((1..=MOST_HOURS).contains(&hours) && (1..=200).contains(&limit)).then_some((hours, limit))
	});
	match bounds {
		Some((hours, limit)) => secured(Json(metrics.report(hours, limit))),
		None => secured((
			StatusCode::BAD_REQUEST,
			Json(json!({"error": "invalid_search_requests_query"})),
		)),
	}
}

#[cfg(test)]
mod tests;
