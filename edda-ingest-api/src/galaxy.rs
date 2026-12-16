//! Galaxy searches and reads through a dedicated pool.
use crate::App;
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, Path as AxumPath, State},
	http::StatusCode,
	routing::{get, post},
};
use edda_catalog::reader_scope::IDLE_TRANSACTION_TIMEOUT;
use serde_json::{Value, json};
use sqlx::{
	PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::time::Duration;

mod batch;
mod directory;
mod exploration;
mod system_search;
mod typed;

#[derive(Clone)]
struct Galaxy {
	app: App,
	pool: Option<PgPool>,
}
#[cfg(test)]
pub(crate) fn router(
	app: App,
	database: Option<&str>,
	user: Option<&str>,
) -> anyhow::Result<Router> {
	let pool = reader_pool(PoolConfig {
		database,
		user,
		..PoolConfig::default()
	})?;
	Ok(router_with_pool(app, pool))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PoolConfig<'a> {
	pub(crate) database: Option<&'a str>,
	pub(crate) user: Option<&'a str>,
	pub(crate) host: Option<&'a str>,
	pub(crate) port: Option<u16>,
	pub(crate) allow_privileged_login: bool,
}
pub(crate) fn reader_pool(config: PoolConfig<'_>) -> anyhow::Result<Option<PgPool>> {
	match (config.database, config.user) {
		(None, None)
			if config.host.is_none() && config.port.is_none() && !config.allow_privileged_login =>
		{
			Ok(None)
		}
		(Some(database), Some(user)) => {
			anyhow::ensure!(
				!database.is_empty()
					&& !["postgres", "template0", "template1"].contains(&database)
					&& !user.is_empty(),
				"use a dedicated galaxy database and an existing login"
			);
			Ok(Some(pool_with_options(
				crate::postgres_options::connect_options(
					"galaxy",
					database,
					user,
					config.host,
					config.port,
				)?,
				config.allow_privileged_login,
			)))
		}
		_ => anyhow::bail!("galaxy database and reader user must be configured together"),
	}
}
pub(crate) fn pool_with_options(options: PgConnectOptions, allow_privileged_login: bool) -> PgPool {
	let options = options.application_name("edda-api-galaxy-reader");
	if allow_privileged_login {
		return PgPoolOptions::new()
			.max_connections(2)
			.acquire_timeout(Duration::from_secs(3))
			.connect_lazy_with(options.options([
				("default_transaction_read_only", "on"),
				("edda.galaxy_layout", "legacy"),
				("statement_timeout", "5000"),
				IDLE_TRANSACTION_TIMEOUT,
				("work_mem", "4MB"),
				("search_path", "pg_catalog,public"),
			]));
	}
	edda_catalog::reader_scope::public_reader_pool(
		options.options([("edda.galaxy_layout", "legacy"), ("work_mem", "4MB")]),
		"galaxy reader capability audit refused",
		Some(|db| Box::pin(verify_legacy_galaxy_reader(db))),
	)
}

async fn verify_legacy_galaxy_reader(db: &mut sqlx::PgConnection) -> Result<(), sqlx::Error> {
	let unsafe_function: bool = sqlx::query_scalar("WITH RECURSIVE reachable(oid) AS (SELECT oid FROM pg_catalog.pg_roles WHERE rolname IN(current_user,session_user) UNION SELECT m.roleid FROM pg_catalog.pg_auth_members m JOIN reachable r ON m.member=r.oid) SELECT EXISTS(SELECT 1 FROM reachable r JOIN pg_catalog.pg_roles role ON role.oid=r.oid CROSS JOIN pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_galaxy' AND p.prosecdef AND pg_catalog.has_function_privilege(role.rolname,p.oid,'EXECUTE'))")
		.fetch_one(db)
		.await?;
	if unsafe_function {
		return Err(sqlx::Error::Protocol(
			"galaxy reader definer capability refused".into(),
		));
	}
	Ok(())
}

pub(crate) fn router_with_pool(app: App, pool: Option<PgPool>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/find-system", post(system_search::find))
			.route(
				"/v1/galaxy/find-exploration-target",
				post(exploration::find),
			)
			.route("/v1/galaxy/search/{kind}", post(typed::find))
			.layer(DefaultBodyLimit::max(4096)),
		app.credentials.reader,
		4096,
	)
	.merge(crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/systems:batch", post(batch::batch))
			.layer(DefaultBodyLimit::max(batch::REQUEST_BYTES)),
		app.credentials.reader,
		batch::REQUEST_BYTES,
	))
	.with_state(Galaxy { app, pool })
}

/// Galaxy searches for the dashboard, with the API routes' handlers and bounds. The dashboard mounts these with its own reader
/// credential, so trusted-device sessions authorize them like other feeds.
pub(crate) fn search_router(app: App, pool: Option<PgPool>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/dashboard/search/systems", post(system_search::find))
			.route("/v1/dashboard/search/exploration", post(exploration::find))
			.route("/v1/dashboard/search/galaxy/{kind}", post(typed::find))
			.layer(DefaultBodyLimit::max(4096)),
		app.credentials.reader,
		4096,
	)
	.with_state(Galaxy { app, pool })
}

