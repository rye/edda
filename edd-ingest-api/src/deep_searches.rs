//! Background searches and results for individual administrator accounts.
//!
//! One search runs at a time, on a connection of its own. As long as it works, it reads
//! one snapshot, so all of its results are from the same moment, whatever is written
//! meanwhile. A search that waits, or that was stopped, holds nothing in the database. It
//! can go on for a few minutes, but only while the data are still the same. Otherwise it
//! runs again from the start, as a new search with the data of that time.
//!
//! What was asked and found is kept in private files, and belongs to the account that
//! asked. Application logs omit the search and its results.
use crate::{
	Credential,
	commanders::Commanders,
	dashboard::secured,
	database::GalaxyReader,
	failure::warn,
	galaxy::{self, Error, error},
	http_boundary,
};
use anyhow::{Context, Result, ensure};
use axum::{
	Extension, Json, Router,
	body::Bytes,
	extract::{DefaultBodyLimit, Path, Query, State, rejection::QueryRejection},
	http::StatusCode,
	response::{IntoResponse, Response},
	routing::{get, post},
};
use chrono::TimeDelta;
use edd_accounts::{Accounts, Operation, Resource, Session};
use edd_galaxy_search::{Obstacle, SearchKind, qualify::Candidate};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	path::{self, PathBuf},
	sync::{Arc, Mutex, PoisonError},
	time::Duration,
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

mod book;
mod files;
mod worker;

use book::{Book, MOST_BYTES, MOST_PER_ACCOUNT, MOST_WAITING, New, Refusal};

pub(crate) const PATH: &str = "/v1/dashboard/deep-searches";
/// Bytes of a request to this API, of the search in it, and of what the page adds.
const MOST_BODY: usize = 8192;
const MOST_REQUEST: usize = 4096;
const MOST_VIEW: usize = 2048;

/// `[edd-ingest-api.deep_searches]`. Without the table there are none.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
	/// Where the searches and their results are kept. Nothing else may use it.
	directory: PathBuf,
	/// How long one search may work.
	#[serde(default = "minutes")]
	minutes: u64,
	/// How long a search is kept after its end.
	#[serde(default = "keep_days")]
	keep_days: u32,
}

fn minutes() -> u64 {
	10
}

fn keep_days() -> u32 {
	7
}

impl Settings {
	pub(crate) fn rebased(mut self, directory: &path::Path) -> Self {
		self.directory = directory.join(&self.directory);
		self
	}

	/// Refuses a directory inside one that is backed up: a backup takes a whole `data_dir`
	/// and refuses what it doesn't know.
	pub(crate) fn validate<'a>(
		&self,
		data: impl IntoIterator<Item = &'a path::Path>,
	) -> Result<Limits> {
		ensure!(
			(1..=60).contains(&self.minutes) && (1..=90).contains(&self.keep_days),
			"deep_searches allows minutes 1–60 and keep_days 1–90"
		);
		let own = store_path(&self.directory)?;
		for data in data {
			let data = store_path(data)?;
			ensure!(
				!own.starts_with(&data) && !data.starts_with(&own),
				"the directory of deep_searches needs to be apart from every data_dir and commanders_dir"
			);
		}
		Ok(Limits {
			work: Duration::from_secs(self.minutes * 60),
			keep: TimeDelta::days(self.keep_days.into()),
			..Limits::USUAL
		})
	}
}

/// Resolve aliases in the existing part of a path before creating any directories.
fn store_path(directory: &path::Path) -> Result<PathBuf> {
	let absolute = path::absolute(directory)?;
	for parent in absolute.ancestors() {
		match parent.canonicalize() {
			Ok(base) => {
				let tail = absolute.strip_prefix(parent)?;
				ensure!(
					!tail.components().any(|c| c == path::Component::ParentDir),
					"cannot resolve a parent of a missing directory"
				);
				return Ok(base.join(tail));
			}
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
			Err(e) => return Err(e.into()),
		}
	}
	anyhow::bail!("cannot locate the directory for deep searches")
}

