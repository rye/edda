//! Private companion capture, retention, and authenticated reads.
use crate::failure::{Failure, FailureKind, fail};
use crate::{
	App, Credentials, construction_haul, expeditions, http_boundary,
	plotted_routes::{self, baselines::Baselines, reconnaissance},
};
use axum::{
	Extension, Json, Router,
	extract::{DefaultBodyLimit, Path, Query, State},
	http::{HeaderMap, StatusCode},
	routing::{get, post},
};
use edd_journal_protocol::{
	CompanionSnapshot, MAX_BATCH_BYTES,
	expeditions::EXPEDITIONS_FILE,
	route_history::{ROUTE_BASELINES_FILE, ROUTE_HISTORY_FILE},
	valid_companion_name,
};
use serde_json::{Value, json};
use std::{
	fs::{self, OpenOptions},
	io::{Read, Write},
	path::{self, PathBuf},
	sync::{Arc, Mutex},
};

mod holds;
#[cfg(test)]
pub(crate) use holds::tests::views as hold_views;

/// The companion files of one commander.
#[derive(Clone)]
pub(crate) struct Companion {
	/// For the API's own reader.
	pub(crate) routes: Router,
	app: App,
	files: Files,
}

impl Companion {
	/// The reads that the dashboard has too, for its own reader.
	pub(crate) fn dashboard(&self, reader: crate::Credential) -> Router {
		let mut files = self.files.clone();
		files.credentials.reader = reader;
		let expeditions = files.expeditions.as_ref();
		plotted_router("/v1/dashboard/commander", self.app.clone(), files.clone())
			.merge(expeditions.map_or_else(Router::new, |own| own.dashboard(reader)))
			.merge(holds::router("/v1/dashboard/commander", files))
	}

	#[cfg(test)]
	pub(crate) fn expeditions(&self) -> &expeditions::Own {
		self.files.expeditions.as_ref().unwrap()
	}
}

#[derive(Clone)]
struct Files {
	root: Arc<path::Path>,
	lock: Arc<Mutex<()>>,
	credentials: Credentials,
	collector: Arc<str>,
	reads: Arc<tokio::sync::Semaphore>,
	history: Arc<Mutex<crate::market_history::History>>,
	/// None without a galaxy database.
	baselines: Option<Baselines>,
	/// None only while the files are opened.
	expeditions: Option<expeditions::Own>,
}

#[cfg(test)]
pub(crate) fn router(root: PathBuf, app: &App) -> anyhow::Result<Router> {
	Ok(routes(root, app, None)?.routes)
}

/// The companion routes. Construction supply requests and route baseline checks
/// use the read-only galaxy database when configured.
pub(crate) fn routes(
	root: PathBuf,
	app: &App,
	galaxy: Option<crate::database::GalaxyReader>,
) -> anyhow::Result<Companion> {
	let mut files = open_files(root, app.credentials.clone(), app.collector_id.to_string())?;
	files.baselines = galaxy.clone().map(|galaxy| {
		let baselines = Baselines::new(&files.root, &files.collector, &files.lock, galaxy);
		// Routes that arrived while no catalog could be read.
		baselines.fill();
		baselines
	});
	let expeditions = expeditions::Own::new(
		expeditions::Files {
			root: Arc::clone(&files.root),
			collector: Arc::clone(&files.collector),
			lock: Arc::clone(&files.lock),
		},
		app,
		galaxy.clone(),
	);
	files.expeditions = Some(expeditions.clone());
	let haul = Router::new()
		.route("/v1/commander/construction/haul", get(suggest_haul))
		.route(
			"/v1/commander/construction/sources",
			get(construction_sources),
		)
		.layer(axum::middleware::map_response(no_store))
		.with_state((app.clone(), files.clone(), galaxy));
	let routes = file_routes(files.clone())
		.merge(holds::router("/v1/commander", files.clone()))
		.merge(plotted_router("/v1/commander", app.clone(), files.clone()))
		.merge(expeditions.reads("/v1/commander", app.credentials.reader))
		.merge(haul);
	Ok(Companion {
		routes,
		app: app.clone(),
		files,
	})
}

