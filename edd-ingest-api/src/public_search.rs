//! Galaxy searches for people without an account.
//!
//! These routes exist only if the operator switched them on. They run a request only if
//! the operator approved exactly this question near this place, and measurements that
//! still apply prove that it is quick. Nothing here can reach a commander: this module
//! gets neither their data nor a credential, and ignores what callers say they are.
//!
//! Every request also has to fit the budgets of its caller and of all callers together,
//! whichever route it takes. They bound what many quick searches cost.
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
	http::{Extensions, HeaderMap, HeaderValue, StatusCode, header::RETRY_AFTER},
	response::{IntoResponse, Response},
	routing::{get, post},
};
use edd_galaxy_search::{
	DEFAULT_TIME, SearchError, SearchKind,
	measure::{self, Origin},
	qualify::{Candidate, Environment, Reason},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	net::IpAddr,
	path::{self, PathBuf},
	sync::{Arc, PoisonError, RwLock},
	time::{Duration, Instant},
};
use tokio::sync::{Semaphore, oneshot, watch};

mod budgets;
mod callers;
mod policy;

use budgets::{Budgets, Limits, Visit, Wait};
use callers::Callers;
use policy::{Admitted, Offer, Policy};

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
/// Approved requests that an answer names. The list has all of them.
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
	/// Proxies in front of the API, the dashboard server included. They tell who asked
	/// them, which nobody else is believed about.
	#[serde(default)]
	trusted_proxies: Vec<IpAddr>,
	#[serde(default)]
	limits: Limits,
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
		self.limits.validate()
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
	/// It is approved and quick, but costs more than one caller may ever use.
	ExceedsLimits,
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
			Self::NotApproved | Self::NotProven | Self::ExceedsLimits => StatusCode::FORBIDDEN,
			Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
		}
	}
}

/// A refusal, with the question if it could be read.
struct Refused {
	why: Refusal,
	asked: Option<Candidate>,
}

impl From<Refusal> for Refused {
	fn from(why: Refusal) -> Self {
		Self { why, asked: None }
	}
}

/// What was read last.
struct Current {
	/// The error is for the operator only.
	policy: Result<Policy, String>,
	environment: Option<Environment>,
	/// The approved requests that would have run then.
	offers: Vec<Offer>,
	at: Instant,
}

