//! Requests to the searches as the server mounts them.
use super::api_router;
use crate::{App, dashboard, database::GalaxyReader};
use axum::{
	Router,
	body::{Body, to_bytes},
	http::{Request, header},
	response::Response,
};
use serde_json::Value;
use tower::ServiceExt;

pub(super) const READER: &str = "synthetic-reader-audience-token";

pub(super) fn request(path: &str, token: &str, body: impl Into<Body>) -> Request<Body> {
	Request::post(path)
		.header(header::AUTHORIZATION, format!("Bearer {token}"))
		.body(body.into())
		.unwrap()
}

pub(super) async fn call(router: &Router, path: &str, query: &Value) -> Response {
	router
		.clone()
		.oneshot(request(path, READER, query.to_string()))
		.await
		.unwrap()
}

pub(super) async fn json_body(response: Response) -> Value {
	serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
}

/// The routes of the API and the dashboard, with a shared-secret dashboard.
pub(super) fn routes(app: &App, galaxy: Option<GalaxyReader>) -> Router {
	api_router(&app.clone().into(), galaxy.clone()).merge(dashboard::router(
		app.clone(),
		None,
		galaxy,
	))
}
