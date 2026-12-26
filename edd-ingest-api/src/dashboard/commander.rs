//! Private commander reads through the dashboard's existing reader authority.
use super::secured;
use crate::{App, routes};
use axum::{Router, http::header, response::Response, routing::get};

pub(super) fn router(app: App) -> Router {
	Router::new()
		.route("/v1/dashboard/commander/context", get(routes::context))
		.route("/v1/dashboard/commander/inventory", get(routes::inventory))
		.route(
			"/v1/dashboard/commander/opportunities",
			get(routes::opportunities),
		)
		.route(
			"/v1/dashboard/commander/body-context",
			get(routes::body_context),
		)
		.route(
			"/v1/dashboard/commander/unsold-data",
			get(routes::dashboard_unsold_totals),
		)
		.route(
			"/v1/dashboard/commander/construction",
			get(routes::construction),
		)
		.route(
			"/v1/dashboard/commander/profile",
			get(routes::commander_profile),
		)
		.route("/v1/dashboard/commander/wealth", get(routes::wealth))
		.route("/v1/dashboard/commander/ranks", get(routes::ranks))
		.route(
			"/v1/dashboard/commander/factions",
			get(routes::faction_reputation),
		)
		.route("/v1/dashboard/commander/engineers", get(routes::engineers))
		.route("/v1/dashboard/commander/ships", get(routes::owned_ships))
		.route("/v1/dashboard/commander/missions", get(routes::missions))
		.route(
			"/v1/dashboard/commander/community-goals",
			get(routes::community_goals),
		)
		.route("/v1/dashboard/commander/powerplay", get(routes::powerplay))
		.route(
			"/v1/dashboard/commander/system-survey",
			get(routes::system_survey),
		)
		.with_state(app)
}

pub(super) async fn script() -> Response {
	secured((
		[(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
		include_str!("commander.js"),
	))
}

#[cfg(test)]
mod tests;