/// System directory reads. The dashboard mounts these with its own reader
/// credential, so trusted-device sessions authorize them like other feeds.
pub(crate) fn directory_router(app: App, pool: Option<PgPool>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/systems", get(directory::systems))
			.route("/v1/galaxy/system/{address}", get(system))
			.layer(DefaultBodyLimit::max(4096)),
		app.credentials.reader,
		4096,
	)
	.with_state(Galaxy { app, pool })
}
type Error = (StatusCode, Json<Value>);
fn error(status: StatusCode, code: &str) -> Error {
	(status, Json(json!({"error": code})))
}

async fn configure_directory_transaction(db: &mut sqlx::PgConnection) -> Result<(), Error> {
	sqlx::query("SELECT set_config('statement_timeout','750ms',true)")
		.execute(db)
		.await
		.map_err(|_| directory_unavailable())?;
	Ok(())
}

fn directory_unavailable() -> Error {
	error(
		StatusCode::SERVICE_UNAVAILABLE,
		"galaxy_directory_unavailable",
	)
}

async fn system(
	State(state): State<Galaxy>,
	AxumPath(address): AxumPath<u64>,
) -> Result<Json<Value>, Error> {
	let pool = state.pool.as_ref().ok_or_else(directory_unavailable)?;
	let mut db = pool.acquire().await.map_err(|_| directory_unavailable())?;
	let mut tx = edda_galaxy::begin_system_read(&mut db)
		.await
		.map_err(|_| directory_unavailable())?;
	configure_directory_transaction(&mut tx).await?;
	let result = edda_galaxy::read_system(&mut tx, address)
		.await
		.map_err(|_| directory_unavailable())?;
	tx.commit().await.map_err(|_| directory_unavailable())?;
	result
		.map(Json)
		.ok_or_else(|| error(StatusCode::NOT_FOUND, "system_not_found"))
}

/// `PostgreSQL` cancels a search at the pool's statement timeout, usually before
/// the request deadline. Report both as a timeout: a smaller search can succeed.
/// Waiting too long for a pool connection means other searches hold them all.
fn query_failure(failure: &anyhow::Error) -> Error {
	let failure = failure.downcast_ref::<sqlx::Error>();
	let canceled = failure
		.and_then(sqlx::Error::as_database_error)
		.and_then(sqlx::error::DatabaseError::code)
		.is_some_and(|code| code == "57014");
	error(
		StatusCode::SERVICE_UNAVAILABLE,
		if canceled {
			"galaxy_query_timeout"
		} else if matches!(failure, Some(sqlx::Error::PoolTimedOut)) {
			"galaxy_query_busy"
		} else {
			"galaxy_query_unavailable"
		},
	)
}
async fn resolve_center(
	state: &Galaxy,
	explicit: Option<[f64; 3]>,
) -> Result<([f64; 3], Value), Error> {
	let resolved = if let Some(center) = explicit {
		(
			center,
			json!({"kind":"explicit_coordinates","center_ly":center}),
		)
	} else {
		let context = state.app.context().await.map_err(Error::from)?;
		let center: [f64; 3] = serde_json::from_value(
			context["confirmed_location"]["star_pos_ly"].clone(),
		)
		.map_err(|_| {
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

#[cfg(test)]
#[path = "galaxy_pool_tests.rs"]
mod pool_tests;

#[cfg(test)]
mod reader_pool_tests {
	use super::*;

	fn assert_lazy_pool(pool: &PgPool, gucs: &str) {
		let options = pool.connect_options();
		assert_eq!(options.get_database(), Some("fixture_galaxy"));
		assert_eq!(options.get_username(), "fixture_reader");
		assert_eq!(
			options.get_application_name(),
			Some("edda-api-galaxy-reader")
		);
		assert_eq!(options.get_options(), Some(gucs));
		assert_eq!(pool.options().get_max_connections(), 2);
		assert_eq!(pool.options().get_acquire_timeout(), Duration::from_secs(3));
		assert_eq!(pool.size(), 0);
	}

	#[tokio::test]
	async fn legacy_galaxy_uses_the_lazy_public_reader_baseline() {
		let pool = reader_pool(PoolConfig {
			database: Some("fixture_galaxy"),
			user: Some("fixture_reader"),
			..PoolConfig::default()
		})
		.unwrap()
		.unwrap();
		assert_lazy_pool(
			&pool,
			"-c edda.galaxy_layout=legacy -c work_mem=4MB -c default_transaction_read_only=on -c statement_timeout=5000 -c idle_in_transaction_session_timeout=10000 -c search_path=pg_catalog,public",
		);
	}
}
