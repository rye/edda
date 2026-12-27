//! Galaxy searches for people without an account.
//!
//! These routes exist only if the operator switched them on. They run a request only if
//! the operator approved exactly this question near this place, and measurements that
//! still apply prove that it is quick. Nothing here can reach a commander: this module
//! gets neither their data nor a credential, and ignores what callers say they are.
use crate::{
	Credential,
	dashboard::secured,
	database::GalaxyReader,
	galaxy::{self, DEADLINE, query_failure},
	http_boundary,
	search_metrics::SearchMetrics,
};
use anyhow::{Result, ensure};
use axum::{
	Json, Router,
	body::Body,
	extract::{Path, RawQuery, State},
	http::StatusCode,
	response::{IntoResponse, Response},
	routing::{get, post},
};
use edd_galaxy_search::{
	DEFAULT_TIME, Refused,
	measure::{self, Origin},
	qualify::{Candidate, Environment, Reason},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	path::{self, PathBuf},
	sync::{Arc, PoisonError, RwLock},
	time::{Duration, Instant},
};
use tokio::sync::{Semaphore, watch};

mod policy;

use policy::Policy;

/// Among the reports about the installation, which only administrators read.
const REPORT: &str = "/v1/dashboard/galaxy/public-search";
const LIST: &str = "/v1/public/search";
const MOST_BYTES: usize = 4096;
/// How long a body may take to arrive.
const BODY_TIME: Duration = Duration::from_secs(3);
/// Bodies that are read at once.
const READING: usize = 4;
/// Searches at once. The galaxy has two connections, so one is always left for people
/// with an account.
const SEARCHING: usize = 1;
/// Requests that a refusal names. The list has all of them.
const ALTERNATIVES: usize = 5;

/// How soon a changed file or database counts.
const REFRESH: Duration = Duration::from_secs(60);
const ENVIRONMENT_TIME: Duration = Duration::from_secs(10);
/// Nothing is admitted by what was read longer ago, should reading ever stop.
const STALE: Duration = Duration::from_secs(300);

/// The `[edd-ingest-api.public_search]` table.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
	/// Without it the policy can be reviewed, and admits nobody.
	#[serde(default)]
	enabled: bool,
	/// The operator's name for this hardware, as in the plan of the measurements.
	deployment: String,
	approvals: PathBuf,
	criteria: PathBuf,
	evidence: PathBuf,
}

impl Config {
	pub(crate) fn rebased(mut self, directory: &path::Path) -> Self {
		for file in [&mut self.approvals, &mut self.criteria, &mut self.evidence] {
			*file = directory.join(&*file);
		}
		self
	}

	pub(crate) fn validate(
		&self,
		has_accounts: bool,
		galaxy: crate::database::GalaxyConfig<'_>,
	) -> Result<()> {
		ensure!(
			!self.deployment.trim().is_empty(),
			"public_search needs the name of the deployment that was measured"
		);
		ensure!(
			galaxy.database.is_some(),
			"public_search needs galaxy_database"
		);
		ensure!(
			!self.enabled || !galaxy.allow_privileged_login,
			"public_search needs an audited galaxy reader. Remove galaxy_allow_privileged_login before enabling it."
		);
		// Without them a dashboard server may open everything to whoever reaches it.
		ensure!(
			has_accounts || !self.enabled,
			"public_search needs [edd-ingest-api.accounts], which keep everything else private"
		);
		Ok(())
	}
}

/// Why a request was not run. It never repeats anything from the request, and doesn't
/// say how the installation is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Refusal {
	/// There is no such search near a point.
	UnknownSearch,
	/// It can't be read, or makes no sense.
	InvalidRequest,
	/// It has no center, or a filter that asks a commander's journal.
	NeedsPrivateData,
	/// It names a system. Give its coordinates instead.
	PlaceNotResolved,
	/// The operator has not approved this question near this place.
	NotApproved,
	/// It is approved, but not known to be quick at the moment.
	NotProven,
	/// The policy itself can't be read at the moment.
	Unavailable,
}

impl From<Reason> for Refusal {
	fn from(reason: Reason) -> Self {
		match reason {
			Reason::UnknownSearch => Self::UnknownSearch,
			Reason::InvalidRequest => Self::InvalidRequest,
			Reason::NeedsPrivateData => Self::NeedsPrivateData,
			Reason::PlaceNotResolved => Self::PlaceNotResolved,
			_ => Self::NotProven,
		}
	}
}

impl Refusal {
	fn status(self) -> StatusCode {
		match self {
			Self::UnknownSearch => StatusCode::NOT_FOUND,
			Self::InvalidRequest | Self::NeedsPrivateData | Self::PlaceNotResolved => {
				StatusCode::BAD_REQUEST
			}
			Self::NotApproved | Self::NotProven => StatusCode::FORBIDDEN,
			Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
		}
	}
}

/// What was read last.
struct Current {
	/// The error is for the operator only.
	policy: Result<Policy, String>,
	environment: Option<Environment>,
	/// The approved requests that would have run then.
	offers: Vec<Value>,
	at: Instant,
}

