//! Commodity queries near explicit or confirmed commander XYZ through an audited pool.
use crate::App;
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, State},
	http::{HeaderMap, StatusCode},
	routing::post,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{
	PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
	commodity: String,
	#[serde(default, alias = "center_ly")]
	center: Option<[f64; 3]>,
	#[serde(default = "radius")]
	radius_ly: f64,
	#[serde(default = "limit")]
	limit: u32,
	#[serde(default = "stock")]
	min_stock: u64,
	#[serde(default)]
	max_age_seconds: Option<u64>,
	#[serde(default = "carriers")]
	include_carriers: bool,
}
fn radius() -> f64 {
	100.0
}
fn limit() -> u32 {
	20
}
fn stock() -> u64 {
	1
}
fn carriers() -> bool {
	true
}
impl Query {
	fn valid(&self) -> bool {
		!self.commodity.trim().is_empty()
			&& self.commodity.len() <= 128
			&& !self.commodity.chars().any(char::is_control)
			&& self.commodity.bytes().any(|b| b.is_ascii_alphanumeric())
			&& self.radius_ly.is_finite()
			&& (0.0..=100_000.0).contains(&self.radius_ly)
			&& (1..=100).contains(&self.limit)
			&& self.min_stock <= i64::MAX as u64
			&& self.max_age_seconds.is_none_or(|n| n <= i64::MAX as u64)
			&& self
				.center
				.is_none_or(|p| p.iter().all(|n| n.is_finite() && n.abs() <= 1e7))
	}
}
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
	let pool = reader_pool(database, user)?;
	Ok(router_with_pool(app, pool))
}

pub(crate) fn reader_pool(
	database: Option<&str>,
	user: Option<&str>,
) -> anyhow::Result<Option<PgPool>> {
	configured_pool(database, user, None)
}
pub(crate) fn tiered_reader_pool(
	database: Option<&str>,
	user: Option<&str>,
	ledger: std::path::PathBuf,
) -> anyhow::Result<Option<PgPool>> {
	anyhow::ensure!(
		database.is_some() && user.is_some(),
		"tiered query requires a dedicated database and restricted query role"
	);
	configured_pool(database, user, Some(ledger))
}
fn configured_pool(
	database: Option<&str>,
	user: Option<&str>,
	ledger: Option<std::path::PathBuf>,
) -> anyhow::Result<Option<PgPool>> {
	match (database, user) {
		(None, None) => Ok(None),
		(Some(database), Some(user)) => {
			anyhow::ensure!(
				!database.is_empty()
					&& !["postgres", "template0", "template1"].contains(&database)
					&& !user.is_empty(),
				"use a dedicated galaxy database and restricted reader"
			);
			Ok(Some(pool_with_options(
				PgConnectOptions::new().database(database).username(user),
				ledger,
			)))
		}
		_ => anyhow::bail!("galaxy database and reader user must be configured together"),
	}
}
async fn set_ledger(
	db: &mut sqlx::PgConnection,
	path: std::path::PathBuf,
) -> Result<(), sqlx::Error> {
	let text = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
		use std::io::Read;
		let file = std::fs::File::open(path)?;
		anyhow::ensure!(
			file.metadata()?.is_file(),
			"market ledger must be a regular file"
		);
		let mut text = String::new();
		file.take(65537).read_to_string(&mut text)?;
		anyhow::ensure!(text.len() <= 65536, "market ledger exceeds 64 KiB");
		serde_json::from_str::<edda_galaxy::tiered::markets::VerifiedCharges>(&text)?;
		Ok(text)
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
fn pool_with_options(options: PgConnectOptions, ledger: Option<std::path::PathBuf>) -> PgPool {
	let tiered = ledger.is_some();
	let options = options.application_name("edda-api-galaxy-reader").options([
		(
			"default_transaction_read_only",
			if tiered { "off" } else { "on" },
		),
		(
			"edda.galaxy_layout",
			if tiered { "tiered-v1" } else { "legacy" },
		),
		("statement_timeout", "5000"),
		("work_mem", "4MB"),
		("search_path", "pg_catalog,public"),
	]);
	let on_connect = ledger.clone();
	PgPoolOptions::new().max_connections(2).acquire_timeout(Duration::from_secs(3))
		.after_connect(move |db,_| {
			let ledger=on_connect.clone();
			Box::pin(async move {
				if let Some(path)=ledger {
					edda_catalog::reader_scope::verify_market_query_reader(db).await
						.map_err(|_|sqlx::Error::Protocol("tiered query capability audit refused".into()))?;
					edda_galaxy::tiered::audit_tiered(db).await.map_err(|_|sqlx::Error::Protocol("tiered schema audit refused".into()))?;
					set_ledger(db,path).await?;
				} else {
					edda_catalog::reader_scope::verify_public_reader(db).await
						.map_err(|_|sqlx::Error::Protocol("galaxy reader capability audit refused".into()))?;
					let unsafe_function: bool = sqlx::query_scalar("WITH RECURSIVE reachable(oid) AS (SELECT oid FROM pg_catalog.pg_roles WHERE rolname IN(current_user,session_user) UNION SELECT m.roleid FROM pg_catalog.pg_auth_members m JOIN reachable r ON m.member=r.oid) SELECT EXISTS(SELECT 1 FROM reachable r JOIN pg_catalog.pg_roles role ON role.oid=r.oid CROSS JOIN pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_galaxy' AND p.prosecdef AND pg_catalog.has_function_privilege(role.rolname,p.oid,'EXECUTE'))").fetch_one(&mut *db).await?;
					if unsafe_function {return Err(sqlx::Error::Protocol("galaxy reader definer capability refused".into()));}
				}
				Ok(())
			})
		})
		.before_acquire(move |db,_| {
			let ledger=ledger.clone();
			Box::pin(async move { if let Some(path)=ledger {set_ledger(db,path).await?;} Ok(true) })
		}).connect_lazy_with(options)
}

pub(crate) fn router_with_pool(app: App, pool: Option<PgPool>) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route("/v1/galaxy/find-commodity", post(find))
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
	let query: Query = serde_json::from_slice(&body)
		.map_err(|_| error(StatusCode::BAD_REQUEST, "invalid_commodity_query"))?;
	if !query.valid() {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_commodity_query"));
	}
	let (center, context) = if let Some(center) = query.center {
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
		.filter(|c| c.is_ascii_alphanumeric())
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
				max_age_seconds: query.max_age_seconds,
				include_carriers: query.include_carriers,
			},
		)
		.await
	};
	let mut value = operation
		.await
		.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_unavailable"))?;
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
#[cfg(test)]
#[path = "galaxy_tiered_tests.rs"]
mod tiered_tests;
