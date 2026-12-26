//! The commanders of this installation, and which of them a request is about.
//!
//! A route that reads one commander's data belongs to a router that has only that
//! commander's [`App`]. [`routes`] picks the router, so a route can't ignore the
//! choice. A rule for who may read which commander belongs in this module.
use crate::{
	App, Credential, Credentials,
	dashboard::Dashboard,
	failure::{Failure, FailureKind, fail},
	footfall,
	routes::{HttpError, private_router},
	store_reads,
};
use axum::{
	Json, Router,
	extract::{Request, State},
	http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header},
	response::{IntoResponse, Response},
};
use edd_domain::CommanderId;
use serde_json::{Value, json};
use std::{borrow::Cow, sync::Arc};
use tower::ServiceExt;

/// The commander that a response describes.
pub(crate) const HEADER: HeaderName = HeaderName::from_static("x-eddington-commander");
/// The query parameter that names a commander, on every private route.
const PARAMETER: &str = "commander";

#[derive(Clone)]
pub(crate) struct Commanders {
	list: Arc<[Entry]>,
	/// Reads every commander.
	pub(crate) reader: Credential,
	/// Limits work that reads no commander's data.
	pub(crate) read_slots: Arc<tokio::sync::Semaphore>,
}

#[derive(Clone)]
pub(crate) struct Entry {
	pub(crate) id: CommanderId,
	/// What people call this commander.
	pub(crate) name: String,
	pub(crate) credentials: Credentials,
	/// `None` if its data could not be opened. The others still work.
	pub(crate) app: Option<App>,
	/// Its companion file routes.
	pub(crate) files: Router,
	/// What only its announcement streams follow.
	pub(crate) voice: footfall::Sources,
}

#[cfg(test)]
impl From<App> for Entry {
	fn from(app: App) -> Self {
		Self {
			id: app.commander_id.clone(),
			name: app.commander_id.as_str().to_owned(),
			credentials: app.credentials.clone(),
			app: Some(app),
			files: Router::new(),
			voice: footfall::Sources::new(None),
		}
	}
}

#[cfg(test)]
impl From<App> for Commanders {
	fn from(app: App) -> Self {
		Self::new(app.credentials.reader, vec![app.into()])
	}
}

impl From<&Self> for Commanders {
	fn from(commanders: &Self) -> Self {
		commanders.clone()
	}
}

impl Commanders {
	pub(crate) fn new(reader: Credential, list: Vec<Entry>) -> Self {
		Self {
			list: list.into(),
			reader,
			read_slots: store_reads::slots(),
		}
	}

	/// The same commanders, for routes that ask for another credential.
	pub(crate) fn with_reader(&self, reader: Credential) -> Self {
		Self {
			reader,
			..self.clone()
		}
	}

	/// The place in the list of the commander with this ID, or of the only one.
	fn find(&self, id: Option<&str>) -> Result<usize, Failure> {
		match id {
			Some(id) => self
				.list
				.iter()
				.position(|entry| entry.id.as_str() == id)
				.ok_or_else(|| fail(FailureKind::NotFound, "unknown_commander")),
			None if self.list.len() == 1 => Ok(0),
			None => Err(fail(FailureKind::Invalid, "commander_required")),
		}
	}

	/// The commander with this ID, or the only one.
	pub(crate) fn choose(&self, id: Option<&str>) -> Result<&Entry, Failure> {
		Ok(&self.list[self.find(id)?])
	}

	/// One commander that can't be read doesn't make the others unavailable.
	pub(crate) async fn ready(&self) -> Result<Value, Failure> {
		let mut refused = None;
		for entry in &*self.list {
			let ready = match entry.app() {
				Ok(app) => app.ready().await,
				Err(failure) => Err(failure),
			};
			match ready {
				Ok(ready) => return Ok(ready),
				Err(failure) => {
					refused.get_or_insert(failure);
				}
			}
		}
		Err(refused.unwrap_or_else(|| fail(FailureKind::Unavailable, "commander_unavailable")))
	}
}

impl Entry {
	pub(crate) fn app(&self) -> Result<&App, Failure> {
		self.app
			.as_ref()
			.ok_or_else(|| fail(FailureKind::Unavailable, "commander_unavailable"))
	}
}

/// `GET /v1/commanders`, and the same for the dashboard.
pub(crate) async fn list(
	State(commanders): State<Commanders>,
	headers: HeaderMap,
) -> Result<impl IntoResponse, HttpError> {
	if !commanders.reader.authorizes(&headers) {
		return Err(unauthorized());
	}
	let commanders: Vec<_> = commanders
		.list
		.iter()
		.map(
			|entry| json!({"id": entry.id, "name": entry.name, "is_available": entry.app.is_some()}),
		)
		.collect();
	Ok((
		[(header::CACHE_CONTROL, "no-store")],
		Json(json!({"commanders": commanders})),
	))
}

