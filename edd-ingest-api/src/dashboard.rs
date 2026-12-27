//! Embedded event inspection and explicit database storage maintenance.
//! EDDN inspection never mutates the queue or controls operational processes.
use crate::{
	App, Credential,
	commanders::{self, Commanders},
	database::{DashboardDatabase, GalaxyReader},
	deep_searches::{self, DeepSearches},
	failure::{FailureKind, fail},
	public_search::{self, PublicSearch},
	search_metrics::SearchMetrics,
	store_reads,
};
use anyhow::Context;
use axum::{
	Json, Router,
	extract::{Query, State},
	http::{HeaderMap, Method, StatusCode, header},
	response::{Html, IntoResponse, Response},
	routing::get,
};
use edd_accounts::{Operation, Resource};
use edd_galaxy_model::address::SystemAddress;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone)]
struct Inspector {
	commanders: Commanders,
	root: Option<PathBuf>,
	galaxy: Option<GalaxyReader>,
	/// Dashboard database: EDDN worker status published by a remote worker.
	database: Option<std::sync::Arc<eddn_status::Reader>>,
}

mod bookmarks;
mod colony_plans;
mod commander;
mod eddn_status;
mod galaxy;
mod maintenance;
mod own;
mod pwa;
mod search_requests;
mod stances;
#[derive(Clone, Default)]
pub(crate) struct Options {
	pub trusted_devices: bool,
	/// Users sign in, and the reader token no longer opens the dashboard.
	pub accounts: Option<edd_accounts::Accounts>,
	pub database: Option<String>,
	pub database_host: Option<String>,
	pub database_port: Option<u16>,
	pub maintenance_user: Option<String>,
	pub capture_status: Option<edd_eddn::CaptureStatus>,
	/// Counts the searches of the dashboard, and is what the report shows.
	pub search_metrics: SearchMetrics,
	/// What people without an account may search, if that is configured.
	pub public_search: Option<PublicSearch>,
	/// Searches in the background for administrators, if that is configured.
	pub deep_searches: Option<DeepSearches>,
}

#[cfg(test)]
pub(crate) fn router(app: App, root: Option<PathBuf>, galaxy: Option<GalaxyReader>) -> Router {
	router_with_options(app, root, galaxy, &Options::default()).unwrap()
}

#[cfg(test)]
pub(crate) fn router_with_options(
	app: App,
	root: Option<PathBuf>,
	galaxy: Option<GalaxyReader>,
	options: &Options,
) -> anyhow::Result<Router> {
	let dashboard = Dashboard::new(&app.clone().into(), options)?;
	Ok(dashboard
		.shared_router(root, galaxy, options)?
		.merge(dashboard.protect(Dashboard::private_router(dashboard.reader, app))))
}

/// The dashboard's routes, and who may use them.
pub(crate) struct Dashboard {
	/// For routes outside the sign-in.
	commanders: Commanders,
	/// What the routes ask for. With a sign-in, no client ever has it.
	pub(crate) reader: Credential,
	sign_in: SignIn,
}

enum SignIn {
	/// Clients send the reader token themselves.
	ReaderToken,
	TrustedDevices(axum::http::HeaderValue),
	Accounts(AccountAccess),
}

impl Dashboard {
	pub(crate) fn new(commanders: &Commanders, options: &Options) -> anyhow::Result<Self> {
		if !options.trusted_devices && options.accounts.is_none() {
			return Ok(Self {
				commanders: commanders.clone(),
				reader: commanders.reader,
				sign_in: SignIn::ReaderToken,
			});
		}
		let mut bytes = [0u8; 32];
		getrandom::fill(&mut bytes).context("dashboard session initialization failed")?;
		let secret = format!("{:x}", sha2::digest::Output::<sha2::Sha256>::from(bytes));
		let credential = format!("Bearer {secret}").parse()?;
		let reader = Credential::new(&secret);
		Ok(Self {
			commanders: commanders.clone(),
			reader,
			sign_in: match &options.accounts {
				Some(accounts) => SignIn::Accounts(AccountAccess {
					accounts: accounts.clone(),
					credential,
					reader: commanders.reader,
				}),
				None => SignIn::TrustedDevices(credential),
			},
		})
	}