/// The plotted routes of one commander.
fn plotted_router(prefix: &str, app: App, files: Files) -> Router {
	Router::new()
		.route(&format!("{prefix}/routes"), get(route_history))
		.route(&format!("{prefix}/routes/current"), get(current_route))
		.route(
			&format!("{prefix}/routes/reconnaissance"),
			get(route_reconnaissance),
		)
		.layer(axum::middleware::map_response(no_store))
		.with_state((app, files))
}

fn open_files(root: PathBuf, credentials: Credentials, collector: String) -> anyhow::Result<Files> {
	fs::create_dir_all(&root)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
		if let Some(parent) = root.parent() {
			fs::File::open(parent)?.sync_all()?;
		}
	}
	let mut history = crate::market_history::History::open(root.join("market-history"))?;
	if root.join("Market.json").exists() {
		history.capture(&load(&root.join("Market.json"))?)?;
	}
	if root.join("NavRoute.json").exists() {
		plotted_routes::capture(&root, &collector, &load(&root.join("NavRoute.json"))?)?;
	}
	Ok(Files {
		root: root.into(),
		lock: Arc::new(Mutex::new(())),
		credentials,
		collector: collector.into(),
		reads: Arc::new(tokio::sync::Semaphore::new(4)),
		history: Arc::new(Mutex::new(history)),
		baselines: None,
		expeditions: None,
	})
}

fn file_routes(files: Files) -> Router {
	http_boundary::protect(
		Router::new().route("/v1/collector/files", post(upload)),
		files.credentials.collector,
	)
	.route("/v1/commander/files/{name}", get(read))
	.route("/v1/commander/market-snapshots", get(list_markets))
	.route("/v1/commander/market-snapshots/diff", get(diff_markets))
	.route("/v1/commander/market-snapshots/{id}", get(read_market))
	.layer(DefaultBodyLimit::max(MAX_BATCH_BYTES))
	.with_state(files)
}

pub(crate) async fn no_store(mut response: axum::response::Response) -> axum::response::Response {
	response.headers_mut().insert(
		axum::http::header::CACHE_CONTROL,
		axum::http::HeaderValue::from_static("no-store"),
	);
	response
}

type HaulState = (App, Files, Option<crate::database::GalaxyReader>);
type HaulError = (StatusCode, Json<Value>);

fn private_reader(files: &Files, headers: &HeaderMap) -> Result<(), HaulError> {
	if !files.credentials.reader.authorizes(headers)
		|| files.credentials.collector.authorizes(headers)
	{
		return Err((
			StatusCode::UNAUTHORIZED,
			Json(json!({"error":"unauthorized"})),
		));
	}
	Ok(())
}

/// The depot report and every market observation a haul or sourcing list
/// considers: private snapshots first, then public stations when asked for.
struct Supply {
	depot: construction_haul::Depot,
	markets: Vec<construction_haul::Market>,
	truncated: bool,
	public: Option<construction_haul::PublicContext>,
	now: chrono::DateTime<chrono::Utc>,
}

async fn gather_supply(
	(app, files, galaxy): HaulState,
	selector: edd_domain::query::ConstructionQuery,
	limits: construction_haul::Limits,
	public: Option<construction_haul::PublicOptions>,
	commodity: Option<&str>,
) -> Result<Supply, Failure> {
	let view = app.construction(selector).await?;
	let mut depot = construction_haul::Depot::from_view(view).map_err(|error| {
		let code = "construction_report_unavailable";
		crate::failure::log_cause(code, error);
		fail(FailureKind::Internal, code)
	})?;
	let now = std::time::SystemTime::now().into();
	if let Some(name) = commodity {
		depot.select_commodity(name);
	}
	if !depot.needs_markets() || depot.requirements_empty() {
		return Ok(Supply {
			depot,
			markets: Vec::new(),
			truncated: false,
			public: public.map(construction_haul::PublicContext::not_needed),
			now,
		});
	}
	let permit = Arc::clone(&files.reads)
		.try_acquire_owned()
		.map_err(|_busy| fail(FailureKind::Busy, "market_reads_busy"))?;
	let (depot, mut markets, truncated) = tokio::task::spawn_blocking(move || {
		let _permit = permit;
		let (root, markets, truncated) = files
			.history
			.lock()
			.map_err(|_poisoned| fail(FailureKind::Unavailable, "market_history_unavailable"))?
			.haul_candidates();
		let markets: Vec<_> = markets
			.into_iter()
			.map(|market| {
				let body = if depot.needs_body(&market, now, limits) {
					crate::market_history::load_candidate(&root, &market.snapshot_id).ok()
				} else {
					None
				};
				depot.market(market, body.as_ref())
			})
			.collect();
		Ok::<_, Failure>((depot, markets, truncated))
	})
	.await
	.map_err(|error| crate::failure::unavailable("market_history_unavailable", error))??;
	let public = if let Some(options) = public {
		let (context, stations) =
			construction_haul::gather(galaxy, &depot, &mut markets, options, limits).await;
		markets.extend(stations);
		Some(context)
	} else {
		None
	};
	Ok(Supply {
		depot,
		markets,
		truncated,
		public,
		now,
	})
}

