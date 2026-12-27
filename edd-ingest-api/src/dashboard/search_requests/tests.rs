//! Who may read the report. `accounts_tests.rs` has the sessions.
use super::*;
use crate::{
	dashboard::{Options, router_with_options},
	tests::{Temp, query_test_app},
};
use axum::{
	body::{Body, to_bytes},
	http::{Request, header},
};
use serde_json::Value;
use tower::ServiceExt;

const READER: &str = "Bearer synthetic-reader-audience-token";

async fn get_report(router: &Router, query: &str, auth: Option<&str>) -> (StatusCode, Value) {
	let mut request = Request::get(format!("{PATH}{query}"));
	if let Some(auth) = auth {
		request = request.header(header::AUTHORIZATION, auth);
	}
	let request = request.body(Body::empty()).unwrap();
	let response = router.clone().oneshot(request).await.unwrap();
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	let status = response.status();
	let body = to_bytes(response.into_body(), 65536).await.unwrap();
	(status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn only_the_dashboards_own_access_reads_the_report() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let options = |trusted_devices, search_metrics| Options {
		trusted_devices,
		search_metrics,
		..Options::default()
	};
	let router = |options| router_with_options(app.clone(), None, None, &options).unwrap();
	let private = router(options(false, SearchMetrics::new()));
	for (auth, status) in [
		(None, StatusCode::UNAUTHORIZED),
		(
			Some("Bearer synthetic-collector-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(
			Some("Bearer synthetic-interest-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(Some(READER), StatusCode::OK),
	] {
		assert_eq!(get_report(&private, "", auth).await.0, status, "{auth:?}");
	}
	for (query, status) in [
		("?hours=1&limit=200", StatusCode::OK),
		("?hours=24", StatusCode::OK),
		("?hours=0", StatusCode::BAD_REQUEST),
		("?hours=25", StatusCode::BAD_REQUEST),
		("?limit=0", StatusCode::BAD_REQUEST),
		("?limit=201", StatusCode::BAD_REQUEST),
		("?commander=other", StatusCode::BAD_REQUEST),
	] {
		assert_eq!(
			get_report(&private, query, Some(READER)).await.0,
			status,
			"{query}"
		);
	}
	let (_, report) = get_report(&private, "", Some(READER)).await;
	assert_eq!(report["status"], "available");
	assert_eq!(report["foreground"]["totals"]["requests"], 0);

	let trusted = router(options(true, SearchMetrics::default()));
	let (status, report) = get_report(&trusted, "", None).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(report, json!({"status": "disabled"}));
}