	pub(crate) fn protect(&self, router: Router) -> Router {
		match &self.sign_in {
			SignIn::ReaderToken => router,
			SignIn::TrustedDevices(credential) => router.layer(
				axum::middleware::from_fn_with_state(credential.clone(), trusted_access),
			),
			SignIn::Accounts(access) => router.layer(axum::middleware::from_fn_with_state(
				access.clone(),
				account_access,
			)),
		}
	}

	/// The routes of one commander, for [`protect`](Self::protect).
	pub(crate) fn private_router(reader: Credential, mut app: App) -> Router {
		app.credentials.reader = reader;
		let streams = Router::new()
			.route("/v1/dashboard/events", get(crate::routes::events))
			.route(
				"/v1/dashboard/events/ws",
				get(crate::event_ws::dashboard_events),
			)
			.route(
				"/v1/dashboard/announcements",
				get(crate::announcements::sse),
			)
			.route(
				"/v1/dashboard/announcements/ws",
				get(crate::announcements::websocket),
			)
			.with_state(app.clone());
		streams.merge(commander::router(app))
	}

	/// The routes that need no commander.
	pub(crate) fn shared_router(
		&self,
		root: Option<PathBuf>,
		galaxy: Option<GalaxyReader>,
		options: &Options,
	) -> anyhow::Result<Router> {
		let database = DashboardDatabase::new(options)?;
		let legacy = Router::new()
			.route("/v1/inspector/eddn", get(eddn))
			.with_state(Inspector {
				commanders: self.commanders.clone(),
				root: root.clone(),
				galaxy: galaxy.clone(),
				// The legacy route is outside the trusted-device layer: spool only.
				database: None,
			});
		let commanders = &self.commanders.with_reader(self.reader);
		let reader = self.reader;
		let capture_status = options.capture_status.clone();
		let capture = move |headers: HeaderMap| {
			let capture_status = capture_status.clone();
			async move {
				if !reader.authorizes(&headers) {
					return secured((
						StatusCode::UNAUTHORIZED,
						Json(json!({"error":"unauthorized"})),
					));
				}
				secured(Json(
					capture_status
						.as_ref()
						.map(edd_eddn::CaptureStatus::snapshot),
				))
			}
		};
		let signed_in = eddn_router(commanders, root.clone(), galaxy.clone(), database.clone())
			.merge(crate::galaxy::directory_router(commanders, galaxy.clone()))
			.merge(crate::galaxy::search_router(
				commanders,
				galaxy,
				options.search_metrics.clone(),
			))
			.merge(search_requests::router(
				reader,
				options.search_metrics.clone(),
			))
			.merge(public_search::report_router(
				reader,
				options.public_search.clone(),
			))
			.merge(deep_searches::router(reader, options.deep_searches.clone()))
			.merge(bookmarks::router(reader, options.accounts.clone()))
			.merge(colony_plans::router(reader, options.accounts.clone()))
			.merge(stances::router(commanders, options.accounts.clone()))
			.merge(maintenance::router(reader, database.clone()))
			.merge(galaxy::router(commanders, root, database))
			.route(
				"/v1/dashboard/commanders",
				get(commanders::list).with_state(commanders.clone()),
			)
			.route("/v1/dashboard/eddn/capture", get(capture));
		let trusted = matches!(self.sign_in, SignIn::TrustedDevices(_));
		let accounts = matches!(self.sign_in, SignIn::Accounts(_));
		Ok(shell_router()
			.route(
				"/dashboard/session",
				get(move || async move {
					secured(Json(json!({"trusted_devices":trusted,"accounts":accounts})))
				}),
			)
			.merge(legacy)
			.merge(self.protect(signed_in)))
	}
}

fn eddn_router(
	commanders: impl Into<Commanders>,
	root: Option<PathBuf>,
	galaxy: Option<GalaxyReader>,
	database: Option<DashboardDatabase>,
) -> Router {
	Router::new()
		.route("/v1/dashboard/eddn", get(eddn))
		.with_state(Inspector {
			commanders: commanders.into(),
			root,
			galaxy,
			database: database
				.map(|database| std::sync::Arc::new(eddn_status::Reader::new(database))),
		})
}

