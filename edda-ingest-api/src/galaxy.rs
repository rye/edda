//! Commodity queries near explicit or confirmed commander XYZ through a dedicated pool.
use crate::App;
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, Path as AxumPath, Query, State},
	http::{HeaderMap, StatusCode},
	routing::{get, post},
};
use edda_domain::query::{CommodityQuery, StationQuery};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{
	PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
	path::{Path, PathBuf},
	time::Duration,
};

mod batch;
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

#[derive(Default)]
pub(crate) struct PoolConfig<'a> {
	pub(crate) database: Option<&'a str>,
	pub(crate) user: Option<&'a str>,
	pub(crate) host: Option<&'a str>,
	pub(crate) port: Option<u16>,
	pub(crate) allow_privileged_login: bool,
	pub(crate) ledger: Option<PathBuf>,
}
pub(crate) fn reader_pool(config: PoolConfig<'_>) -> anyhow::Result<Option<PgPool>> {
	anyhow::ensure!(
		!config.allow_privileged_login || config.ledger.is_none(),
		"privileged galaxy login is only available for legacy queries"
	);
	match (config.database, config.user) {
		(None, None)
			if config.host.is_none()
				&& config.port.is_none()
				&& !config.allow_privileged_login
				&& config.ledger.is_none() =>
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
				config.ledger,
				config.allow_privileged_login,
			)))
		}
		_ => anyhow::bail!("galaxy database and reader user must be configured together"),
	}
}
async fn set_ledger(db: &mut sqlx::PgConnection, path: PathBuf) -> Result<(), sqlx::Error> {
	let text = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
		Ok(serde_json::to_string(
			&edda_galaxy::tiered::load_market_ledger(&path)?,
		)?)
	})
	.await
	.map_err(|_| sqlx::Error::Protocol("market ledger read unavailable".into()))?
	.map_err(|_| sqlx::Error::Protocol("market ledger invalid or unavailable".into()))?;
	sqlx::query("SELECT set_config('edda.market_ledger',$1,false)")
		.bind(text)
		.execute(db)
		.await?;
	Ok(())
}
pub(crate) fn pool_with_options(
	options: PgConnectOptions,
	ledger: Option<PathBuf>,
	allow_privileged_login: bool,
) -> PgPool {
	let options = options.application_name("edda-api-galaxy-reader");
	match ledger {
		Some(path) => tiered_pool_with_options(options, path),
		None if allow_privileged_login => PgPoolOptions::new()
			.max_connections(2)
			.acquire_timeout(Duration::from_secs(3))
			.connect_lazy_with(options.options([
				("default_transaction_read_only", "on"),
				("edda.galaxy_layout", "legacy"),
				("statement_timeout", "5000"),
				("work_mem", "4MB"),
				("search_path", "pg_catalog,public"),
			])),
		None => edda_catalog::reader_scope::public_reader_pool(
			options.options([("edda.galaxy_layout", "legacy"), ("work_mem", "4MB")]),
			"galaxy reader capability audit refused",
			Some(|db| Box::pin(verify_legacy_galaxy_reader(db))),
		),
	}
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TieredReaderStep {
	MarketQueryAudit,
	SchemaAudit,
	RefreshLedger,
}

impl TieredReaderStep {
	async fn run(self, db: &mut sqlx::PgConnection, ledger: &Path) -> Result<(), sqlx::Error> {
		match self {
			Self::MarketQueryAudit => edda_catalog::reader_scope::verify_market_query_reader(db)
				.await
				.map_err(|_| sqlx::Error::Protocol("tiered query capability audit refused".into())),
			Self::SchemaAudit => edda_galaxy::tiered::audit_tiered(db)
				.await
				.map_err(|_| sqlx::Error::Protocol("tiered schema audit refused".into())),
			Self::RefreshLedger => set_ledger(db, ledger.to_path_buf()).await,
		}
	}
}

const TIERED_AFTER_CONNECT: [TieredReaderStep; 3] = [
	TieredReaderStep::MarketQueryAudit,
	TieredReaderStep::SchemaAudit,
	TieredReaderStep::RefreshLedger,
];
const TIERED_BEFORE_ACQUIRE: TieredReaderStep = TieredReaderStep::RefreshLedger;

fn tiered_pool_with_options(options: PgConnectOptions, ledger: PathBuf) -> PgPool {
	let options = options.options([
		("default_transaction_read_only", "off"),
		("edda.galaxy_layout", "tiered-v1"),
		("statement_timeout", "5000"),
		("work_mem", "4MB"),
		("search_path", "pg_catalog,public"),
	]);
	let on_connect = ledger.clone();
	PgPoolOptions::new()
		.max_connections(2)
		.acquire_timeout(Duration::from_secs(3))
		.after_connect(move |db, _| {
			let path = on_connect.clone();
			Box::pin(async move {
				for step in TIERED_AFTER_CONNECT {
					step.run(db, &path).await?;
				}
				Ok(())
			})
		})
		.before_acquire(move |db, _| {
			let path = ledger.clone();
			Box::pin(async move {
				TIERED_BEFORE_ACQUIRE.run(db, &path).await?;
				Ok(true)
			})
		})
		.connect_lazy_with(options)
}

pub(crate) fn router_with_pool(app: App, pool: Option<PgPool>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/find-commodity", post(find))
			.route("/v1/galaxy/find-station", post(find_station))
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

/// Commodity, station, system and exploration searches for the dashboard, with
/// the API routes' handlers and bounds. The dashboard mounts these with its own reader
/// credential, so trusted-device sessions authorize them like other feeds.
pub(crate) fn search_router(app: App, pool: Option<PgPool>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/dashboard/search/commodities", post(find))
			.route("/v1/dashboard/search/stations", post(find_station))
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
			.route("/v1/galaxy/systems", get(systems))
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectoryQuery {
	q: Option<String>,
	x0: Option<f64>,
	z0: Option<f64>,
	x1: Option<f64>,
	z1: Option<f64>,
	limit: Option<u32>,
}

async fn directory_transaction(
	state: &Galaxy,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, Error> {
	let pool = state.pool.as_ref().ok_or_else(directory_unavailable)?;
	let mut tx = pool.begin().await.map_err(|_| directory_unavailable())?;
	configure_directory_transaction(&mut tx).await?;
	Ok(tx)
}

async fn configure_directory_transaction(db: &mut sqlx::PgConnection) -> Result<(), Error> {
	// A generic LIKE plan cannot derive an index range from the bound prefix.
	sqlx::query(
		"SELECT set_config('statement_timeout','750ms',true),
			set_config('plan_cache_mode','force_custom_plan',true)",
	)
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

async fn systems(
	State(state): State<Galaxy>,
	Query(query): Query<DirectoryQuery>,
) -> Result<Json<Vec<edda_galaxy::DirectorySystem>>, Error> {
	let limit = i64::from(query.limit.unwrap_or(50).min(50));
	if limit == 0 {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_system_limit"));
	}
	let bounds = [query.x0, query.z0, query.x1, query.z1];
	let mut tx;
	let rows = match (query.q.as_deref().map(str::trim), bounds) {
		(Some(prefix), [None, None, None, None])
			if !prefix.is_empty() && prefix.len() <= 256 && !prefix.contains('\0') =>
		{
			tx = directory_transaction(&state).await?;
			edda_galaxy::directory_prefix(&mut tx, prefix, limit).await
		}
		(None, [Some(x0), Some(z0), Some(x1), Some(z1)])
			if [x0, z0, x1, z1].iter().all(|n| n.is_finite()) && x0 < x1 && z0 < z1 =>
		{
			tx = directory_transaction(&state).await?;
			edda_galaxy::directory_box(&mut tx, [x0, z0, x1, z1], limit).await
		}
		_ => return Err(error(StatusCode::BAD_REQUEST, "invalid_system_query")),
	}
	.map_err(|_| directory_unavailable())?;
	tx.commit().await.map_err(|_| directory_unavailable())?;
	Ok(Json(rows))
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

async fn find(
	State(state): State<Galaxy>,
	headers: HeaderMap,
	body: axum::body::Bytes,
) -> Result<Json<Value>, Error> {
	if !state.app.credentials.reader.authorizes(&headers) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	// Include confirmed-position resolution in the deadline so the MCP's
	// eight-second HTTP budget can receive a bounded API response.
	tokio::time::timeout(Duration::from_secs(7), find_query(state, body))
		.await
		.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout"))?
}
async fn find_query(state: Galaxy, body: axum::body::Bytes) -> Result<Json<Value>, Error> {
	let query: CommodityQuery = serde_json::from_slice(&body)
		.map_err(|_| error(StatusCode::BAD_REQUEST, "invalid_commodity_query"))?;
	if !query.is_valid() {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_commodity_query"));
	}
	let (center, context) = resolve_center(&state, query.center).await?;
	let pool = state
		.pool
		.as_ref()
		.ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_unavailable"))?;
	let commodity_symbol: String = query
		.commodity
		.trim()
		.trim_start_matches('$')
		.trim_end_matches(';')
		.trim_end_matches("_name")
		.chars()
		.filter(char::is_ascii_alphanumeric)
		.flat_map(char::to_lowercase)
		.collect();
	let operation = async {
		let mut db = pool.acquire().await?;
		edda_galaxy::find_commodity(
			&mut db,
			&edda_galaxy::CommodityQuery {
				commodity: query.commodity,
				center_ly: center,
				radius_ly: query.radius_ly,
				limit: query.limit,
				min_stock: query.min_stock,
				side: query.side,
				min_demand: query.min_demand,
				quantity: query.quantity,
				max_age_seconds: query.max_age_seconds,
				include_carriers: query.include_carriers,
				min_pad: query.min_pad,
				allow_inferred_pads: query.allow_inferred_pads,
				max_arrival_ls: query.max_arrival_ls,
			},
		)
		.await
	};
	let mut value = operation.await.map_err(|error| query_failure(&error))?;
	if let Some(results) = value["results"].as_array_mut() {
		for row in results {
			row["commodity_symbol"] = json!(commodity_symbol);
			let age = row["timestamp"]
				.as_str()
				.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
				.and_then(|d| u64::try_from(d.timestamp()).ok())
				.and_then(|at| crate::now().checked_sub(at));
			row["observation_age_seconds"] = json!(age);
		}
	}
	value["center_context"] = context;
	Ok(Json(value))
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

async fn find_station(
	State(state): State<Galaxy>,
	body: axum::body::Bytes,
) -> Result<Json<Value>, Error> {
	tokio::time::timeout(Duration::from_secs(7), station_query(state, body))
		.await
		.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout"))?
}

async fn station_query(state: Galaxy, body: axum::body::Bytes) -> Result<Json<Value>, Error> {
	let query: StationQuery = serde_json::from_slice(&body)
		.map_err(|_| error(StatusCode::BAD_REQUEST, "invalid_station_query"))?;
	if !query.is_valid() {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_station_query"));
	}
	let (center, context) = resolve_center(&state, query.center).await?;
	let pool = state
		.pool
		.as_ref()
		.ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_unavailable"))?;
	let operation = async {
		let mut db = pool.acquire().await?;
		edda_galaxy::find_station(&mut db, &query, center).await
	};
	let mut value = operation.await.map_err(|error| query_failure(&error))?;
	value["center_context"] = context;
	Ok(Json(value))
}
#[cfg(test)]
#[path = "galaxy_pool_tests.rs"]
mod pool_tests;
#[cfg(test)]
#[path = "galaxy_tiered_tests.rs"]
mod tiered_tests;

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
			"-c edda.galaxy_layout=legacy -c work_mem=4MB -c default_transaction_read_only=on -c statement_timeout=5000 -c search_path=pg_catalog,public",
		);
	}

	#[tokio::test]
	async fn tiered_galaxy_uses_its_own_lazy_writable_reader_settings() {
		let pool = reader_pool(PoolConfig {
			database: Some("fixture_galaxy"),
			user: Some("fixture_reader"),
			ledger: Some("fixture-market-ledger.json".into()),
			..PoolConfig::default()
		})
		.unwrap()
		.unwrap();
		assert_lazy_pool(
			&pool,
			"-c default_transaction_read_only=off -c edda.galaxy_layout=tiered-v1 -c statement_timeout=5000 -c work_mem=4MB -c search_path=pg_catalog,public",
		);
	}

	#[test]
	fn tiered_galaxy_audits_before_loading_and_refreshing_the_ledger() {
		use TieredReaderStep::{MarketQueryAudit, RefreshLedger, SchemaAudit};

		assert_eq!(
			TIERED_AFTER_CONNECT,
			[MarketQueryAudit, SchemaAudit, RefreshLedger]
		);
		assert_eq!(TIERED_BEFORE_ACQUIRE, RefreshLedger);
	}
}

#[cfg(test)]
mod station_tests;
