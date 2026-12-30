use crate::{App, failure, routes::event_filter, store_reads};
use axum::{
	Json,
	extract::{Query, State, rejection::QueryRejection},
	http::{HeaderMap, StatusCode, header},
	response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecentQuery {
	after: Option<String>,
	types: Option<String>,
	limit: Option<usize>,
}

pub(crate) async fn recent_events(
	State(app): State<App>,
	headers: HeaderMap,
	query: Result<Query<RecentQuery>, QueryRejection>,
) -> Response {
	let mut response = page(app, headers, query).await;
	response.headers_mut().insert(
		header::CACHE_CONTROL,
		axum::http::HeaderValue::from_static("no-store"),
	);
	response
}

async fn page(
	app: App,
	headers: HeaderMap,
	query: Result<Query<RecentQuery>, QueryRejection>,
) -> Response {
	let error = |status, code| (status, Json(json!({"error": code}))).into_response();
	if !app.credentials.reader.authorizes(&headers) {
		return error(StatusCode::UNAUTHORIZED, "unauthorized");
	}
	let Ok(Query(query)) = query else {
		return error(StatusCode::BAD_REQUEST, "invalid_recent_events_query");
	};
	let after = if let Some(after) = query.after {
		let Ok(sequence) = after.parse::<u64>() else {
			return error(StatusCode::BAD_REQUEST, "invalid_event_cursor");
		};
		if !after.bytes().all(|byte| byte.is_ascii_digit()) {
			return error(StatusCode::BAD_REQUEST, "invalid_event_cursor");
		}
		Some(sequence)
	} else {
		None
	};
	let limit = query.limit.unwrap_or(50);
	if !(1..=100).contains(&limit) {
		return error(StatusCode::BAD_REQUEST, "invalid_event_limit");
	}
	let types = match event_filter(query.types.as_deref()) {
		Ok(types) => types,
		Err(refusal) => return error(StatusCode::BAD_REQUEST, refusal.as_str()),
	};
	let hub = app.hub.clone();
	match store_reads::offload(&app.read_slots, move || {
		hub.recent_page(after, &types, limit)
			.map_err(|refusal| failure::fail(failure::FailureKind::Unavailable, refusal.as_str()))
	})
	.await
	{
		Ok(page) => Json(page).into_response(),
		Err(failure) => error(StatusCode::SERVICE_UNAVAILABLE, failure.code),
	}
}