fn shell_router() -> Router {
	Router::new()
		.route("/dashboard", get(page))
		.route("/dashboard/", get(page))
		.route("/dashboard/app.js", get(script))
		.route("/dashboard/voice.js", get(voice_script))
		.route("/dashboard/commander.js", get(commander::script))
		.route("/dashboard/galaxy.js", get(galaxy::script))
		.route("/dashboard/style.css", get(style))
		.merge(pwa::router())
}

async fn trusted_access(
	State(credential): State<axum::http::HeaderValue>,
	mut request: axum::extract::Request,
	next: axum::middleware::Next,
) -> Response {
	// Browser requests from unrelated sites must not inherit local-network trust.
	let headers = request.headers();
	let cross_site = headers
		.get("sec-fetch-site")
		.is_some_and(|v| v == "cross-site");
	let wrong_origin = headers.contains_key(header::ORIGIN) && !origin_matches_host(headers);
	if cross_site || wrong_origin {
		return origin_refused();
	}
	// Omitting a credential already grants access, so one that a client still
	// sends, such as a remembered reader token, must not take it away.
	request
		.headers_mut()
		.insert(header::AUTHORIZATION, credential);
	next.run(request).await
}

#[derive(Clone)]
struct AccountAccess {
	accounts: edd_accounts::Accounts,
	/// What the routes below ask for. No client ever has it.
	credential: axum::http::HeaderValue,
	reader: Credential,
}

/// What the MCP server reads with the reader token: public EDDN reports, and the
/// database's own speed. Every other dashboard route needs a session.
const READER_REPORTS: [&str; 3] = [
	"/v1/dashboard/eddn",
	"/v1/dashboard/galaxy/query-performance",
	"/v1/dashboard/galaxy/write-timing",
];

/// Reports about the installation. A new feed beside them is one too, unless it is named here.
fn is_operational(path: &str) -> bool {
	path == "/v1/dashboard/database"
		|| path == "/v1/dashboard/eddn"
		|| path.starts_with("/v1/dashboard/eddn/")
		|| (path.starts_with("/v1/dashboard/galaxy/") && path != galaxy::DENSITY)
}

/// What a request of this account does. Searches have a body, so they are sent with POST, but
/// only read.
fn needs(method: &Method, path: &str, account: Uuid) -> (Operation, Resource) {
	let is_read = matches!(*method, Method::GET | Method::HEAD);
	let operation = if is_read {
		Operation::Read
	} else {
		Operation::Change
	};
	let is_below = |root: &str| {
		path.strip_prefix(root)
			.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
	};
	if path == "/v1/dashboard/maintenance" {
		(Operation::Change, Resource::Maintenance)
	} else if is_operational(path) {
		(Operation::Read, Resource::Maintenance)
	} else if is_below(deep_searches::PATH) {
		(operation, Resource::DeepSearches)
	} else if is_below(bookmarks::PATH) {
		(operation, Resource::Bookmarks(account))
	} else if is_below(colony_plans::PATH) {
		(operation, Resource::ColonyPlans(account))
	} else if is_below(stances::PATH) {
		(operation, Resource::Stances(account))
	} else if is_read || path.starts_with("/v1/dashboard/search/") {
		(Operation::Read, Resource::Dashboard)
	} else {
		(Operation::Change, Resource::Dashboard)
	}
}

async fn account_access(
	State(access): State<AccountAccess>,
	mut request: axum::extract::Request,
	next: axum::middleware::Next,
) -> Response {
	let path = request.uri().path();
	let headers = request.headers();
	if !(READER_REPORTS.contains(&path) && access.reader.authorizes(headers)) {
		let session = match access.accounts.authorize(request.method(), headers).await {
			Ok(session) => session,
			Err(refused) => return secured(refused),
		};
		let (operation, resource) = needs(request.method(), path, session.account());
		if !session.can(operation, resource) {
			return secured((
				StatusCode::FORBIDDEN,
				Json(json!({"error":"admin_required"})),
			));
		}
		request.extensions_mut().insert(session.guard());
		// For routes whose data belong to one account.
		request.extensions_mut().insert(session);
	}
	let headers = request.headers_mut();
	// The sign-in page's exact origin was checked above. The routes compare the
	// origin with this server's own name, which a proxy can change.
	if headers.contains_key(header::ORIGIN)
		&& let Some(origin) = headers
			.get(header::HOST)
			.and_then(|host| format!("https://{}", host.to_str().ok()?).parse().ok())
	{
		headers.insert(header::ORIGIN, origin);
	}
	headers.insert(header::AUTHORIZATION, access.credential);
	next.run(request).await
}