impl Current {
	fn new(policy: Result<Policy>, environment: Option<Environment>) -> Self {
		let offers = match &policy {
			Ok(policy) => policy.offers(environment.as_ref(), chrono::Utc::now()),
			Err(_) => Vec::new(),
		};
		Self {
			policy: policy.map_err(|error| format!("{error:#}")),
			environment,
			offers,
			at: Instant::now(),
		}
	}
}

/// The policy, and the few places for requests under it.
#[derive(Clone)]
pub(crate) struct PublicSearch(Arc<Shared>);

struct Shared {
	config: Config,
	galaxy: Option<GalaxyReader>,
	metrics: SearchMetrics,
	current: RwLock<Option<Arc<Current>>>,
	reading: Semaphore,
	searching: Arc<Semaphore>,
}

impl PublicSearch {
	fn new(config: Config, galaxy: Option<GalaxyReader>, metrics: SearchMetrics) -> Self {
		Self(Arc::new(Shared {
			config,
			galaxy,
			metrics,
			current: RwLock::default(),
			reading: Semaphore::new(READING),
			searching: Arc::new(Semaphore::new(SEARCHING)),
		}))
	}

	/// Also keeps the policy current until the shutdown.
	pub(crate) fn start(
		config: Config,
		galaxy: Option<&GalaxyReader>,
		metrics: &SearchMetrics,
		shutdown: watch::Receiver<bool>,
	) -> Self {
		let public = Self::new(config, galaxy.cloned(), metrics.clone());
		tokio::spawn(public.clone().keep_current(shutdown));
		public
	}

	/// Reads the files and the state of the database again and again until the shutdown,
	/// so that withdrawing something needs no restart.
	async fn keep_current(self, mut shutdown: watch::Receiver<bool>) {
		let mut every = tokio::time::interval(REFRESH);
		every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
		let mut said = None;
		loop {
			tokio::select! {
				_ = shutdown.wait_for(|stop| *stop) => return,
				_ = every.tick() => {}
			}
			self.refresh().await;
			let Some(current) = self.current() else {
				continue;
			};
			let now = match &current.policy {
				Ok(_) => format!("status=\"ready\" offered={}", current.offers.len()),
				Err(problem) => format!("status=\"unusable\" problem={problem:?}"),
			};
			if said.as_ref() != Some(&now) {
				eprintln!(
					"public_search_policy enabled={} {now}",
					self.0.config.enabled
				);
				said = Some(now);
			}
		}
	}

	async fn refresh(&self) {
		let config = self.0.config.clone();
		let policy = tokio::task::spawn_blocking(move || Policy::read(&config))
			.await
			.unwrap_or_else(|stopped| Err(stopped.into()));
		let environment = match &self.0.galaxy {
			Some(galaxy) => {
				let read = galaxy.environment(&self.0.config.deployment);
				match tokio::time::timeout(ENVIRONMENT_TIME, read).await {
					Ok(Ok(environment)) => Some(environment),
					// The last one counts until it is older than the criteria allow.
					_ => self
						.current()
						.and_then(|current| current.environment.clone()),
				}
			}
			None => None,
		};
		self.set(Current::new(policy, environment));
	}

	fn set(&self, current: Current) {
		let mut known = self
			.0
			.current
			.write()
			.unwrap_or_else(PoisonError::into_inner);
		*known = Some(Arc::new(current));
	}

	fn current(&self) -> Option<Arc<Current>> {
		let known = self
			.0
			.current
			.read()
			.unwrap_or_else(PoisonError::into_inner);
		known.clone().filter(|current| current.at.elapsed() < STALE)
	}

	/// Decides about a request before anything is spent on it.
	fn admit(&self, kind: &str, query: Option<&str>, body: &[u8]) -> Result<Candidate, Refusal> {
		if query.is_some() {
			// No parameter means anything here, least of all a commander.
			return Err(Refusal::InvalidRequest);
		}
		let candidate = Candidate::read(kind, body)?;
		let current = self.current().ok_or(Refusal::Unavailable)?;
		let policy = current
			.policy
			.as_ref()
			.map_err(|_problem| Refusal::Unavailable)?;
		policy.admit(candidate, current.environment.as_ref(), chrono::Utc::now())
	}

	fn refuse(&self, kind: &str, refusal: Refusal) -> Response {
		let current = self.current();
		let mut offers: Vec<_> = current.iter().flat_map(|current| &current.offers).collect();
		offers.sort_by_key(|offer| offer["kind"] != kind);
		offers.truncate(ALTERNATIVES);
		let answer = json!({
			"error": "public_search_refused",
			"reason": refusal,
			"alternatives": offers,
			"all_alternatives": LIST,
		});
		(refusal.status(), Json(answer)).into_response()
	}