/// What bounds the searches, beside the sizes in [`book`].
#[derive(Clone, Copy)]
pub(crate) struct Limits {
	/// All that one search may work, its pauses not counted.
	work: Duration,
	/// How long a search is kept after its end.
	keep: TimeDelta,
	/// How long after its end a search can go on.
	pause: Duration,
	/// How long a part of a search takes. It gets longer, up to the most, while a shell
	/// needs more.
	part: Duration,
	most_part: Duration,
	/// How long a search waits for a moment when nobody else searches.
	quiet: Duration,
}

impl Limits {
	const USUAL: Self = Self {
		work: Duration::from_secs(600),
		keep: TimeDelta::days(7),
		pause: Duration::from_secs(600),
		part: Duration::from_secs(10),
		most_part: Duration::from_secs(60),
		quiet: Duration::from_secs(30),
	};
}

/// What the searches need of the rest of the API.
pub(crate) struct Sources {
	pub(crate) accounts: Accounts,
	pub(crate) commanders: Commanders,
	/// Where other searches read. A new search is checked there, as one of them.
	pub(crate) foreground: GalaxyReader,
	/// Only for the searches in the background.
	pub(crate) reader: GalaxyReader,
}

#[derive(Clone)]
pub(crate) struct DeepSearches(Arc<Shared>);

struct Shared {
	sources: Sources,
	limits: Limits,
	book: Mutex<Book>,
	/// Tells the worker that a search waits.
	added: Notify,
}

impl DeepSearches {
	/// Goes on with the searches that waited when the API ended, until the shutdown.
	pub(crate) fn start(
		settings: &Settings,
		limits: Limits,
		sources: Sources,
		shutdown: watch::Receiver<bool>,
	) -> Result<Self> {
		let book = Book::open(settings.directory.clone(), limits)
			.context("[edd-ingest-api.deep_searches]")?;
		let deep = Self(Arc::new(Shared {
			sources,
			limits,
			book: Mutex::new(book),
			added: Notify::new(),
		}));
		tokio::spawn(worker::run(deep.clone(), shutdown));
		Ok(deep)
	}