async fn suggest_haul(
	State(state): State<HaulState>,
	headers: HeaderMap,
	Query(query): Query<edd_domain::query::ConstructionHaulQuery>,
) -> Result<Json<Value>, HaulError> {
	private_reader(&state.1, &headers)?;
	query
		.validate()
		.map_err(|_invalid| fail(FailureKind::Invalid, "invalid_construction_haul_query"))?;
	let limits = construction_haul::Limits {
		cargo_capacity: query.cargo_capacity,
		max_market_age_seconds: query.max_market_age_seconds.unwrap_or(3600),
	};
	let public = (query.public_supply == Some(true)).then(|| {
		construction_haul::PublicOptions::new(
			query.radius_ly,
			query.min_pad,
			query.max_arrival_ls,
			construction_haul::HAUL_ROWS,
		)
	});
	let selector = edd_domain::query::ConstructionQuery {
		market_id: query.market_id,
		station_name: query.station_name,
		..Default::default()
	};
	let supply = gather_supply(state, selector, limits, public, None).await?;
	Ok(Json(construction_haul::suggest(
		&supply.depot,
		&supply.markets,
		supply.now,
		limits,
		supply.truncated,
		supply.public.as_ref(),
	)))
}

async fn construction_sources(
	State(state): State<HaulState>,
	headers: HeaderMap,
	Query(query): Query<edd_domain::query::ConstructionSourcesQuery>,
) -> Result<Json<Value>, HaulError> {
	private_reader(&state.1, &headers)?;
	query
		.validate()
		.map_err(|_invalid| fail(FailureKind::Invalid, "invalid_construction_sources_query"))?;
	let limit = query
		.limit
		.and_then(|limit| usize::try_from(limit).ok())
		.unwrap_or(5);
	let limits = construction_haul::Limits {
		// No load is suggested here, so no capacity applies.
		cargo_capacity: 0,
		max_market_age_seconds: query.max_market_age_seconds.unwrap_or(3600),
	};
	let options = construction_haul::PublicOptions::new(
		query.radius_ly,
		query.min_pad,
		query.max_arrival_ls,
		construction_haul::HAUL_ROWS,
	);
	let selector = edd_domain::query::ConstructionQuery {
		market_id: query.market_id,
		station_name: query.station_name,
		..Default::default()
	};
	let supply = gather_supply(
		state,
		selector,
		limits,
		Some(options),
		query.commodity.as_deref(),
	)
	.await?;
	let context = supply
		.public
		.unwrap_or_else(|| construction_haul::PublicContext::not_needed(options));
	Ok(Json(construction_haul::sources(
		&supply.depot,
		&supply.markets,
		supply.now,
		limits,
		supply.truncated,
		&context,
		construction_haul::Selection {
			commodity: query.commodity.as_deref(),
			limit,
		},
	)))
}

