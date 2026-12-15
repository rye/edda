//! Embedded event inspection and explicit database storage maintenance.
//! EDDN inspection never mutates the queue or controls operational processes.
use crate::{
	App,
	failure::{FailureKind, fail},
	store_reads,
};
use axum::{
	Json, Router,
	extract::{Query, State},
	http::{HeaderMap, StatusCode, header},
	response::{Html, IntoResponse, Response},
	routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
};

#[derive(Clone)]
struct Inspector {
	app: App,
	root: Option<PathBuf>,
	pool: Option<sqlx::PgPool>,
	/// Dashboard database: EDDN worker status published by a remote worker.
	database: Option<std::sync::Arc<eddn_status::Reader>>,
}

mod commander;
mod database;
mod eddn_status;
mod galaxy;
mod pwa;
#[derive(Clone, Default)]
pub(crate) struct Options {
	pub trusted_devices: bool,
	pub database: Option<String>,
	pub database_host: Option<String>,
	pub database_port: Option<u16>,
	pub maintenance_user: Option<String>,
	pub capture_status: Option<edda_eddn::CaptureStatus>,
}

#[cfg(test)]
pub(crate) fn router(app: App, root: Option<PathBuf>, pool: Option<sqlx::PgPool>) -> Router {
	router_with_options(app, root, pool, &Options::default()).unwrap()
}

pub(crate) fn router_with_options(
	app: App,
	root: Option<PathBuf>,
	pool: Option<sqlx::PgPool>,
	options: &Options,
) -> anyhow::Result<Router> {
	let database_pool = database::pool(options)?;
	let legacy = Router::new()
		.route("/v1/inspector/eddn", get(eddn))
		.with_state(Inspector {
			app: app.clone(),
			root: root.clone(),
			pool: pool.clone(),
			// The legacy route is outside the trusted-device layer: spool only.
			database: None,
		});
	let mut dashboard_app = app;
	let mut trusted_header = None;
	if options.trusted_devices {
		let mut bytes = [0u8; 32];
		getrandom::fill(&mut bytes)
			.map_err(|_| anyhow::anyhow!("dashboard session initialization failed"))?;
		let secret = format!("{:x}", sha2::digest::Output::<sha2::Sha256>::from(bytes));
		dashboard_app.credentials.reader = crate::Credential::new(&secret);
		trusted_header = Some(format!("Bearer {secret}").parse::<axum::http::HeaderValue>()?);
	}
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
		.with_state(dashboard_app.clone());
	let reader = dashboard_app.credentials.reader;
	let mut private = eddn_router(
		dashboard_app.clone(),
		root.clone(),
		pool.clone(),
		database_pool.clone(),
	)
	.merge(streams)
	.merge(crate::galaxy::directory_router(
		dashboard_app.clone(),
		pool.clone(),
	))
	.merge(crate::galaxy::search_router(dashboard_app.clone(), pool))
	.merge(commander::router(dashboard_app.clone()))
	.merge(database::router(reader, database_pool.clone()))
	.merge(galaxy::router(dashboard_app, root, database_pool));
	let capture_status = options.capture_status.clone();
	private = private.route(
		"/v1/dashboard/eddn/capture",
		get(move |headers: HeaderMap| {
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
						.map(edda_eddn::CaptureStatus::snapshot),
				))
			}
		}),
	);
	if let Some(header) = trusted_header {
		private = private.layer(axum::middleware::from_fn_with_state(header, trusted_access));
	}
	let trusted = options.trusted_devices;
	Ok(shell_router()
		.route(
			"/dashboard/session",
			get(move || async move { secured(Json(json!({"trusted_devices":trusted}))) }),
		)
		.merge(legacy)
		.merge(private))
}