pub(crate) fn origin_matches_host(headers: &HeaderMap) -> bool {
	let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
	let origin = headers.get(header::ORIGIN).and_then(|v| {
		let value = v.to_str().ok()?;
		value
			.strip_prefix("https://")
			.or_else(|| value.strip_prefix("http://"))
	});
	origin.is_some() && origin == host
}

pub(crate) fn origin_refused() -> Response {
	secured((
		StatusCode::FORBIDDEN,
		Json(json!({"error":"dashboard_origin_refused"})),
	))
}

const CONTENT_SECURITY_POLICY: &str = concat!(
	"default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; ",
	"img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; ",
	"manifest-src 'self'; worker-src 'self'"
);

pub(crate) fn secured(body: impl IntoResponse) -> Response {
	let mut response = body.into_response();
	let headers = response.headers_mut();
	headers.insert(
		header::CACHE_CONTROL,
		axum::http::HeaderValue::from_static("no-store"),
	);
	headers.insert(
		header::X_CONTENT_TYPE_OPTIONS,
		axum::http::HeaderValue::from_static("nosniff"),
	);
	headers.insert(
		header::REFERRER_POLICY,
		axum::http::HeaderValue::from_static("no-referrer"),
	);
	headers.insert(
		header::CONTENT_SECURITY_POLICY,
		header::HeaderValue::from_static(CONTENT_SECURITY_POLICY),
	);
	response
}