type Error = (StatusCode, &'static str);
fn unavailable() -> Error {
	(
		StatusCode::INTERNAL_SERVER_ERROR,
		"companion storage unavailable",
	)
}
fn internal(error: impl Into<anyhow::Error>) -> Error {
	let answer = unavailable();
	crate::failure::warn("cannot save or read the copies of the game's files", error);
	answer
}

async fn upload(
	voice: Option<Extension<crate::footfall::Sources>>,
	State(files): State<Files>,
	Extension(permit): Extension<Arc<http_boundary::UploadPermit>>,
	Json(snapshot): Json<CompanionSnapshot>,
) -> Result<Json<Value>, Error> {
	if snapshot.collector_id != *files.collector {
		return Err((StatusCode::FORBIDDEN, "collector not enrolled"));
	}
	if !snapshot.valid() {
		return Err((StatusCode::BAD_REQUEST, "invalid companion snapshot"));
	}
	let plotted = (snapshot.name == "NavRoute.json")
		.then(|| (files.baselines.clone(), files.expeditions.clone()));
	let stored = tokio::task::spawn_blocking(move || {
		let _permit = permit;
		let _lock = files.lock.lock().map_err(|_poisoned| unavailable())?;
		let path = files.root.join(&snapshot.name);
		if path.exists() {
			let old = load(&path).map_err(internal)?;
			if old["snapshot"]["sha256"].as_str() == Some(&snapshot.sha256) {
				return Ok(Json(json!({"name":snapshot.name,"sha256":snapshot.sha256})));
			}
		} else {
			let count = fs::read_dir(&*files.root)
				.map_err(internal)?
				.filter(|entry| {
					!entry.as_ref().is_ok_and(|entry| {
						[ROUTE_HISTORY_FILE, ROUTE_BASELINES_FILE, EXPEDITIONS_FILE]
							.iter()
							.any(|name| entry.file_name() == *name)
					})
				})
				.count();
			if count >= 64 {
				return Err((
					StatusCode::INSUFFICIENT_STORAGE,
					"companion file capacity reached",
				));
			}
		}
		let value = json!({
			"snapshot": snapshot,
			"received_at_unix": crate::now(),
			"retention": "latest_observed_version",
		});
		files
			.history
			.lock()
			.map_err(|_poisoned| unavailable())?
			.capture(&value)
			.map_err(internal)?;
		if snapshot.name == "NavRoute.json" {
			plotted_routes::capture(&files.root, &files.collector, &value).map_err(internal)?;
			// The route is stored either way.
			if let Err(error) = expeditions::note_plot(&files.root, &files.collector) {
				crate::failure::warn(
					"a plotted route was saved, but could not be added to the expedition",
					error,
				);
			}
		}
		let bytes = serde_json::to_vec(&value).map_err(internal)?;
		publish(&files.root, &path, &bytes).map_err(internal)?;
		if snapshot.name == "Status.json"
			&& let Some(Extension(voice)) = voice
		{
			voice.observe(&snapshot.content);
		}
		Ok(Json(json!({"name":snapshot.name,"sha256":snapshot.sha256})))
	})
	.await
	.map_err(internal)??;
	if let Some((baselines, expeditions)) = plotted {
		// Now, before a public report of the same route can hide what was missing.
		// The collector doesn't wait for it.
		if let Some(baselines) = baselines {
			baselines.fill();
		}
		if let Some(expeditions) = expeditions {
			expeditions.check();
		}
	}
	Ok(stored)
}

pub(crate) fn publish(root: &path::Path, path: &path::Path, bytes: &[u8]) -> std::io::Result<()> {
	// Both destinations share the same writer lock and atomic replacement.
	let temp = root.join(".incoming");
	let mut options = OpenOptions::new();
	options.write(true).create(true).truncate(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
	}
	let mut file = options.open(&temp)?;
	file.write_all(bytes)?;
	file.sync_all()?;
	fs::rename(&temp, path)?;
	#[cfg(unix)]
	fs::File::open(root)?.sync_all()?;
	Ok(())
}

type RouteState = (App, Files);

async fn route_history(
	State(state): State<RouteState>,
	headers: HeaderMap,
) -> Result<Json<Value>, crate::routes::HttpError> {
	read_routes(state, headers, Ok(()), |stored, (), journal, position| {
		Ok(plotted_routes::view(
			journal,
			&stored.history()?,
			None,
			position,
		))
	})
	.await
}

async fn current_route(
	State(state): State<RouteState>,
	headers: HeaderMap,
	page: Result<Query<plotted_routes::Page>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, crate::routes::HttpError> {
	let page = page
		.ok()
		.map(|Query(page)| page)
		.filter(plotted_routes::Page::valid)
		.ok_or_else(|| fail(FailureKind::Invalid, "invalid_route_page"));
	read_routes(state, headers, page, |stored, page, journal, position| {
		Ok(plotted_routes::view(
			journal,
			&stored.history()?,
			Some(&page),
			position,
		))
	})
	.await
}

/// What the public catalog had about each system of a route before it was plotted.
async fn route_reconnaissance(
	State(state): State<RouteState>,
	headers: HeaderMap,
	query: Result<Query<reconnaissance::Query>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, crate::routes::HttpError> {
	let is_configured = state.1.baselines.is_some();
	let query = query
		.ok()
		.map(|Query(query)| query)
		.filter(reconnaissance::Query::valid)
		.ok_or_else(|| fail(FailureKind::Invalid, "invalid_route_reconnaissance_query"));
	read_routes(
		state,
		headers,
		query,
		move |stored, query, journal, position| {
			let evidence = if is_configured {
				reconnaissance::Evidence::from(stored.baselines())
			} else {
				reconnaissance::Evidence::NotConfigured
			};
			reconnaissance::view(journal, &stored.history()?, &evidence, &query, position)
				.ok_or_else(|| fail(FailureKind::NotFound, "route_not_found"))
		},
	)
	.await
}

/// The route files, read under the lock of their writers.
struct StoredRoutes<'a> {
	files: &'a Files,
}

impl StoredRoutes<'_> {
	fn history(
		&self,
	) -> Result<edd_journal_protocol::route_history::RouteSnapshotHistory, Failure> {
		let code = "route_history_unavailable";
		let _lock = self
			.files
			.lock
			.lock()
			.map_err(|_poisoned| fail(FailureKind::Unavailable, code))?;
		plotted_routes::load(&self.files.root, &self.files.collector)
			.map_err(|error| crate::failure::unavailable(code, error))
	}

	/// None if they can't be read. Then every system is uncertain, and the routes are
	/// still there.
	fn baselines(&self) -> Option<edd_journal_protocol::route_history::RouteBaselines> {
		let _lock = self.files.lock.lock().ok()?;
		plotted_routes::baselines::load(&self.files.root)
			.inspect_err(|error| {
				plotted_routes::baselines::warn_unreadable(error);
			})
			.ok()
	}
}

async fn read_routes<Q: Send + 'static>(
	(app, files): RouteState,
	headers: HeaderMap,
	query: Result<Q, Failure>,
	view: impl FnOnce(
		&StoredRoutes<'_>,
		Q,
		&edd_commander_state::route_journal::RouteJournal,
		crate::read_models::Position,
	) -> Result<Value, Failure>
	+ Send
	+ 'static,
) -> Result<Json<Value>, crate::routes::HttpError> {
	if !files.credentials.reader.authorizes(&headers) {
		return Err((
			StatusCode::UNAUTHORIZED,
			Json(json!({"error":"unauthorized"})),
		));
	}
	let query = query?;
	let result = app
		.read_journal(move |commander, position| {
			let stored = StoredRoutes { files: &files };
			view(&stored, query, commander.routes(), position)
		})
		.await?;
	Ok(Json(result))
}

