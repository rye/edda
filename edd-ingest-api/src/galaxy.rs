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
use edd_domain::{PositionLy, confirmed_location};
use edd_galaxy_model::address::SystemAddress;
use edd_galaxy_search::DEFAULT_TIME;
use serde_json::{Value, json};
use std::time::Duration;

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
}

impl Galaxy {
	fn new(commanders: &Commanders, reader: Option<GalaxyReader>, metrics: SearchMetrics) -> Self {
		Self {
			commanders: commanders.clone(),
			reader,
			metrics,
			continuations: continuation::Continuations::default(),
			time: DEFAULT_TIME,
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
	api_routes(&Galaxy::new(commanders, reader, metrics))
}

fn api_routes(galaxy: &Galaxy) -> Router {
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
		.merge(grand_tour::router("/v1/galaxy/search/grand-tour", galaxy))
}

/// Galaxy searches for the dashboard, with the API routes' handlers and bounds.
/// The dashboard mounts these with its own reader credential, so trusted-device
/// sessions authorize them like other feeds.
pub(crate) fn search_router(
	commanders: &Commanders,
	reader: Option<GalaxyReader>,
	metrics: SearchMetrics,
) -> Router {
	search_routes(&Galaxy::new(commanders, reader, metrics))
}

fn search_routes(galaxy: &Galaxy) -> Router {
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
			galaxy,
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
			eprintln!("warning: a query of the galaxy database failed: {cause}");
			"galaxy_query_unavailable"
		}
	};
	error(StatusCode::SERVICE_UNAVAILABLE, code)
}

/// Where a commander was last confirmed to be.
#[derive(Debug, PartialEq)]
struct ConfirmedCenter {
	position_ly: [f64; 3],
	/// Of the system, unless the journal had none that the galaxy can have.
	address: Option<SystemAddress>,
	/// What the answer says about how the place was found.
	evidence: Value,
}

async fn confirmed_center(commander: Result<&App, Failure>) -> Result<ConfirmedCenter, Error> {
	center_of(&commander?.context().await?)
}

/// Reads the place from a commander's context.
fn center_of(context: &Value) -> Result<ConfirmedCenter, Error> {
	let location = confirmed_location::decode(context, crate::now()).map_err(|_undecoded| {
		error(
			StatusCode::CONFLICT,
			"center_unavailable: no confirmed commander coordinates; supply center",
		)
	})?;
	let PositionLy { x, y, z } = location.position;
	Ok(ConfirmedCenter {
		position_ly: [x, y, z],
		address: location
			.system_address()
			.and_then(|address| SystemAddress::new(address.get())),
		evidence: json!({"kind":"last_confirmed_commander","location":location.fields,"transport_gap":context["transport_gap"]}),
	})
}

fn explicit_center(center: [f64; 3]) -> Value {
	json!({"kind":"explicit_coordinates","center_ly":center})
}