	async fn answer(&self, kind: &str, query: Option<&str>, body: Body) -> Response {
		let candidate = {
			let Ok(_place) = self.0.reading.try_acquire() else {
				return busy();
			};
			let body = axum::body::to_bytes(body, MOST_BYTES);
			let body = match tokio::time::timeout(BODY_TIME, body).await {
				Ok(Ok(body)) => body,
				Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
				Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
			};
			self.admit(kind, query, &body)
		};
		let candidate = match candidate {
			Ok(candidate) => candidate,
			Err(refusal) => return self.refuse(kind, refusal),
		};
		let Ok(place) = Arc::clone(&self.0.searching).try_acquire_owned() else {
			return busy();
		};
		// A caller who leaves doesn't end the search: PostgreSQL would go on with the
		// statement, and the place would be free for the next one too early.
		let this = self.clone();
		let search = tokio::spawn(async move {
			let response = this.search(&candidate).await;
			drop(place);
			response
		});
		match tokio::time::timeout(DEADLINE, search).await {
			Ok(Ok(Ok(response))) => response,
			Ok(Ok(Err(refusal))) => self.refuse(kind, refusal),
			Ok(Err(_stopped)) => galaxy::error(
				StatusCode::INTERNAL_SERVER_ERROR,
				"galaxy_query_unavailable",
			)
			.into_response(),
			Err(_elapsed) => galaxy::error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout")
				.into_response(),
		}
	}

	/// Runs an admitted request, counted like others.
	async fn search(&self, candidate: &Candidate) -> Result<Response, Refusal> {
		let body = candidate.request().to_string();
		let kind = &candidate.question.kind;
		let request = self
			.0
			.metrics
			.start(Origin::Foreground, kind, body.as_bytes());
		let search = self.find(candidate);
		let Some(request) = request else {
			return search.await;
		};
		let found = request.meter().scope(search).await;
		let mut counted = match &found {
			Ok(response) => response.status(),
			Err(refusal) => refusal.status(),
		}
		.into_response();
		request.finish(&mut counted);
		found
	}

	async fn find(&self, candidate: &Candidate) -> Result<Response, Refusal> {
		let unavailable =
			|| galaxy::error(StatusCode::SERVICE_UNAVAILABLE, "typed_galaxy_unavailable");
		let Some(galaxy) = &self.0.galaxy else {
			return Ok(unavailable().into_response());
		};
		let found = async {
			match galaxy.connect().await? {
				Some(mut db) => candidate.find(&mut db, DEFAULT_TIME).await.map(Some),
				None => Ok(None),
			}
		};
		match found.await {
			Ok(Some(mut found)) => {
				found["center_ly"] = json!(candidate.center);
				found["center_context"] =
					json!({"kind": "explicit_coordinates", "center_ly": candidate.center});
				Ok(Json(found).into_response())
			}
			Ok(None) => Ok(unavailable().into_response()),
			// For example an unknown commodity in an approved request.
			Err(error) if error.is::<Refused>() => Err(Refusal::InvalidRequest),
			Err(error) => {
				measure::failed(&error);
				Ok(query_failure(&error).into_response())
			}
		}
	}

	fn report(&self) -> Value {
		let enabled = self.0.config.enabled;
		let Some(current) = self.current() else {
			return json!({"status": "not_read", "enabled": enabled, "approved": []});
		};
		match &current.policy {
			Ok(policy) => json!({
				"status": "ready",
				"enabled": enabled,
				"approved": policy.review(current.environment.as_ref(), chrono::Utc::now()),
			}),
			Err(problem) => json!({
				"status": "unusable",
				"enabled": enabled,
				"problem": problem,
				"approved": [],
			}),
		}
	}
}

fn busy() -> Response {
	galaxy::error(StatusCode::TOO_MANY_REQUESTS, "public_search_busy").into_response()
}

/// The routes for everyone, or none if they are not switched on.
pub(crate) fn router(public: Option<PublicSearch>) -> Router {
	let Some(public) = public.filter(|public| public.0.config.enabled) else {
		return Router::new();
	};
	Router::new()
		.route(LIST, get(list))
		.route("/v1/public/search/{kind}", post(find))
		.with_state(public)
}

async fn list(State(public): State<PublicSearch>) -> Response {
	let current = public.current().filter(|current| current.policy.is_ok());
	let status = if current.is_some() {
		"available"
	} else {
		"unavailable"
	};
	let offers: Vec<_> = current.iter().flat_map(|current| &current.offers).collect();
	secured(Json(json!({"status": status, "searches": offers})))
}

async fn find(
	State(public): State<PublicSearch>,
	Path(kind): Path<String>,
	RawQuery(query): RawQuery,
	body: Body,
) -> Response {
	secured(public.answer(&kind, query.as_deref(), body).await)
}

/// The operator's review of the policy, whether it is switched on or not.
pub(crate) fn report_router(reader: Credential, public: Option<PublicSearch>) -> Router {
	http_boundary::protect(Router::new().route(REPORT, get(report)), reader).with_state(public)
}

async fn report(State(public): State<Option<PublicSearch>>) -> Response {
	secured(Json(public.map_or_else(
		|| json!({"status": "not_configured", "enabled": false, "approved": []}),
		|public| public.report(),
	)))
}

#[cfg(test)]
mod tests;