async fn market_read<E: From<Error> + Send + 'static>(
	files: Files,
	headers: HeaderMap,
	operation: impl FnOnce(&crate::market_history::History) -> Result<Value, E> + Send + 'static,
) -> Result<
	(
		[(axum::http::header::HeaderName, &'static str); 1],
		Json<Value>,
	),
	E,
> {
	if !files.credentials.reader.authorizes(&headers) {
		return Err((StatusCode::UNAUTHORIZED, "unauthorized").into());
	}
	let permit = Arc::clone(&files.reads)
		.try_acquire_owned()
		.map_err(|_busy| (StatusCode::TOO_MANY_REQUESTS, "market reads busy"))?;
	tokio::task::spawn_blocking(move || {
		let _permit = permit;
		let history = files.history.lock().map_err(|_poisoned| unavailable())?;
		Ok((
			[(axum::http::header::CACHE_CONTROL, "no-store")],
			Json(operation(&history)?),
		))
	})
	.await
	.map_err(internal)?
}

async fn list_markets(
	State(files): State<Files>,
	headers: HeaderMap,
	Query(query): Query<crate::market_history::Query>,
) -> Result<
	(
		[(axum::http::header::HeaderName, &'static str); 1],
		Json<Value>,
	),
	Error,
> {
	market_read(files, headers, move |history| {
		history
			.list(&query)
			.map_err(|_invalid| (StatusCode::BAD_REQUEST, "invalid market query"))
	})
	.await
}

/// A market comparison refusal with a machine-readable code.
struct DiffError(StatusCode, &'static str);

impl From<Error> for DiffError {
	fn from((status, _): Error) -> Self {
		let code = match status {
			StatusCode::UNAUTHORIZED => "unauthorized",
			StatusCode::TOO_MANY_REQUESTS => "market_reads_busy",
			_ => "market_history_unavailable",
		};
		Self(status, code)
	}
}

impl From<crate::market_diff::Refusal> for DiffError {
	fn from(refusal: crate::market_diff::Refusal) -> Self {
		use crate::market_diff::Refusal;
		let status = match refusal {
			Refusal::Invalid => StatusCode::BAD_REQUEST,
			Refusal::NotFound => StatusCode::NOT_FOUND,
			Refusal::DifferentMarkets => StatusCode::CONFLICT,
			Refusal::Unreadable => StatusCode::UNPROCESSABLE_ENTITY,
		};
		Self(status, refusal.code())
	}
}

impl axum::response::IntoResponse for DiffError {
	fn into_response(self) -> axum::response::Response {
		(
			self.0,
			[(axum::http::header::CACHE_CONTROL, "no-store")],
			Json(json!({"error": self.1})),
		)
			.into_response()
	}
}

async fn diff_markets(
	State(files): State<Files>,
	headers: HeaderMap,
	query: Result<Query<crate::market_diff::Query>, axum::extract::rejection::QueryRejection>,
) -> Result<
	(
		[(axum::http::header::HeaderName, &'static str); 1],
		Json<Value>,
	),
	DiffError,
> {
	market_read(files, headers, move |history| {
		let Query(query) = query.map_err(|_invalid| crate::market_diff::Refusal::Invalid)?;
		Ok(crate::market_diff::diff(history, &query)?)
	})
	.await
}

async fn read_market(
	State(files): State<Files>,
	headers: HeaderMap,
	Path(id): Path<String>,
) -> Result<
	(
		[(axum::http::header::HeaderName, &'static str); 1],
		Json<Value>,
	),
	Error,
> {
	if !crate::market_history::valid_id(&id) {
		return Err((StatusCode::BAD_REQUEST, "invalid snapshot id"));
	}
	market_read(files, headers, move |history| {
		history
			.read(&id)
			.map_err(internal)?
			.ok_or((StatusCode::NOT_FOUND, "market snapshot not found"))
	})
	.await
}

fn load(path: &path::Path) -> anyhow::Result<Value> {
	load_bounded(path, MAX_BATCH_BYTES)
}

pub(crate) fn load_bounded(path: &path::Path, maximum: usize) -> anyhow::Result<Value> {
	use anyhow::ensure;
	let meta = fs::symlink_metadata(path)?;
	ensure!(
		meta.is_file() && meta.len() <= maximum as u64,
		"invalid stored companion"
	);
	let mut bytes = Vec::new();
	fs::File::open(path)?
		.take(maximum as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= maximum, "oversize stored companion");
	Ok(serde_json::from_slice(&bytes)?)
}

async fn read(
	State(files): State<Files>,
	headers: HeaderMap,
	Path(name): Path<String>,
) -> Result<
	(
		[(axum::http::header::HeaderName, &'static str); 1],
		Json<Value>,
	),
	Error,
> {
	if !files.credentials.reader.authorizes(&headers) {
		return Err((StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if !valid_companion_name(&name) {
		return Err((StatusCode::BAD_REQUEST, "invalid companion name"));
	}
	let permit = Arc::clone(&files.reads)
		.try_acquire_owned()
		.map_err(|_busy| (StatusCode::TOO_MANY_REQUESTS, "companion reads busy"))?;
	tokio::task::spawn_blocking(move || {
		let _permit = permit;
		let _lock = files.lock.lock().map_err(|_poisoned| unavailable())?;
		let path = files.root.join(name);
		if !path.exists() {
			return Err((StatusCode::NOT_FOUND, "no observed companion snapshot"));
		}
		Ok((
			[(axum::http::header::CACHE_CONTROL, "no-store")],
			Json(load(&path).map_err(internal)?),
		))
	})
	.await
	.map_err(internal)?
}

#[cfg(test)]
mod tests {
	use super::*;
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use sha2::{Digest, Sha256};
	use tower::ServiceExt;

	#[tokio::test]
	async fn file_audiences_integrity_latest_replacement_and_restart() {
		let root = std::env::temp_dir().join(format!("edd-file-api-{}", uuid::Uuid::new_v4()));
		let credentials = Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)
		.unwrap();
		let app =
			file_routes(open_files(root.clone(), credentials.clone(), "gaspra".into()).unwrap());
		let mut snapshot = CompanionSnapshot {
			schema_version: 1,
			collector_id: "gaspra".into(),
			name: "Market.json".into(),
			captured_at_unix: 10,
			content: "{\"MarketID\":18446744073709551615,\"Items\":[]}".into(),
			sha256: String::new(),
		};
		snapshot.sha256 = format!("{:x}", Sha256::digest(snapshot.content.as_bytes()));
		let upload = |s: &CompanionSnapshot, token: &str| {
			Request::post("/v1/collector/files")
				.header("Authorization", format!("Bearer {token}"))
				.header("Content-Type", "application/json")
				.body(Body::from(serde_json::to_vec(s).unwrap()))
				.unwrap()
		};
		let read = |token: &str| {
			Request::get("/v1/commander/files/Market.json")
				.header("Authorization", format!("Bearer {token}"))
				.body(Body::empty())
				.unwrap()
		};
		assert_eq!(
			app.clone()
				.oneshot(upload(&snapshot, "synthetic-reader-audience-token"))
				.await
				.unwrap()
				.status(),
			StatusCode::UNAUTHORIZED
		);
		assert_eq!(
			app.clone()
				.oneshot(read("synthetic-reader-audience-token"))
				.await
				.unwrap()
				.status(),
			StatusCode::NOT_FOUND
		);
		for _ in 0..2 {
			assert_eq!(
				app.clone()
					.oneshot(upload(&snapshot, "synthetic-collector-audience-token"))
					.await
					.unwrap()
					.status(),
				StatusCode::OK
			);
		}
		let original = fs::read(root.join("Market.json")).unwrap();
		assert_eq!(
			app.clone()
				.oneshot(read("synthetic-collector-audience-token"))
				.await
				.unwrap()
				.status(),
			StatusCode::UNAUTHORIZED
		);
		snapshot.content = "{\"Items\":[{\"Name\":\"platinum\",\"SellPrice\":123}]}".into();
		assert_eq!(
			app.clone()
				.oneshot(upload(&snapshot, "synthetic-collector-audience-token"))
				.await
				.unwrap()
				.status(),
			StatusCode::BAD_REQUEST
		);
		assert_eq!(fs::read(root.join("Market.json")).unwrap(), original);
		snapshot.sha256 = format!("{:x}", Sha256::digest(snapshot.content.as_bytes()));
		assert_eq!(
			app.oneshot(upload(&snapshot, "synthetic-collector-audience-token"))
				.await
				.unwrap()
				.status(),
			StatusCode::OK
		);
		let restarted =
			file_routes(open_files(root.clone(), credentials, "gaspra".into()).unwrap());
		let response = restarted
			.oneshot(read("synthetic-reader-audience-token"))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		let view: Value = serde_json::from_slice(
			&to_bytes(response.into_body(), MAX_BATCH_BYTES)
				.await
				.unwrap(),
		)
		.unwrap();
		assert_eq!(view["snapshot"]["content"], snapshot.content);
		fs::remove_dir_all(root).unwrap();
	}

	/// Routes over three retained snapshots: two of market 1, one of market 2.
	fn diff_fixture(root: &path::Path) -> (Router, Vec<String>) {
		let credentials = Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)
		.unwrap();
		let files = open_files(root.to_path_buf(), credentials, "gaspra".into()).unwrap();
		let mut ids = Vec::new();
		for (market, time) in [
			(1, "2026-10-31T22:00:00Z"),
			(1, "2026-10-31T23:00:00Z"),
			(2, "2026-10-31T23:30:00Z"),
		] {
			let content = json!({"MarketID":market,"timestamp":time,"Items":[{"Name":"gold","Stock":market}]}).to_string();
			let sha256 = format!("{:x}", Sha256::digest(content.as_bytes()));
			let snapshot = CompanionSnapshot {
				schema_version: 1,
				collector_id: "gaspra".into(),
				name: "Market.json".into(),
				captured_at_unix: 10,
				content,
				sha256: sha256.clone(),
			};
			files
				.history
				.lock()
				.unwrap()
				.capture(&json!({"snapshot":snapshot,"received_at_unix":20}))
				.unwrap();
			ids.push(sha256);
		}
		(file_routes(files), ids)
	}

	async fn call(app: &Router, path: String, token: &str) -> (StatusCode, Value) {
		let request = Request::get(path)
			.header("Authorization", format!("Bearer {token}"))
			.body(Body::empty())
			.unwrap();
		let response = app.clone().oneshot(request).await.unwrap();
		let status = response.status();
		let body = to_bytes(response.into_body(), MAX_BATCH_BYTES)
			.await
			.unwrap();
		(status, serde_json::from_slice(&body).unwrap_or(Value::Null))
	}

	#[tokio::test]
	async fn market_diff_route_is_reader_only_and_reports_refusal_codes() {
		let root =
			std::env::temp_dir().join(format!("edd-market-diff-api-{}", uuid::Uuid::new_v4()));
		let (app, ids) = diff_fixture(&root);
		let call = |path: String, token: &'static str| {
			let app = app.clone();
			async move { call(&app, path, token).await }
		};
		let reader = "synthetic-reader-audience-token";
		let (status, view) = call(
			"/v1/commander/market-snapshots/diff?market_id=1".into(),
			reader,
		)
		.await;
		assert_eq!(status, StatusCode::OK);
		assert_eq!(view["status"], "compared");
		assert_eq!(
			(&view["from"]["snapshot_id"], &view["to"]["snapshot_id"]),
			(&json!(ids[0]), &json!(ids[1]))
		);
		let (status, view) = call(
			format!(
				"/v1/commander/market-snapshots/diff?from={}&to={}",
				ids[0], ids[2]
			),
			reader,
		)
		.await;
		assert_eq!(
			(status, view),
			(StatusCode::CONFLICT, json!({"error":"different_markets"}))
		);
		let (status, view) = call(
			"/v1/commander/market-snapshots/diff?market_id=2".into(),
			reader,
		)
		.await;
		assert_eq!(
			(status, &view["status"]),
			(StatusCode::OK, &json!("insufficient_history"))
		);
		let (status, view) = call(
			"/v1/commander/market-snapshots/diff?market_id=1&unknown=1".into(),
			reader,
		)
		.await;
		assert_eq!(
			(status, view),
			(
				StatusCode::BAD_REQUEST,
				json!({"error":"invalid_market_diff_query"})
			)
		);
		let (status, view) = call(
			format!("/v1/commander/market-snapshots/diff?to={}", "f".repeat(64)),
			reader,
		)
		.await;
		assert_eq!(
			(status, view),
			(
				StatusCode::NOT_FOUND,
				json!({"error":"market_snapshot_not_found"})
			)
		);
		let (status, view) = call(
			"/v1/commander/market-snapshots/diff?market_id=1".into(),
			"synthetic-collector-audience-token",
		)
		.await;
		assert_eq!(
			(status, view),
			(StatusCode::UNAUTHORIZED, json!({"error":"unauthorized"}))
		);
		fs::remove_dir_all(root).unwrap();
	}
}

#[cfg(test)]
#[path = "companion_construction_tests.rs"]
mod construction_tests;