	/// Uses the book on a thread that may wait for files. It also ends what it began if
	/// nobody waits for the answer anymore.
	async fn with<T: Send + 'static>(
		&self,
		work: impl FnOnce(&mut Book) -> T + Send + 'static,
	) -> Result<T, Refusal> {
		let shared = Arc::clone(&self.0);
		let work = tokio::task::spawn_blocking(move || {
			work(&mut shared.book.lock().unwrap_or_else(PoisonError::into_inner))
		});
		work.await.map_err(|stopped| {
			warn("the list of deep searches could not be used", stopped);
			Refusal::Unavailable
		})
	}

	/// Checks a search as if it ran now, and puts it in the queue.
	async fn submit(
		&self,
		account: Uuid,
		commander: Option<&str>,
		asked: Submission,
	) -> Result<(Value, bool), Error> {
		let request = asked.request.to_string();
		let view = &asked.view;
		if request.len() > MOST_REQUEST
			|| !(view.is_null() || view.is_object())
			|| view.to_string().len() > MOST_VIEW
		{
			return Err(error(StatusCode::BAD_REQUEST, "invalid_deep_search"));
		}
		let kind = asked.kind.parse::<SearchKind>();
		let kind = kind.map_err(|_unknown| error(StatusCode::NOT_FOUND, "no_such_search"))?;
		if let Some(obstacle) = galaxy::obstacle(kind, request.as_bytes())? {
			return Err(unsupported(obstacle));
		}
		self.with(move |book| book.has_room(account)).await??;
		let sources = &self.0.sources;
		let entry = sources.commanders.choose(commander);
		if commander.is_some() {
			entry.as_ref().map_err(|refused| *refused)?;
		}
		let app = match &entry {
			Ok(entry) => entry.app(),
			Err(refused) => Err(*refused),
		};
		let (center, center_context) =
			galaxy::check(Some(&sources.foreground), app, kind, request.as_bytes()).await?;
		let mut request = asked.request;
		if let Some(fields) = request.as_object_mut() {
			fields.remove("near_system");
			fields.insert("center".into(), json!(center));
		}
		// The place is known now, and stays the same also if the commander moves.
		let request = Candidate::read(kind, request.to_string().as_bytes())
			.map_err(|_reason| error(StatusCode::BAD_REQUEST, "invalid_deep_search"))?
			.request();
		let new = New {
			account,
			commander: entry.ok().map(|entry| entry.id.as_str().to_owned()),
			kind,
			request,
			center_context,
			view: asked.view,
		};
		self.queue(account, move |book| book.add(new)).await
	}

	/// Adds a search, and answers what became of it and whether it is new.
	async fn queue(
		&self,
		account: Uuid,
		add: impl FnOnce(&mut Book) -> Result<(String, bool), Refusal> + Send + 'static,
	) -> Result<(Value, bool), Error> {
		let added = self.with(move |book| {
			let (id, is_new) = add(book)?;
			Ok::<_, Refusal>((book.summary(account, &id)?, is_new))
		});
		let added = added.await??;
		self.0.added.notify_one();
		Ok(added)
	}

	async fn act(
		&self,
		account: Uuid,
		id: String,
		action: impl FnOnce(&mut Book, &str) -> Result<(), Refusal> + Send + 'static,
	) -> Result<Value, Error> {
		let done = self.with(move |book| {
			action(book, &id)?;
			book.summary(account, &id)
		});
		let done = done.await??;
		self.0.added.notify_one();
		Ok(done)
	}
}

impl From<Refusal> for Error {
	fn from(refusal: Refusal) -> Self {
		let (status, code) = match refusal {
			Refusal::NotFound => (StatusCode::NOT_FOUND, "deep_search_not_found"),
			Refusal::QueueFull => (StatusCode::TOO_MANY_REQUESTS, "deep_search_queue_full"),
			Refusal::StorageFull => (StatusCode::CONFLICT, "deep_search_storage_full"),
			Refusal::CannotResume => (StatusCode::CONFLICT, "deep_search_cannot_resume"),
			Refusal::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "deep_searches_unavailable"),
		};
		error(status, code)
	}
}

fn unsupported(obstacle: Obstacle) -> Error {
	let answer = json!({"error": "deep_search_unsupported", "reason": obstacle});
	(StatusCode::BAD_REQUEST, Json(answer))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
	/// A [`SearchKind`]. Another name is answered as in the route below.
	kind: String,
	/// As for `/v1/dashboard/search/galaxy/{kind}`.
	request: Value,
	/// Whatever the page needs to show the search again.
	#[serde(default)]
	view: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
	commander: Option<String>,
}

#[derive(Clone)]
struct Routes(Option<DeepSearches>);

type Signed = Option<Extension<Session>>;

impl Routes {
	/// The searches and the account that asks for them. The dashboard has checked the
	/// session already. Without accounts nobody knows who asks, so nobody may.
	fn of(&self, session: Signed, operation: Operation) -> Result<(&DeepSearches, Uuid), Error> {
		let Some(deep) = &self.0 else {
			return Err(error(StatusCode::NOT_FOUND, "deep_searches_disabled"));
		};
		let Some(Extension(session)) = session else {
			return Err(error(StatusCode::FORBIDDEN, "owner_unverified"));
		};
		if !session.can(operation, Resource::DeepSearches) {
			return Err(error(StatusCode::FORBIDDEN, "admin_required"));
		}
		Ok((deep, session.account()))
	}
}

