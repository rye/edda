use crate::{
	Settings,
	assets::{self, json, secured, typed},
	native::{EDDN_STATUS, Native},
	proxy::{Identity, Proxy, is_websocket, unavailable},
	sessions::{ApiAccounts, Need, Sessions},
};
use anyhow::{Context, Result, ensure};
use axum::{
	Router,
	body::Body,
	extract::{Request, State},
	http::{HeaderMap, HeaderValue, Method, StatusCode, header},
	response::Response,
};
use flate2::{Compression, write::GzEncoder};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::{
	io::Write as _,
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{sync::watch, time::timeout};

/// As in the API, which would otherwise wait for a slow body on one of its few connections.
const MAX_ACCOUNT_BODY: usize = 64 * 1024;
const ACCOUNT_BODY_TIMEOUT: Duration = Duration::from_secs(5);
/// Far more than the facts about any system take.
const MAX_SYSTEM_BODY: usize = 16 << 20;

struct App {
	upstream: Option<Url>,
	api_accounts: ApiAccounts,
	dashboard_dir: Option<PathBuf>,
	access: Access,
	native: Native,
	proxy: Proxy,
}

/// Who may use the dashboard routes. Cross-site requests are refused first.
enum Access {
	/// Everyone. The server, not the browser, identifies itself to the API.
	Open { token_file: Option<PathBuf> },
	/// Holders of the reader token. Without a token file, the feeds served
	/// here refuse everyone.
	Token { digest: Option<[u8; 32]> },
	/// Users with a session. The API keeps those, so it is asked first.
	Accounts(Sessions),
}

pub(crate) fn router(settings: Settings, shutdown: watch::Receiver<bool>) -> Result<Router> {
	let access = if settings.accounts {
		Access::Accounts(Sessions::default())
	} else if settings.trusted_devices {
		Access::Open {
			token_file: settings.reader_token_file,
		}
	} else {
		Access::Token {
			digest: settings
				.reader_token_file
				.map(|path| reader_token(&path).map(|token| Sha256::digest(token).into()))
				.transpose()?,
		}
	};
	let app = App {
		upstream: settings.upstream,
		api_accounts: ApiAccounts::default(),
		dashboard_dir: settings.dashboard_dir,
		access,
		native: Native::new(settings.database.as_ref())?,
		proxy: Proxy::new(shutdown)?,
	};
	Ok(Router::new().fallback(handle).with_state(Arc::new(app)))
}

fn reader_token(path: &Path) -> Result<String> {
	let token = edd_reader_client::read_token_file(path).context("invalid reader credential")?;
	let token = token.expose_secret();
	ensure!(
		token.len() >= 24 && token.bytes().all(|ch| ch.is_ascii_graphic()),
		"invalid reader credential"
	);
	Ok(token.to_owned())
}

impl Access {
	fn allows(&self, headers: &HeaderMap, native: bool) -> bool {
		match self {
			Self::Open { .. } | Self::Accounts(_) => true,
			// The API checks the token on the routes proxied to it.
			Self::Token { .. } if !native => headers.contains_key(header::AUTHORIZATION),
			Self::Token { digest } => {
				let Some(digest) = digest else {
					return false;
				};
				only(headers, header::AUTHORIZATION)
					.and_then(|value| value.strip_prefix("Bearer "))
					.is_some_and(|token| Sha256::digest(token).as_slice().ct_eq(digest).into())
			}
		}
	}

	/// Reads the token for each request, so a replaced one needs no restart.
	/// An API that trusts its devices needs none. With accounts, the API has to
	/// see the browser's own cookie and origin.
	async fn identity(&self, headers: &HeaderMap) -> Option<Identity> {
		let authorization = match self {
			Self::Accounts(_) => return None,
			Self::Token { .. } => headers.get(header::AUTHORIZATION).cloned(),
			Self::Open { token_file: None } => None,
			Self::Open {
				token_file: Some(path),
			} => {
				let path = path.clone();
				tokio::task::spawn_blocking(move || reader_token(&path))
					.await
					.ok()
					.and_then(Result::ok)
					.and_then(|token| HeaderValue::try_from(format!("Bearer {token}")).ok())
					.map(|mut value| {
						value.set_sensitive(true);
						value
					})
			}
		};
		Some(Identity { authorization })
	}
}

/// A header that was sent exactly once, as text.
fn only(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
	let mut values = headers.get_all(name).iter();
	let value = values.next()?.to_str().ok()?;
	values.next().is_none().then_some(value)
}

fn origin_refused(headers: &HeaderMap, required: bool) -> bool {
	let cross_site = headers.get_all("sec-fetch-site").iter().any(|value| {
		value
			.as_bytes()
			.split(|ch| *ch == b',')
			.any(|site| site.trim_ascii() == b"cross-site")
	});
	let matches = || {
		let host = only(headers, header::HOST)?;
		let origin = only(headers, header::ORIGIN)?;
		let origin = origin
			.strip_prefix("https://")
			.or_else(|| origin.strip_prefix("http://"))?;
		Some(origin == host)
	};
	cross_site || ((required || headers.contains_key(header::ORIGIN)) && matches() != Some(true))
}

/// Section names are lowercase words joined by single hyphens. The client
/// names unknown sections, so any well-formed one gets the page.
fn is_section(path: &str) -> bool {
	path.strip_prefix("/backend/").is_some_and(|section| {
		section.starts_with(|ch: char| ch.is_ascii_lowercase())
			&& section.split('-').all(|word| {
				!word.is_empty()
					&& word
						.bytes()
						.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
			})
	})
}

/// Pages about one place, by its address or ID.
fn is_place(path: &str) -> bool {
	path.strip_prefix("/system/")
		.or_else(|| path.strip_prefix("/station/"))
		.is_some_and(|id| (1..=20).contains(&id.len()) && id.bytes().all(|ch| ch.is_ascii_digit()))
}

fn redirect(path: &str) -> Option<&str> {
	Some(match path {
		"/next" | "/next/" => "/",
		"/next/galaxy" => "/galaxy",
		"/next/backfill" | "/backfill" => "/backend/backfill",
		"/events" => "/backend/events",
		"/ingest" => "/backend/ingest",
		"/storage" => "/backend/storage",
		"/backend/" => "/backend",
		_ => return path.strip_suffix('/').filter(|path| is_section(path)),
	})
}

/// The pages and their assets, which need no credential.
async fn shell(
	app: &App,
	path: &str,
	query: Option<&str>,
	headers: &HeaderMap,
) -> Option<Response> {
	const SCRIPT: &str = "text/javascript; charset=utf-8";
	if let Some(file) = assets::bundled(path, headers) {
		return Some(file);
	}
	Some(match path {
		"/manifest.webmanifest" => {
			assets::daily(typed("application/manifest+json", assets::MANIFEST))
		}
		"/sw.js" => typed(SCRIPT, assets::SERVICE_WORKER),
		"/next/legacy-bridge.js" => typed(SCRIPT, assets::LEGACY_BRIDGE),
		_ if path.starts_with("/next/audio/") => {
			assets::daily(typed("audio/mpeg", assets::map_sound(path)?))
		}
		"/dashboard/session" => {
			let trusted = matches!(app.access, Access::Open { .. });
			let accounts = matches!(app.access, Access::Accounts(_));
			json(
				StatusCode::OK,
				format!(r#"{{"trusted_devices":{trusted},"accounts":{accounts}}}"#),
			)
		}
		"/" | "/galaxy" | "/explorer" | "/search" | "/bookmarks" | "/commander" | "/backend"
		| "/account" | "/enroll" | "/confirm" | "/pair" => assets::page(),
		_ if is_section(path) || is_place(path) => assets::page(),
		_ if path == "/dashboard" || path.starts_with("/dashboard/") => {
			assets::legacy(app.dashboard_dir.as_deref(), path).await
		}
		_ => {
			let mut target = redirect(path)?.to_owned();
			if let Some(query) = query {
				target.push('?');
				target.push_str(query);
			}
			let mut response = secured(StatusCode::FOUND, Body::empty());
			response
				.headers_mut()
				.insert(header::LOCATION, target.parse().ok()?);
			response
		}
	})
}

async fn handle(State(app): State<Arc<App>>, request: Request) -> Response {
	let path = request.uri().path();
	let method = request.method();
	let headers = request.headers();
	let read = method == Method::GET || method == Method::HEAD;
	if read && let Some(response) = shell(&app, path, request.uri().query(), headers).await {
		return response;
	}
	if !(path.starts_with("/v1/") || path == "/health" || path.starts_with("/health/")) {
		return secured(StatusCode::NOT_FOUND, Body::empty());
	}
	// The access rules below must see the path that the API will see, so refuse
	// dot segments and anything else that a URL would rewrite.
	let mut url = app
		.upstream
		.clone()
		.unwrap_or_else(|| Url::parse("http://localhost/").expect("a constant, valid URL"));
	url.set_path(path);
	if url.path() != path {
		return json(StatusCode::BAD_REQUEST, r#"{"error":"bad_request"}"#);
	}
	url.set_query(request.uri().query());

	let dashboard = path.starts_with("/v1/dashboard/")
		|| path == "/v1/galaxy/systems"
		|| path.starts_with("/v1/galaxy/system/");
	if dashboard {
		let trusted = matches!(app.access, Access::Open { .. });
		let upgrade = is_websocket(headers);
		// A search is a read, whatever its method.
		let changes = !read && !path.starts_with("/v1/dashboard/search/");
		if (trusted || upgrade || changes)
			&& origin_refused(headers, upgrade || (changes && trusted))
		{
			return json(
				StatusCode::FORBIDDEN,
				r#"{"error":"dashboard_origin_refused"}"#,
			);
		}
		let native = Native::serves(path);
		if native && !read {
			let mut response = secured(StatusCode::METHOD_NOT_ALLOWED, Body::empty());
			response
				.headers_mut()
				.insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
			return response;
		}
		if !app.access.allows(headers, native) {
			return secured(StatusCode::UNAUTHORIZED, Body::empty());
		}
		if let Access::Accounts(sessions) = &app.access {
			let Some(upstream) = &app.upstream else {
				return unavailable();
			};
			// The API decides about its own routes, and about the one answered here.
			let need = if path == EDDN_STATUS {
				Need::Maintenance
			} else {
				Need::SignedIn
			};
			if let Err(refused) = sessions.check(&app.proxy, upstream, headers, need).await {
				return refused;
			}
		} else if let Some(upstream) = &app.upstream
			&& app.api_accounts.exist(&app.proxy, upstream).await
		{
			return json(
				StatusCode::FORBIDDEN,
				r#"{"error":"dashboard_needs_accounts"}"#,
			);
		}
		if native {
			return app.native.respond(method, request.uri()).await;
		}
	}
	if app.upstream.is_none() {
		return unavailable();
	}
	if !read && path.starts_with("/v1/account/") {
		return change_account(&app, request, url).await;
	}
	let identity = if dashboard {
		app.access.identity(headers).await
	} else {
		None
	};
	let packs = method == Method::GET
		&& path.starts_with("/v1/galaxy/system/")
		&& assets::accepts(headers, "gzip");
	let response = app.proxy.forward(request, url, identity).await;
	if packs {
		packed(response).await
	} else {
		response
	}
}

/// Compresses the facts about one system, which can be 90 kB of JSON. They are public, and the
/// same for everybody. The size of a compressed answer can give away what is in it, so answers
/// about a commander or an account stay as they are.
async fn packed(response: Response) -> Response {
	let (mut parts, body) = response.into_parts();
	if parts.status != StatusCode::OK || parts.headers.contains_key(header::CONTENT_ENCODING) {
		return Response::from_parts(parts, body);
	}
	let Ok(body) = axum::body::to_bytes(body, MAX_SYSTEM_BODY).await else {
		return unavailable();
	};
	let mut coder = GzEncoder::new(Vec::new(), Compression::default());
	let Ok(body) = coder.write_all(&body).and_then(|()| coder.finish()) else {
		return unavailable();
	};
	parts.headers.remove(header::CONTENT_LENGTH);
	for (name, value) in [
		(header::CONTENT_ENCODING, "gzip"),
		(header::VARY, "accept-encoding"),
	] {
		parts.headers.insert(name, HeaderValue::from_static(value));
	}
	Response::from_parts(parts, body.into())
}

async fn change_account(app: &App, request: Request, url: Url) -> Response {
	let (parts, body) = request.into_parts();
	let body = axum::body::to_bytes(body, MAX_ACCOUNT_BODY);
	let Ok(Ok(body)) = timeout(ACCOUNT_BODY_TIMEOUT, body).await else {
		return json(StatusCode::BAD_REQUEST, r#"{"error":"invalid_request"}"#);
	};
	let request = Request::from_parts(parts, Body::from(body));
	let response = app.proxy.forward(request, url, None).await;
	if let Access::Accounts(sessions) = &app.access {
		sessions.forget();
	}
	response
}