fn unauthorized() -> HttpError {
	(
		StatusCode::UNAUTHORIZED,
		Json(json!({"error": "unauthorized"})),
	)
}

/// Marks a response as being about this commander.
pub(crate) fn name(response: &mut Response, commander: &CommanderId) {
	let id = HeaderValue::from_str(commander.as_str()).expect("an ID is plain ASCII");
	response.headers_mut().insert(HEADER, id);
}

/// Removes the commander from the query, so that a route sees only its own
/// parameters.
fn take_choice(uri: &mut Uri) -> Result<Option<String>, Failure> {
	let Some(query) = uri.query() else {
		return Ok(None);
	};
	let decode = |text| percent_encoding::percent_decode_str(text).decode_utf8();
	let mut id = None;
	let mut rest = Vec::new();
	for part in query.split('&') {
		let (key, value) = part.split_once('=').unwrap_or((part, ""));
		if !decode(key).is_ok_and(|key| key == PARAMETER) {
			rest.push(part);
			continue;
		}
		let value = decode(value).ok().map(Cow::into_owned);
		if value.is_none() || id.is_some() {
			return Err(fail(FailureKind::Invalid, "invalid_commander"));
		}
		id = value;
	}
	if id.is_some() {
		let rest = rest.join("&");
		let separator = if rest.is_empty() { "" } else { "?" };
		let mut parts = uri.clone().into_parts();
		parts.path_and_query = Some(
			format!("{}{separator}{rest}", uri.path())
				.parse()
				.expect("a shorter query is still valid"),
		);
		*uri = Uri::from_parts(parts).expect("only the query changed");
	}
	Ok(id)
}

/// The routers of the commanders, for one audience.
#[derive(Clone)]
struct Routes {
	commanders: Commanders,
	/// In the order of the commanders.
	routers: Arc<[Router]>,
}

impl Routes {
	fn new(commanders: Commanders, router: impl Fn(&Entry, App) -> Router) -> Self {
		let router = |entry: &Entry| match &entry.app {
			Some(app) => router(entry, app.clone()),
			None => Router::new().fallback(|| async {
				HttpError::from(fail(FailureKind::Unavailable, "commander_unavailable"))
			}),
		};
		Self {
			routers: commanders.list.iter().map(router).collect(),
			commanders,
		}
	}

	async fn serve(&self, index: usize, mut request: Request) -> Response {
		let voice = self.commanders.list[index].voice.clone();
		request.extensions_mut().insert(voice);
		let mut response = serve(self.routers[index].clone(), request).await;
		name(&mut response, &self.commanders.list[index].id);
		response
	}

	/// Serves someone who may read every commander.
	async fn read(&self, mut request: Request) -> Response {
		// Nobody else learns which commanders exist.
		if !self.commanders.reader.authorizes(request.headers()) {
			return unauthorized().into_response();
		}
		let chosen =
			take_choice(request.uri_mut()).and_then(|id| self.commanders.find(id.as_deref()));
		match chosen {
			Ok(index) => self.serve(index, request).await,
			Err(failure) => HttpError::from(failure).into_response(),
		}
	}

	/// Serves someone whose credential belongs to one commander.
	async fn serve_owner(
		&self,
		owns: impl Fn(&Credentials, &HeaderMap) -> bool,
		request: Request,
	) -> Response {
		let headers = request.headers();
		let mut entries = self.commanders.list.iter();
		match entries.position(|entry| owns(&entry.credentials, headers)) {
			Some(index) => self.serve(index, request).await,
			None => unauthorized().into_response(),
		}
	}
}

/// Every route that reads or changes one commander's data.
pub(crate) fn routes(commanders: &Commanders, dashboard: &Dashboard) -> Router {
	let api = Routes::new(commanders.clone(), |entry, app| {
		private_router(app).merge(entry.files.clone())
	});
	let signed_in = Routes::new(commanders.with_reader(dashboard.reader), |_, app| {
		dashboard.private_router(app)
	});
	let signed_in = dashboard.protect(
		Router::new().fallback(async move |request: Request| signed_in.read(request).await),
	);
	Router::new().fallback(async move |request: Request| {
		let path = request.uri().path();
		if path.starts_with("/v1/commander/") {
			api.read(request).await
		} else if path.starts_with("/v1/dashboard/") {
			serve(signed_in, request).await
		} else if path.starts_with("/v1/collector/") {
			let owns = |own: &Credentials, headers: &HeaderMap| own.collector.authorizes(headers);
			api.serve_owner(owns, request).await
		} else if path.starts_with("/internal/") {
			let owns = |own: &Credentials, headers: &HeaderMap| {
				own.interest
					.is_some_and(|interest| interest.authorizes(headers))
			};
			api.serve_owner(owns, request).await
		} else {
			StatusCode::NOT_FOUND.into_response()
		}
	})
}

async fn serve(router: Router, request: Request) -> Response {
	match router.oneshot(request).await {
		Ok(response) => response,
		Err(never) => match never {},
	}
}

#[cfg(test)]
mod tests;