/// The routes for administrators. Reads have places of their own, so that a page that
/// follows a search never keeps anybody from stopping it.
pub(crate) fn router(reader: Credential, deep: Option<DeepSearches>) -> Router {
	let one = format!("{PATH}/{{id}}");
	let reads = Router::new().route(PATH, get(list)).route(&one, get(read));
	let changes = Router::new()
		.route(PATH, post(submit))
		.route(&one, axum::routing::delete(delete))
		.route(&format!("{one}/stop"), post(stop))
		.route(&format!("{one}/resume"), post(resume))
		.route(&format!("{one}/rerun"), post(rerun))
		.layer(DefaultBodyLimit::max(MOST_BODY));
	http_boundary::protect_with_body_limit(reads, reader, 0)
		.merge(http_boundary::protect_with_body_limit(
			changes, reader, MOST_BODY,
		))
		.with_state(Routes(deep))
}

fn respond(answer: Result<impl IntoResponse, Error>) -> Response {
	match answer {
		Ok(answer) => secured(answer),
		Err(refused) => secured(refused),
	}
}

async fn list(State(routes): State<Routes>, session: Signed) -> Response {
	if routes.0.is_none() {
		return secured(Json(json!({"status": "disabled", "searches": []})));
	}
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Read)?;
			let searches = deep.with(move |book| book.list(account)).await?;
			Ok(Json(json!({
				"status": "available",
				"searches": searches,
				"limits": {
					"at_once": 1,
					"queue": MOST_WAITING,
					"searches": MOST_PER_ACCOUNT,
					"result_bytes": MOST_BYTES,
					"work_seconds": deep.0.limits.work.as_secs(),
					"resume_seconds": deep.0.limits.pause.as_secs(),
					"keep_days": deep.0.limits.keep.num_days(),
				},
			})))
		}
		.await,
	)
}

async fn read(State(routes): State<Routes>, session: Signed, Path(id): Path<String>) -> Response {
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Read)?;
			let found = deep.with(move |book| book.read(account, &id)).await??;
			Ok(Json(found))
		}
		.await,
	)
}

async fn submit(
	State(routes): State<Routes>,
	session: Signed,
	choice: Result<Query<Choice>, QueryRejection>,
	body: Bytes,
) -> Response {
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Change)?;
			let invalid = || error(StatusCode::BAD_REQUEST, "invalid_deep_search");
			let Query(choice) = choice.map_err(|_rejected| invalid())?;
			let asked = serde_json::from_slice(&body).map_err(|_invalid| invalid())?;
			deep.submit(account, choice.commander.as_deref(), asked)
				.await
				.map(queued)
		}
		.await,
	)
}

async fn rerun(State(routes): State<Routes>, session: Signed, Path(id): Path<String>) -> Response {
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Change)?;
			deep.queue(account, move |book| book.rerun(account, &id))
				.await
				.map(queued)
		}
		.await,
	)
}

fn queued((mut search, is_new): (Value, bool)) -> (StatusCode, Json<Value>) {
	search["is_new"] = is_new.into();
	let status = if is_new {
		StatusCode::ACCEPTED
	} else {
		StatusCode::OK
	};
	(status, Json(search))
}

async fn stop(State(routes): State<Routes>, session: Signed, Path(id): Path<String>) -> Response {
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Change)?;
			deep.act(account, id, move |book, id| book.stop(account, id))
				.await
				.map(Json)
		}
		.await,
	)
}

async fn resume(State(routes): State<Routes>, session: Signed, Path(id): Path<String>) -> Response {
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Change)?;
			deep.act(account, id, move |book, id| book.resume(account, id))
				.await
				.map(Json)
		}
		.await,
	)
}

async fn delete(State(routes): State<Routes>, session: Signed, Path(id): Path<String>) -> Response {
	respond(
		async {
			let (deep, account) = routes.of(session, Operation::Change)?;
			deep.with(move |book| book.delete(account, &id)).await??;
			Ok(StatusCode::NO_CONTENT)
		}
		.await,
	)
}

#[cfg(test)]
mod tests;