pub(crate) fn eddn_router(
	app: App,
	root: Option<PathBuf>,
	pool: Option<sqlx::PgPool>,
	database: Option<sqlx::PgPool>,
) -> Router {
	Router::new()
		.route("/v1/dashboard/eddn", get(eddn))
		.with_state(Inspector {
			app,
			root,
			pool,
			database: database.map(|pool| std::sync::Arc::new(eddn_status::Reader::new(pool))),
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

fn secured(body: impl IntoResponse) -> Response {
	let mut response = body.into_response();
	let headers = response.headers_mut();
	headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
	headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
	headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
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
}
fn default_radius() -> f64 {
	50.0
}

async fn eddn(
	State(state): State<Inspector>,
	headers: HeaderMap,
	query: Result<Query<Cursor>, axum::extract::rejection::QueryRejection>,
) -> Response {
	if !state.app.credentials.reader.authorizes(&headers) {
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
	match inspect(state, query).await {
		Ok(value) => secured(Json(value)),
		Err(error) => secured(<(StatusCode, Json<Value>)>::from(error)),
	}
}

async fn inspect(state: Inspector, query: Cursor) -> Result<Value, crate::failure::Failure> {
	let context = if query.scope == Scope::Nearby {
		Some(state.app.context().await?)
	} else {
		None
	};
	let center = context
		.as_ref()
		.and_then(|c| coords(&c["confirmed_location"]["star_pos_ly"]));
	if query.scope == Scope::Nearby && center.is_none() {
		return Ok(
			json!({"status":"center_unavailable", "events":[], "radius_ly":query.radius_ly}),
		);
	}
	let mut batch = read_source(&state, query.after, query.source.as_deref()).await?;
	if batch["status"] != "available" {
		return Ok(batch);
	}
	if let Some(center) = center {
		let mut events = std::mem::take(batch["events"].as_array_mut().unwrap());
		let resolved = resolve_positions(state.pool.as_ref(), &events).await;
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
		Some(root) => store_reads::offload(&state.app, move || Ok(local_spool(&root))).await?,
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
			eddn_status::batch(reader.pool(), row, after)
				.await
				.ok_or_else(unavailable)?
		}
		eddn_status::Choice::Spool => {
			let root = state.root.clone().ok_or_else(unavailable)?;
			let mut batch = store_reads::offload(&state.app, move || {
				read_batch(&root, after).map_err(|_| unavailable())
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
		std::sync::LazyLock::new(edda_galaxy_sync::eddn_status::worker_host);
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

fn lookup_key(event: &Value) -> Option<(String, String, Option<String>)> {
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
	let world = if version.starts_with("CAPI-Live-")
		|| version
			.split('.')
			.next()
			.and_then(|v| v.parse::<u32>().ok())
			.is_some_and(|v| v >= 4)
	{
		"live"
	} else if version.starts_with("CAPI-Legacy-") || version.starts_with("3.") {
		"legacy"
	} else {
		return None;
	};
	let address = match m.get("SystemAddress").filter(|v| !v.is_null()) {
		Some(value) => Some(crate::decimal_address(Some(value))?),
		None => None,
	};
	Some((world.into(), name.into(), address))
}

/// Finds each requested system's coordinates, at most two matches per request.
/// Binds: worlds, names, optional addresses.
///
/// Each name branch names its world as a literal. The name index is partial on
/// the live world, so comparing `world` to a column would make PostgreSQL scan
/// every system. Each branch's `q` conditions keep it from running otherwise.
/// The tiered overlay is a security-barrier view over a derived `data` column,
/// so name branches can't use that index there; its address branch can use the
/// primary key.
fn positions_sql(relation: &str) -> String {
	format!(
		"SELECT q.ordinality::bigint-1,coalesce(s.data->'coords','null'::jsonb)
		FROM unnest($1::text[],$2::text[],$3::text[]) WITH ORDINALITY AS q(world,name,address,ordinality)
		CROSS JOIN LATERAL (
			SELECT data FROM {relation}
			WHERE q.address IS NOT NULL AND world=q.world AND kind='system' AND key=q.address
			  AND data->>'name'=q.name
			UNION ALL
			SELECT data FROM {relation}
			WHERE q.address IS NULL AND q.world='live' AND world='live' AND kind='system'
			  AND data->>'name'=q.name
			UNION ALL
			SELECT data FROM {relation}
			WHERE q.address IS NULL AND q.world='legacy' AND world='legacy' AND kind='system'
			  AND data->>'name'=q.name
			LIMIT 2
		) s"
	)
}

pub(super) async fn resolve_positions(pool: Option<&sqlx::PgPool>, events: &[Value]) -> Resolved {
	let mut result = Resolved {
		positions: std::collections::HashMap::default(),
		status: "not_needed",
	};
	let keys = events
		.iter()
		.enumerate()
		.filter_map(|(index, e)| lookup_key(e).map(|key| (index, key)))
		.collect::<Vec<_>>();
	if keys.is_empty() {
		return result;
	}
	let Some(pool) = pool else {
		result.status = "not_configured";
		return result;
	};
	let worlds = keys.iter().map(|(_, k)| k.0.clone()).collect::<Vec<_>>();
	let names = keys.iter().map(|(_, k)| k.1.clone()).collect::<Vec<_>>();
	let addresses = keys.iter().map(|(_, k)| k.2.clone()).collect::<Vec<_>>();
	// Exact, same-world identity only. Two matches deliberately remain ambiguous.
	let work = async {
		let mut db = pool.acquire().await?;
		let layout: Option<String> =
			sqlx::query_scalar("SELECT current_setting('edda.galaxy_layout',true)")
				.fetch_one(&mut *db)
				.await?;
		let relation = match layout.as_deref() {
			None | Some("" | "legacy") => "edda_galaxy.entity",
			Some("tiered-v1") => "edda_galaxy_v1.legacy_overlay",
			_ => return Err(sqlx::Error::Protocol("unsupported galaxy layout".into())),
		};
		// Preserve the old scoped observation/name domain. This inspector does
		// not use the dump-wide index to change missing/ambiguous resolution.
		sqlx::query_as::<_, (i64, Value)>(&positions_sql(relation))
			.bind(worlds)
			.bind(names)
			.bind(addresses)
			.fetch_all(&mut *db)
			.await
	};
	let Ok(Ok(rows)) = tokio::time::timeout(std::time::Duration::from_secs(2), work).await else {
		result.status = "unavailable";
		return result;
	};
	let mut candidates = std::collections::HashMap::<usize, Vec<Value>>::new();
	for (index, position) in rows {
		if let Ok(index) = usize::try_from(index) {
			candidates.entry(index).or_default().push(position);
		}
	}
	for (index, candidates) in candidates {
		if candidates.len() == 1
			&& let (Some((event_index, _)), Some(position)) =
				(keys.get(index), coords(&candidates[0]))
		{
			result.positions.insert(*event_index, position);
		}
	}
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
	let length = file.metadata().map_err(|_| "unreadable")?.len();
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
		.map_err(|_| "unreadable")?;
	*budget = budget.saturating_sub(bytes.len() as u64);
	serde_json::from_slice(&bytes)
		.map(Some)
		.map_err(|_| "malformed")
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