async fn page() -> Response {
	secured(Html(include_str!("dashboard/index.html")))
}
async fn script() -> Response {
	secured((
		[(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
		include_str!("dashboard/app.js"),
	))
}
async fn voice_script() -> Response {
	secured((
		[(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
		include_str!("dashboard/voice.js"),
	))
}
async fn style() -> Response {
	secured((
		[(header::CONTENT_TYPE, "text/css; charset=utf-8")],
		include_str!("dashboard/style.css"),
	))
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Scope {
	#[default]
	Nearby,
	All,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
	after: Option<u64>,
	/// The `source_id` the cursor came from. A different source resets it.
	source: Option<String>,
	#[serde(default)]
	scope: Scope,
	#[serde(default = "default_radius")]
	radius_ly: f64,
	/// Whose position `nearby` means.
	commander: Option<String>,
}
fn default_radius() -> f64 {
	50.0
}

async fn eddn(
	State(state): State<Inspector>,
	headers: HeaderMap,
	query: Result<Query<Cursor>, axum::extract::rejection::QueryRejection>,
) -> Response {
	if !state.commanders.reader.authorizes(&headers) {
		return secured((
			StatusCode::UNAUTHORIZED,
			Json(json!({"error":"unauthorized"})),
		));
	}
	let Ok(Query(query)) = query else {
		return secured((
			StatusCode::BAD_REQUEST,
			Json(json!({"error":"invalid_inspector_cursor"})),
		));
	};
	if !query.radius_ly.is_finite() || !(1.0..=500.0).contains(&query.radius_ly) {
		return secured((
			StatusCode::BAD_REQUEST,
			Json(json!({"error":"invalid_inspector_radius"})),
		));
	}
	if state.root.is_none() && state.database.is_none() {
		return secured(Json(json!({"status":"not_configured","events":[]})));
	}
	let commander = match query.scope {
		Scope::Nearby => state
			.commanders
			.choose(query.commander.as_deref())
			.and_then(|entry| entry.app().cloned())
			.map(Some),
		Scope::All => Ok(None),
	};
	let commander = match commander {
		Ok(commander) => commander,
		Err(refused) => return secured(<(StatusCode, Json<Value>)>::from(refused)),
	};
	let mut response = match inspect(state, query, commander.as_ref()).await {
		Ok(value) => secured(Json(value)),
		Err(error) => secured(<(StatusCode, Json<Value>)>::from(error)),
	};
	if let Some(app) = commander {
		commanders::name(&mut response, &app.commander_id);
	}
	response
}

/// The reports near `commander`, or all of them.
async fn inspect(
	state: Inspector,
	query: Cursor,
	commander: Option<&App>,
) -> Result<Value, crate::failure::Failure> {
	let context = match commander {
		Some(app) => Some(app.context().await?),
		None => None,
	};
	let center = context
		.as_ref()
		.and_then(|c| coords(&c["confirmed_location"]["star_pos_ly"]));
	if context.is_some() && center.is_none() {
		return Ok(
			json!({"status":"center_unavailable", "events":[], "radius_ly":query.radius_ly}),
		);
	}
	let mut batch = read_source(&state, query.after, query.source.as_deref()).await?;
	if batch["status"] != "available" {
		return Ok(batch);
	}
	if let Some(center) = center {
		let mut events = std::mem::take(
			batch["events"]
				.as_array_mut()
				.expect("an available batch has events"),
		);
		let resolved = resolve_positions(state.galaxy.as_ref(), &events).await;
		let mut outside = 0;
		let mut unlocated = 0;
		events = filter_nearby(
			events,
			center,
			query.radius_ly,
			&resolved.positions,
			&mut outside,
			&mut unlocated,
		);
		batch["events"] = json!(events);
		batch["filter"] = json!({"scope":"nearby", "radius_ly":query.radius_ly, "center_ly":center,
			"location":context.as_ref().map(|c| &c["confirmed_location"]),
			"transport_gap":context.as_ref().map(|c| &c["transport_gap"]),
			"outside_radius":outside,"unlocated":unlocated,"lookup_status":resolved.status});
	} else {
		batch["filter"] = json!({"scope":"all", "outside_radius":0,"unlocated":0});
	}
	Ok(batch)
}

/// Reads the local spool or a database copy published by a worker on another
/// host, keeping the client's current source while it stays live. A cursor
/// from another source is not applied: the response starts that source afresh
/// and reports `source_changed`.
async fn read_source(
	state: &Inspector,
	after: Option<u64>,
	requested: Option<&str>,
) -> Result<Value, crate::failure::Failure> {
	let unavailable = || fail(FailureKind::Unavailable, "eddn_inspector_unavailable");
	let local = match state.root.clone() {
		Some(root) => {
			store_reads::offload(&state.commanders.read_slots, move || Ok(local_spool(&root)))
				.await?
		}
		None => None,
	};
	// A live local spool needs no database read.
	let latest = match (&state.database, &local) {
		(Some(reader), Some(local)) if !eddn_status::local_is_enough(local, requested) => {
			Some(reader.latest().await)
		}
		(Some(reader), None) => Some(reader.latest().await),
		_ => None,
	};
	let rows = match &latest {
		Some(eddn_status::Latest::Found(rows)) => rows.as_slice(),
		_ => &[],
	};
	let Some((id, choice, _)) = eddn_status::choose(local.as_ref(), rows, requested) else {
		if latest.is_none() {
			return Err(unavailable());
		}
		let status = match latest {
			Some(eddn_status::Latest::Empty) => "no_worker_status",
			Some(eddn_status::Latest::MigrationRequired) => "migration_required",
			_ => "unavailable",
		};
		return Ok(
			json!({"status":status,"source":"database","events":[],"sampled_at_unix":crate::now()}),
		);
	};
	let changed = requested.is_some_and(|previous| previous != id);
	let after = after.filter(|_| !changed);
	let mut batch = match choice {
		eddn_status::Choice::Database(row) => {
			let reader = state.database.as_ref().ok_or_else(unavailable)?;
			eddn_status::batch(reader.database(), row, after)
				.await
				.ok_or_else(unavailable)?
		}
		eddn_status::Choice::Spool => {
			let root = state.root.clone().ok_or_else(unavailable)?;
			let mut batch = store_reads::offload(&state.commanders.read_slots, move || {
				read_batch(&root, after).map_err(|error| {
					crate::failure::unavailable("eddn_inspector_unavailable", error)
				})
			})
			.await?;
			batch["source"] = json!("spool");
			batch
		}
	};
	batch["source_id"] = json!(id);
	batch["source_changed"] = json!(changed);
	Ok(batch)
}

/// The spool readable on this host: its canonical root, ACK and the ACK's
/// age by the local clock.
fn local_spool(root: &Path) -> Option<eddn_status::Local> {
	static HOST: std::sync::LazyLock<String> =
		std::sync::LazyLock::new(edd_galaxy_sync::eddn_status::worker_host);
	let path = root.join("ack.json");
	let age_seconds = std::fs::metadata(&path)
		.and_then(|m| m.modified())
		.ok()?
		.elapsed()
		.map_or(0.0, |age| age.as_secs_f64());
	let ack = read_json(&path, 64).ok()?.as_u64()?;
	let root = root
		.canonicalize()
		.ok()?
		.into_os_string()
		.into_string()
		.ok()?;
	Some(eddn_status::Local {
		host: HOST.clone(),
		root,
		ack,
		age_seconds,
	})
}

fn coords(value: &Value) -> Option<[f64; 3]> {
	let p = if value.is_array() {
		if value.as_array()?.len() != 3 {
			return None;
		}
		[value[0].as_f64()?, value[1].as_f64()?, value[2].as_f64()?]
	} else {
		[
			value["x"].as_f64()?,
			value["y"].as_f64()?,
			value["z"].as_f64()?,
		]
	};
	p.iter()
		.all(|n| n.is_finite() && n.abs() <= 1e7)
		.then_some(p)
}

pub(super) struct Resolved {
	pub(super) positions: std::collections::HashMap<usize, [f64; 3]>,
	pub(super) status: &'static str,
}

/// The system that a message names. Only the live galaxy is stored.
fn named_system(event: &Value) -> Option<(String, Option<SystemAddress>)> {
	let m = &event["payload"];
	// An explicitly supplied but invalid position must not be repaired by a name guess.
	if m.get("StarPos").is_some_and(|v| !v.is_null()) {
		return None;
	}
	let name = m["systemName"]
		.as_str()
		.or_else(|| m["StarSystem"].as_str())
		.or_else(|| m["System"].as_str())?;
	if name.is_empty() || name.len() > 256 {
		return None;
	}
	let version = event["envelope"]["header"]["gameversion"]
		.as_str()
		.unwrap_or("");
	let live = version.starts_with("CAPI-Live-")
		|| version
			.split('.')
			.next()
			.and_then(|v| v.parse::<u32>().ok())
			.is_some_and(|v| v >= 4);
	if !live {
		return None;
	}
	let address = match m.get("SystemAddress").filter(|v| !v.is_null()) {
		Some(value) => Some(
			crate::decimal_address(Some(value))?
				.parse()
				.ok()
				.and_then(SystemAddress::new)?,
		),
		None => None,
	};
	Some((name.into(), address))
}

pub(super) async fn resolve_positions(galaxy: Option<&GalaxyReader>, events: &[Value]) -> Resolved {
	let mut result = Resolved {
		positions: std::collections::HashMap::default(),
		status: "not_needed",
	};
	let (indexes, systems): (Vec<_>, Vec<_>) = events
		.iter()
		.enumerate()
		.filter_map(|(index, e)| named_system(e).map(|system| (index, system)))
		.unzip();
	if systems.is_empty() {
		return result;
	}
	let Some(galaxy) = galaxy else {
		result.status = "not_configured";
		return result;
	};
	let Ok(Ok(positions)) = tokio::time::timeout(
		std::time::Duration::from_secs(2),
		galaxy.positions(&systems),
	)
	.await
	else {
		result.status = "unavailable";
		return result;
	};
	result.positions = indexes
		.into_iter()
		.zip(positions)
		.filter_map(|(index, position)| Some((index, position?)))
		.collect();
	result.status = "available";
	result
}

fn filter_nearby(
	events: Vec<Value>,
	center: [f64; 3],
	radius: f64,
	resolved: &std::collections::HashMap<usize, [f64; 3]>,
	outside: &mut u64,
	unlocated: &mut u64,
) -> Vec<Value> {
	events
		.into_iter()
		.enumerate()
		.filter_map(|(index, mut event)| {
			let position =
				coords(&event["payload"]["StarPos"]).or_else(|| resolved.get(&index).copied());
			let Some(position) = position else {
				*unlocated += 1;
				return None;
			};
			let distance = (0..3)
				.map(|i| (position[i] - center[i]).powi(2))
				.sum::<f64>()
				.sqrt();
			if distance > radius {
				*outside += 1;
				return None;
			}
			event["distance_ly"] = json!(distance);
			event["distance_center_ly"] = json!(center);
			event["position_basis"] = json!(if coords(&event["payload"]["StarPos"]).is_some() {
				"event_star_pos"
			} else {
				"exact_galaxy_system"
			});
			Some(event)
		})
		.collect()
}

fn read_json(path: &Path, limit: u64) -> anyhow::Result<Value> {
	let mut bytes = Vec::new();
	File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
	anyhow::ensure!(bytes.len() as u64 <= limit, "inspector record bound");
	Ok(serde_json::from_slice(&bytes)?)
}

fn read_event(path: &Path, budget: &mut u64) -> Result<Option<Value>, &'static str> {
	let file = File::open(path).map_err(|error| {
		if error.kind() == std::io::ErrorKind::NotFound {
			"missing"
		} else {
			"unreadable"
		}
	})?;
	let length = file.metadata().map_err(|_withheld| "unreadable")?.len();
	if length > 256 * 1024 {
		return Err("oversized");
	}
	// Defer to the next page instead of dropping records when the page fills.
	if *budget == 0 || length > *budget {
		return Ok(None);
	}
	let mut bytes = Vec::new();
	file.take((*budget).min(256 * 1024))
		.read_to_end(&mut bytes)
		.map_err(|_withheld| "unreadable")?;
	*budget = budget.saturating_sub(bytes.len() as u64);
	serde_json::from_slice(&bytes)
		.map(Some)
		.map_err(|_withheld| "malformed")
}

fn read_batch(root: &Path, after: Option<u64>) -> anyhow::Result<Value> {
	let through = read_json(&root.join("ack.json"), 64)?
		.as_u64()
		.ok_or_else(|| anyhow::anyhow!("invalid ACK"))?;
	let worker = read_json(&root.join("worker-state.json"), 64 * 1024).ok();
	// First connection starts live. Later pages advance consecutively and stop
	// at bounded work limits; a checkpoint jump never silently discards records.
	let reset = after.is_some_and(|n| n > through);
	let after = after.filter(|n| *n <= through).unwrap_or(through);
	let mut skipped = 0;
	let mut reasons = std::collections::BTreeMap::<&str, u64>::new();
	let mut next = after;
	let mut events = Vec::new();
	let mut budget = 1024 * 1024;
	for n in after..through.min(after.saturating_add(128)) {
		let sequence = n + 1;
		let path = root.join("queue").join(format!("{sequence:020}.json"));
		let envelope = match read_event(&path, &mut budget) {
			Ok(Some(value)) => value,
			Ok(None) => break,
			Err(reason) => {
				skipped += 1;
				*reasons.entry(reason).or_default() += 1;
				next = sequence;
				continue;
			}
		};
		next = sequence;
		let outcome = worker
			.as_ref()
			.filter(|w| w["processed_through"].as_u64() == Some(sequence))
			.map(|w| w["last_outcome"].clone());
		events.push(json!({
			"source":"eddn", "sequence":sequence.to_string(),
			"id":format!("eddn:{sequence}"),
			"kind":envelope["message"]["event"].as_str().unwrap_or_else(|| envelope["$schemaRef"].as_str().unwrap_or("EDDN observation")),
			"observed_at":envelope["message"]["timestamp"],
			"received_at_unix":null,
			"payload":envelope["message"], "envelope":envelope,
			"processing":"worker_acknowledged", "outcome":outcome,
			"replay":null
		}));
	}
	Ok(
		json!({"status":"available", "live_only":true, "through":through.to_string(),
		"next_after":next.to_string(), "reset":reset, "skipped":skipped, "skip_reasons":reasons,
		"scanned":next-after, "has_more":next < through, "pending":(through-next).to_string(),
		"sampled_at_unix":crate::now(), "worker":worker, "events":events}),
	)
}

#[cfg(test)]
pub(crate) mod tests;