impl Current {
	fn new(policy: Result<Policy>, environment: Option<Environment>, limits: Limits) -> Self {
		let offers = match &policy {
			Ok(policy) => policy.offers(environment.as_ref(), chrono::Utc::now(), limits),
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
	callers: Callers,
	budgets: Budgets,
	reading: Semaphore,
	searching: Arc<Semaphore>,
}

impl PublicSearch {
	fn new(config: Config, galaxy: Option<GalaxyReader>, metrics: SearchMetrics) -> Self {
		Self(Arc::new(Shared {
			callers: Callers::new(&config.trusted_proxies),
			budgets: Budgets::new(config.limits),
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
			self.0.budgets.sweep();
			self.refresh().await;
			let Some(current) = self.current() else {
				continue;
			};
			let offers = current.offers.len();
			let now = match (&current.policy, self.0.config.enabled) {
				(Ok(_), true) => {
					format!("Public search is on. Approved requests that can run now: {offers}")
				}
				(Ok(_), false) => format!(
					"Public search is off. Approved requests that could run now if it were on: {offers}"
				),
				(Err(problem), true) => format!(
					"warning: public search refuses every request, because its files can't be used: {problem:?}"
				),
				(Err(problem), false) => format!(
					"warning: public search is off, and its files can't be used: {problem:?}"
				),
			};
			if said.as_ref() != Some(&now) {
				eprintln!("{now}");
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
		self.set(Current::new(policy, environment, self.0.config.limits));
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

	/// Counts a request before anything is done for it.
	fn enter(&self, extensions: &Extensions, headers: &HeaderMap) -> Result<Visit, Wait> {
		let found = self.0.callers.find(extensions, headers);
		if found.has_untrusted_forward {
			self.0.budgets.count_untrusted_forward();
		}
		self.0.budgets.enter(found.caller)
	}

	/// Decides about a request before the database is used for it.
	fn admit(&self, kind: &str, query: Option<&str>, body: &[u8]) -> Result<Admitted, Refused> {
		if query.is_some() {
			// No parameter means anything here, least of all a commander.
			return Err(Refusal::InvalidRequest.into());
		}
		let kind = kind.parse::<SearchKind>().map_err(Reason::from);
		let candidate = kind
			.and_then(|kind| Candidate::read(kind, body))
			.map_err(Refusal::from)?;
		let current = self.current().ok_or(Refusal::Unavailable)?;
		let policy = current
			.policy
			.as_ref()
			.map_err(|_problem| Refusal::Unavailable)?;
		policy
			.admit(
				&candidate,
				current.environment.as_ref(),
				chrono::Utc::now(),
				self.0.config.limits,
			)
			.map(|cost| Admitted {
				candidate: candidate.clone(),
				cost,
			})
			.map_err(|why| Refused {
				why,
				asked: Some(candidate),
			})
	}

	/// Approved requests that are like this one, and how they differ from it.
	fn alternatives(
		&self,
		kind: &str,
		asked: Option<&Candidate>,
		fits: impl Fn(&Offer) -> bool,
	) -> Vec<Value> {
		let current = self.current();
		let offers = current.iter().flat_map(|current| &current.offers);
		let mut offers: Vec<_> = offers
			.filter(|offer| fits(offer))
			.map(|offer| (offer, asked.map(|asked| offer.differences(asked))))
			.collect();
		offers.sort_by_key(|(offer, differs)| {
			(
				offer.kind().name() != kind,
				differs.as_ref().map_or(0, Vec::len),
			)
		});
		let offers = offers.into_iter().take(ALTERNATIVES);
		let offers = offers.map(|(offer, differs)| {
			let mut offer = offer.describe();
			if let Some(differs) = differs {
				offer["differs"] = json!(differs);
			}
			offer
		});
		offers.collect()
	}

	/// The answer to what the policy doesn't allow, now or ever.
	fn refuse(&self, kind: &str, refused: &Refused) -> Response {
		self.0.budgets.count_refusal();
		let mut answer = json!({
			"error": "public_search_refused",
			"reason": refused.why,
			"alternatives": self.alternatives(kind, refused.asked.as_ref(), |_| true),
			"all_alternatives": LIST,
		});
		// Only this one can end by itself.
		let retry = (refused.why == Refusal::Unavailable).then_some(REFRESH);
		if let Some(retry) = retry {
			answer["retry_after_seconds"] = json!(retry.as_secs());
		}
		with_retry(refused.why.status(), answer, retry)
	}

	async fn answer(&self, kind: &str, query: Option<&str>, body: Body, visit: Visit) -> Response {
		let admitted = {
			let Ok(_place) = self.0.reading.try_acquire() else {
				return wait(self.0.budgets.busy(), None);
			};
			let body = axum::body::to_bytes(body, MOST_BYTES);
			let body = match tokio::time::timeout(BODY_TIME, body).await {
				Ok(Ok(body)) => body,
				Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
				Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
			};
			self.admit(kind, query, &body)
		};
		let Admitted { candidate, cost } = match admitted {
			Ok(admitted) => admitted,
			Err(refused) => return self.refuse(kind, &refused),
		};
		// Visitors don't even line up for a connection while others have all of them.
		let galaxy = self.0.galaxy.as_ref();
		let place = Arc::clone(&self.0.searching).try_acquire_owned().ok();
		let Some(place) = place.filter(|_| !galaxy.is_some_and(GalaxyReader::is_exhausted)) else {
			return wait(self.0.budgets.busy(), None);
		};
		if let Err(longer) = visit.spend(cost) {
			// Nothing that costs as much would run either.
			let cheaper = |offer: &Offer| offer.cost < cost && visit.affords(offer.cost);
			let alternatives = self.alternatives(kind, Some(&candidate), cheaper);
			return wait(longer, Some(alternatives));
		}
		// A caller who leaves doesn't end the search: PostgreSQL would go on with the
		// statement, and the place would be free for the next one too early.
		let (sender, answer) = oneshot::channel();
		let this = self.clone();
		tokio::spawn(async move {
			let found = this.search(&candidate, cost, &visit).await;
			drop((place, visit));
			if sender.send(found).is_err() {
				this.0.budgets.count_abandoned();
			}
		});
		match tokio::time::timeout(DEADLINE, answer).await {
			Ok(Ok(Ok(response))) => response,
			Ok(Ok(Err(refusal))) => self.refuse(kind, &refusal.into()),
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
	async fn search(
		&self,
		candidate: &Candidate,
		cost: Duration,
		visit: &Visit,
	) -> Result<Response, Refusal> {
		let body = candidate.request().to_string();
		let kind = candidate.question.kind;
		let request = self
			.0
			.metrics
			.start(Origin::Foreground, kind, body.as_bytes());
		let search = self.find(candidate, cost, visit);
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

	async fn find(
		&self,
		candidate: &Candidate,
		cost: Duration,
		visit: &Visit,
	) -> Result<Response, Refusal> {
		let unavailable =
			|| galaxy::error(StatusCode::SERVICE_UNAVAILABLE, "typed_galaxy_unavailable");
		let Some(galaxy) = &self.0.galaxy else {
			return Ok(unavailable().into_response());
		};
		let found = async {
			let Some(mut db) = galaxy.connect().await? else {
				return Ok(None);
			};
			// A search holds one connection from here on, however many statements and
			// searches around its rows it runs.
			let began = tokio::time::Instant::now();
			let found = candidate.find(&mut db, DEFAULT_TIME).await;
			visit.settle(cost, began.elapsed());
			found.map(Some)
		};
		match found.await {
			Ok(Some(mut found)) => {
				found["center_ly"] = json!(candidate.center);
				found["center_context"] =
					json!({"kind": "explicit_coordinates", "center_ly": candidate.center});
				Ok(Json(found).into_response())
			}
			Ok(None) => Ok(unavailable().into_response()),
			Err(error) => {
				measure::failed(&error);
				match error {
					// For example an unknown commodity in an approved request.
					SearchError::Refused(_) => Err(Refusal::InvalidRequest),
					SearchError::Execution(cause) => Ok(query_failure(&cause).into_response()),
				}
			}
		}
	}

	fn report(&self) -> Value {
		let mut report = self.policy_report();
		report["enabled"] = json!(self.0.config.enabled);
		report["load"] = self.0.budgets.report();
		report
	}

	fn policy_report(&self) -> Value {
		let Some(current) = self.current() else {
			return json!({"status": "not_read", "approved": []});
		};
		let limits = self.0.config.limits;
		match &current.policy {
			Ok(policy) => json!({
				"status": "ready",
				"approved": policy.review(current.environment.as_ref(), chrono::Utc::now(), limits),
			}),
			Err(problem) => json!({"status": "unusable", "problem": problem, "approved": []}),
		}
	}
}

/// The answer to what may work later. Without `alternatives` it cost next to nothing.
fn wait(wait: Wait, alternatives: Option<Vec<Value>>) -> Response {
	let time = wait.time();
	let mut answer = json!({
		"error": if wait.is_busy() { "public_search_busy" } else { "public_search_limited" },
		"limit": if wait.is_own() { "caller" } else { "everyone" },
		"retry_after_seconds": seconds(time),
	});
	if let Some(alternatives) = alternatives {
		answer["alternatives"] = json!(alternatives);
		answer["all_alternatives"] = json!(LIST);
	}
	with_retry(StatusCode::TOO_MANY_REQUESTS, answer, Some(time))
}

/// Rounded up, so that nobody comes back too early.
fn seconds(time: Duration) -> u64 {
	(time.as_secs() + u64::from(time.subsec_nanos() > 0)).max(1)
}

fn with_retry(status: StatusCode, answer: Value, retry: Option<Duration>) -> Response {
	let mut response = (status, Json(answer)).into_response();
	if let Some(retry) = retry {
		let retry = HeaderValue::from(seconds(retry));
		response.headers_mut().insert(RETRY_AFTER, retry);
	}
	response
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

async fn list(
	State(public): State<PublicSearch>,
	extensions: Extensions,
	headers: HeaderMap,
) -> Response {
	let _visit = match public.enter(&extensions, &headers) {
		Ok(visit) => visit,
		Err(longer) => return secured(wait(longer, None)),
	};
	public.0.budgets.count_list();
	let current = public.current().filter(|current| current.policy.is_ok());
	let status = if current.is_some() {
		"available"
	} else {
		"unavailable"
	};
	let offers = current.iter().flat_map(|current| &current.offers);
	let offers: Vec<_> = offers.map(Offer::describe).collect();
	secured(Json(json!({"status": status, "searches": offers})))
}

async fn find(
	State(public): State<PublicSearch>,
	Path(kind): Path<String>,
	RawQuery(query): RawQuery,
	extensions: Extensions,
	headers: HeaderMap,
	body: Body,
) -> Response {
	secured(match public.enter(&extensions, &headers) {
		Ok(visit) => public.answer(&kind, query.as_deref(), body, visit).await,
		Err(longer) => wait(longer, None),
	})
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
