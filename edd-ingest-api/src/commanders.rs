//! The commanders of this installation, and which of them a request is about.
//!
//! A route that reads one commander's data belongs to a router that has only that
//! commander's [`App`]. [`routes`] picks the router, so a route can't ignore the
//! choice. A rule for who may read which commander belongs in this module.
use crate::{
	App, Credential, Credentials,
	companion::Companion,
	dashboard::Dashboard,
	failure::{Failure, FailureKind, fail},
	footfall,
	pairing::Pairing,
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
use std::{
	borrow::Cow,
	sync::{Arc, PoisonError, RwLock},
};
use tower::ServiceExt;

/// The commander that a response describes.
pub(crate) const HEADER: HeaderName = HeaderName::from_static("x-eddington-commander");
/// The query parameter that names a commander, on every private route.
const PARAMETER: &str = "commander";

#[derive(Clone)]
pub(crate) struct Commanders {
	/// It only grows, so a place in it stays valid.
	list: Arc<RwLock<Vec<Arc<Entry>>>>,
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
	/// The collector that its journal comes from.
	pub(crate) collector: String,
	/// What an upload of a paired collector is sent on with. Nobody else knows it.
	pub(crate) paired: Option<HeaderValue>,
	/// `None` if its data could not be opened. The others still work.
	pub(crate) app: Option<App>,
	/// Its companion files. `None` without `app`.
	pub(crate) companion: Option<Companion>,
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
			collector: app.collector_id.to_string(),
			paired: None,
			app: Some(app),
			companion: None,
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
			list: Arc::new(RwLock::new(list.into_iter().map(Arc::new).collect())),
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

	/// The commanders so far.
	pub(crate) fn all(&self) -> Vec<Arc<Entry>> {
		let list = self.list.read().unwrap_or_else(PoisonError::into_inner);
		list.clone()
	}

	pub(crate) fn add(&self, entry: Entry) {
		let mut list = self.list.write().unwrap_or_else(PoisonError::into_inner);
		list.push(Arc::new(entry));
	}

	/// The place in the list of the commander with this ID, or of the only one.
	fn find(&self, id: Option<&str>) -> Result<usize, Failure> {
		let list = self.all();
		match id {
			Some(id) => list
				.iter()
				.position(|entry| entry.id.as_str() == id)
				.ok_or_else(|| fail(FailureKind::NotFound, "unknown_commander")),
			None if list.len() == 1 => Ok(0),
			None => Err(fail(FailureKind::Invalid, "commander_required")),
		}
	}

	/// The commander with this ID, or the only one.
	pub(crate) fn choose(&self, id: Option<&str>) -> Result<Arc<Entry>, Failure> {
		let index = self.find(id)?;
		Ok(self.all().swap_remove(index))
	}

	/// One commander that can't be read doesn't make the others unavailable.
	pub(crate) async fn ready(&self) -> Result<Value, Failure> {
		let mut refused = None;
		for entry in self.all() {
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
		.all()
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

type Build = dyn Fn(&Entry, App) -> Router + Send + Sync;

/// The routers of the commanders, for one audience.
#[derive(Clone)]
struct Routes {
	commanders: Commanders,
	build: Arc<Build>,
	/// In the order of the commanders. Each is built once, because it limits uploads.
	routers: Arc<RwLock<Vec<Router>>>,
}

impl Routes {
	fn new(
		commanders: Commanders,
		build: impl Fn(&Entry, App) -> Router + Send + Sync + 'static,
	) -> Self {
		Self {
			commanders,
			build: Arc::new(build),
			routers: Arc::default(),
		}
	}

	fn router(&self, index: usize) -> Router {
		let built = self.routers.read().unwrap_or_else(PoisonError::into_inner);
		if let Some(router) = built.get(index) {
			return router.clone();
		}
		drop(built);
		let mut built = self.routers.write().unwrap_or_else(PoisonError::into_inner);
		for entry in self.commanders.all().iter().skip(built.len()) {
			built.push(match &entry.app {
				Some(app) => (self.build)(entry, app.clone()),
				None => Router::new().fallback(|| async {
					HttpError::from(fail(FailureKind::Unavailable, "commander_unavailable"))
				}),
			});
		}
		built[index].clone()
	}

	async fn serve(&self, index: usize, mut request: Request) -> Response {
		let entry = &self.commanders.all()[index];
		request.extensions_mut().insert(entry.voice.clone());
		let mut response = serve(self.router(index), request).await;
		name(&mut response, &entry.id);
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

	/// The commander that this credential belongs to.
	fn owner(
		&self,
		own: impl Fn(&Credentials) -> Option<Credential>,
		headers: &HeaderMap,
	) -> Option<usize> {
		let list = self.commanders.all();
		let owns =
			|entry: &Arc<Entry>| own(&entry.credentials).is_some_and(|own| own.authorizes(headers));
		list.iter().position(owns)
	}

	/// Serves a collector whose token file belongs to one commander, or a paired one,
	/// which has to name one of its commanders.
	async fn collect(&self, pairing: Option<&Pairing>, mut request: Request) -> Response {
		if let Some(index) = self.owner(|own| Some(own.collector), request.headers()) {
			return self.serve(index, request).await;
		}
		let Some(pairing) = pairing else {
			let is_pairing = request.uri().path() == "/v1/collector/pair";
			return if is_pairing {
				HttpError::from(fail(FailureKind::NotFound, "accounts_off")).into_response()
			} else {
				unauthorized().into_response()
			};
		};
		let collector = match pairing.collector(request.headers()).await {
			Ok(collector) => collector,
			Err(refused) => return refused.into_response(),
		};
		if request.uri().path() == "/v1/collector/commanders" {
			return pairing.report(collector, request).await;
		}
		let id = take_choice(request.uri_mut()).and_then(|id| {
			let id = id.ok_or_else(|| fail(FailureKind::Invalid, "commander_required"))?;
			if collector.reports(&id) {
				Ok(id)
			} else {
				Err(fail(FailureKind::Forbidden, "commander_not_linked"))
			}
		});
		let id = match id {
			Ok(id) => id,
			Err(failure) => return HttpError::from(failure).into_response(),
		};
		if let Err(refused) = pairing.reopen(&id).await {
			return refused.into_response();
		}
		let chosen = self.commanders.find(Some(&id)).and_then(|index| {
			let paired = self.commanders.all()[index].paired.clone();
			let paired =
				paired.ok_or_else(|| fail(FailureKind::Unavailable, "commander_unavailable"))?;
			Ok((index, paired))
		});
		match chosen {
			Ok((index, paired)) => {
				request.headers_mut().insert(header::AUTHORIZATION, paired);
				self.serve(index, request).await
			}
			Err(failure) => HttpError::from(failure).into_response(),
		}
	}
}

/// Every route that reads or changes one commander's data.
pub(crate) fn routes(
	commanders: &Commanders,
	dashboard: &Dashboard,
	pairing: Option<Pairing>,
) -> Router {
	let api = Routes::new(commanders.clone(), |entry, app| {
		let companion = entry.companion.as_ref();
		private_router(app).merge(companion.map_or_else(Router::new, |own| own.routes.clone()))
	});
	let reader = dashboard.reader;
	let signed_in = Routes::new(commanders.with_reader(reader), move |entry, app| {
		let companion = entry.companion.as_ref();
		Dashboard::private_router(reader, app)
			.merge(companion.map_or_else(Router::new, |own| own.dashboard(reader)))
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
			api.collect(pairing.as_ref(), request).await
		} else if path.starts_with("/internal/") {
			match api.owner(|own| own.interest, request.headers()) {
				Some(index) => api.serve(index, request).await,
				None => unauthorized().into_response(),
			}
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
