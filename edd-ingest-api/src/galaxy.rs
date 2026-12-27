//! Galaxy searches and reads through a dedicated pool.
#[cfg(test)]
use crate::database::GalaxyConfig;
use crate::{
	App,
	commanders::Commanders,
	database::{Cause, GalaxyReader},
	failure::{Failure, log_cause},
	search_metrics::SearchMetrics,
};
use axum::{
	Json, Router,
	extract::DefaultBodyLimit,
	http::StatusCode,
	routing::{get, post},
};
use edd_galaxy_search::DEFAULT_TIME;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

mod batch;
mod continuation;
mod directory;
mod grand_tour;
mod names;
#[cfg(test)]
pub(crate) mod test_routes;
mod typed;

pub(crate) use typed::{check, obstacle, part, repeat};

/// Bounds a whole search, including resolving the commander position.
pub(crate) const DEADLINE: Duration = Duration::from_secs(7);

#[derive(Clone)]
struct Galaxy {
	/// For what a search asks of one commander's journal.
	commanders: Commanders,
	reader: Option<GalaxyReader>,
	metrics: SearchMetrics,
	/// Searches that can go on, for the routes of one audience.
	continuations: continuation::Continuations,
	/// How long one request may search.
	time: Duration,
	/// Room for one Grand Tour at a time.
	tours: Arc<Semaphore>,
}

impl Galaxy {
	fn new(commanders: &Commanders, reader: Option<GalaxyReader>, metrics: SearchMetrics) -> Self {
		Self {
			commanders: commanders.clone(),
			reader,
			metrics,
			continuations: continuation::Continuations::default(),
			time: DEFAULT_TIME,
			tours: Arc::new(Semaphore::new(1)),
		}
	}
}

#[cfg(test)]
pub(crate) fn router(
	app: App,
	database: Option<&str>,
	user: Option<&str>,
) -> anyhow::Result<Router> {
	let reader = GalaxyReader::new(GalaxyConfig {
		database,
		user,
		..GalaxyConfig::default()
	})?;
	Ok(api_router(&app.into(), reader, SearchMetrics::default()))
}

pub(crate) fn api_router(
	commanders: &Commanders,
	reader: Option<GalaxyReader>,
	metrics: SearchMetrics,
) -> Router {
	api_routes(Galaxy::new(commanders, reader, metrics))
}

fn api_routes(galaxy: Galaxy) -> Router {
	let credential = galaxy.commanders.reader;
	let search = crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/search/{kind}", post(typed::find))
			.layer(DefaultBodyLimit::max(4096)),
		credential,
		4096,
	);
	galaxy
		.metrics
		.watch(search)
		.merge(crate::http_boundary::protect_with_body_limit(
			Router::new()
				.route("/v1/galaxy/systems:batch", post(batch::batch))
				.layer(DefaultBodyLimit::max(batch::REQUEST_BYTES)),
			credential,
			batch::REQUEST_BYTES,
		))
		.with_state(galaxy.clone())
		.merge(grand_tour::router("/v1/galaxy/search/grand-tour", &galaxy))
}

/// Galaxy searches for the dashboard, with the API routes' handlers and bounds.
/// The dashboard mounts these with its own reader credential, so trusted-device
/// sessions authorize them like other feeds.
pub(crate) fn search_router(
	commanders: &Commanders,
	reader: Option<GalaxyReader>,
	metrics: SearchMetrics,
) -> Router {
	search_routes(Galaxy::new(commanders, reader, metrics))
}

fn search_routes(galaxy: Galaxy) -> Router {
	let credential = galaxy.commanders.reader;
	let search = crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/dashboard/search/galaxy/{kind}", post(typed::find))
			.layer(DefaultBodyLimit::max(4096)),
		credential,
		4096,
	);
	galaxy
		.metrics
		.watch(search)
		// Names have their own slots. Typing neither occupies a search slot nor counts as a spatial search.
		.merge(crate::http_boundary::protect_with_body_limit(
			Router::new()
				.route("/v1/dashboard/search/galaxy/names", post(names::names))
				.layer(DefaultBodyLimit::max(1024)),
			credential,
			1024,
		))
		.with_state(galaxy.clone())
		.merge(grand_tour::router(
			"/v1/dashboard/search/galaxy/grand-tour",
			&galaxy,
		))
}

/// System directory reads. The dashboard mounts these with its own reader
/// credential, so trusted-device sessions authorize them like other feeds.
pub(crate) fn directory_router(commanders: &Commanders, reader: Option<GalaxyReader>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/systems", get(directory::systems))
			.route("/v1/galaxy/system/{address}", get(directory::system))
			.layer(DefaultBodyLimit::max(4096)),
		commanders.reader,
		4096,
	)
	.with_state(Galaxy::new(commanders, reader, SearchMetrics::default()))
}
pub(crate) type Error = (StatusCode, Json<Value>);
pub(crate) fn error(status: StatusCode, code: &str) -> Error {
	(status, Json(json!({"error": code})))
}

fn directory_unavailable(cause: impl Into<anyhow::Error>) -> Error {
	let code = "galaxy_directory_unavailable";
	log_cause(code, cause);
	error(StatusCode::SERVICE_UNAVAILABLE, code)
}

/// `PostgreSQL` cancels a search at the pool's statement timeout, usually before
/// the request deadline. Report both as a timeout: a smaller search can succeed.
/// Waiting too long for a pool connection means other searches hold them all.
pub(crate) fn query_failure(failure: &anyhow::Error) -> Error {
	let code = match Cause::from(failure) {
		Cause::Canceled => "galaxy_query_timeout",
		Cause::Busy => "galaxy_query_busy",
		Cause::NotPermitted | Cause::Other => {
			let cause = edd_pg_session::safe_cause(failure);
			eprintln!("galaxy_query_unavailable: {cause}");
			"galaxy_query_unavailable"
		}
	};
	error(StatusCode::SERVICE_UNAVAILABLE, code)
}
async fn resolve_center(
	commander: Result<&App, Failure>,
	explicit: Option<[f64; 3]>,
) -> Result<([f64; 3], Value), Error> {
	let resolved = if let Some(center) = explicit {
		(
			center,
			json!({"kind":"explicit_coordinates","center_ly":center}),
		)
	} else {
		let context = commander?.context().await?;
		let center: [f64; 3] = serde_json::from_value(
			context["confirmed_location"]["star_pos_ly"].clone(),
		)
		.map_err(|_missing| {
			error(
				StatusCode::CONFLICT,
				"center_unavailable: no confirmed commander coordinates; supply center",
			)
		})?;
		if !center.iter().all(|n| n.is_finite()) {
			return Err(error(StatusCode::CONFLICT, "center_unavailable"));
		}
		(
			center,
			json!({"kind":"last_confirmed_commander","location":context["confirmed_location"],"transport_gap":context["transport_gap"]}),
		)
	};
	Ok(resolved)
}
