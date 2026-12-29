//! Searches in the typed `galaxy` tables, for API readers and the dashboard.
use super::{
	DEADLINE, Error, Galaxy,
	continuation::{self, CONTINUE, Caller, Continue, Step},
	error, query_failure, resolve_center,
};
use crate::{
	App, commanders,
	database::{Connection, GalaxyReader, Session},
	failure::{Failure, FailureKind, fail, log_cause},
};
use axum::{
	Json,
	body::Bytes,
	extract::{FromRequestParts, Path, Query, State, rejection::QueryRejection},
	http::{StatusCode, request::Parts},
	response::{IntoResponse, Response},
};
use edd_galaxy_model::address::SystemAddress;
use edd_galaxy_search::{
	self as search, Around, BodySearch, CarrierMaterialSearch, Checkpoint, ColonySearch,
	DEFAULT_RADIUS, DEFAULT_TIME, Execution, GapSearch, HistorySearch, HotspotSearch, MarketSearch,
	MaterialSearch, Near, Place, Refused, ResolvedBodySearch, RouteSearch, SearchError,
	SearchOrigin, StationRead, StationSearch, SystemRead, SystemSearch, TradeSearch, WHOLE_GALAXY,
	measure::{self, Origin},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
	borrow::Cow,
	ops::{Deref, DerefMut},
	sync::Arc,
	time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Terms {
	vocabulary: String,
}

#[derive(Deserialize)]
pub(super) struct Choice {
	pub(super) commander: Option<String>,
	/// Whether an answer that ran out of time says how to go on.
	#[serde(default)]
	resumable: bool,
}

/// A private search's already-authorized caller identity and selected
/// commander, resolved once for both the continuation lease and execution.
///
/// This extractor does not authorize the request or read a journal. The
/// existing router credential/account middleware must run before it. An absent
/// guard is valid for reader-token/trusted-device and account-disabled routes.
pub(super) struct RequestContext {
	choice: Choice,
	caller: Caller,
	/// Verified account from the existing session middleware. Never derived
	/// from a commander name, request payload, or caller-supplied header.
	account: Option<uuid::Uuid>,
	entry: Result<Arc<commanders::Entry>, Failure>,
}

impl FromRequestParts<Galaxy> for RequestContext {
	type Rejection = QueryRejection;

	async fn from_request_parts(
		parts: &mut Parts,
		state: &Galaxy,
	) -> Result<Self, Self::Rejection> {
		let Query(choice) = Query::<Choice>::from_request_parts(parts, state).await?;
		let caller = Caller::new(
			&parts.headers,
			parts.extensions.get::<edd_accounts::Guard>().cloned(),
		);
		let account = parts
			.extensions
			.get::<edd_accounts::Session>()
			.map(edd_accounts::Session::account);
		let entry = state.commanders.choose(choice.commander.as_deref());
		Ok(Self {
			choice,
			caller,
			account,
			entry,
		})
	}
}

impl RequestContext {
	/// Explicit unknown choices are refused; an ambiguous default remains
	/// available to searches that do not require a commander.
	fn require_explicit_choice(&self) -> Result<(), Error> {
		if self.choice.commander.is_some()
			&& let Err(refused) = &self.entry
		{
			return Err((*refused).into());
		}
		Ok(())
	}
}

/// Where a search looks, and whose journal it may ask. Most searches need none.
struct Asked<'a> {
	source: Source<'a>,
	commander: Result<&'a App, Failure>,
	/// If the client wants to go on when the time is up.
	step: Option<Step>,
	time: Duration,
	/// Where to look instead of the place that the request names.
	center: Option<[f64; 3]>,
}

/// Where a search gets its connection from.
enum Source<'a> {
	Pool(Option<&'a GalaxyReader>),
	/// Somebody else's, who goes on with it afterwards.
	Lent(&'a mut Session),
}

enum Db<'a> {
	Own(Connection),
	Lent(&'a mut Session),
}

impl Deref for Db<'_> {
	type Target = Session;

	fn deref(&self) -> &Session {
		match self {
			Self::Own(db) => db,
			Self::Lent(db) => db,
		}
	}
}

impl DerefMut for Db<'_> {
	fn deref_mut(&mut self) -> &mut Session {
		match self {
			Self::Own(db) => db,
			Self::Lent(db) => db,
		}
	}
}

impl<'a> Source<'a> {
	async fn connect(self) -> Result<Db<'a>, Error> {
		Ok(match self {
			Self::Pool(reader) => Db::Own(connect_to(reader).await?),
			Self::Lent(db) => Db::Lent(db),
		})
	}
}

pub(super) async fn find(
	State(state): State<Galaxy>,
	Path(kind): Path<String>,
	context: RequestContext,
	body: Bytes,
) -> Response {
	let continuing = kind == CONTINUE;
	let (kind, body, step) = match begin(&state, &kind, &context, body) {
		Ok(begun) => begun,
		Err(refused) => return refused.into_response(),
	};
	let request = state.metrics.start(Origin::Foreground, &kind, &body);
	let observer = if kind == "systems" {
		context.account.and_then(|account| {
			state
				.metrics
				.systems_observer(account, || eligible_for_shadow(&body))
		})
	} else {
		None
	};
	let search = Box::pin(search_for(&state, &kind, &context, &body, step, observer));
	let Some(request) = request else {
		return search.await.into_response();
	};
	let mut response = request.meter().scope(search).await.into_response();
	// A resumed step has already benefited from earlier work. Comparing its
	// cost with a fresh walk would misstate the cost of finishing the search.
	if !continuing {
		state.metrics.sample(&request, &body, response.status());
	}
	request.finish(&mut response);
	response
}

/// The initial pilot covers a bounded walk, not name lookup, survey,
/// commander-relative or other search strategies. An invalid request remains
/// the normal handler's responsibility and cannot begin observed work.
fn eligible_for_shadow(body: &[u8]) -> bool {
	let Ok(request) = serde_json::from_slice::<Around<SystemSearch>>(body) else {
		return false;
	};
	matches!(request.validated_origin(), Ok(SearchOrigin::Coordinates(_)))
		&& request.radius_ly.is_some()
		&& request.filter.name_prefix.is_none()
		&& request.filter.survey.is_none()
}

/// The search that a request is for. One that goes on has the kind and the body of
/// the first request, and is refused here before anything is read.
fn begin<'a>(
	state: &Galaxy,
	kind: &'a str,
	context: &RequestContext,
	body: Bytes,
) -> Result<(Cow<'a, str>, Bytes, Option<Step>), Error> {
	let commander = context.entry.as_ref().ok().map(|entry| entry.id.clone());
	if kind == CONTINUE {
		context.require_explicit_choice()?;
		let Continue { token } = read(&body)?;
		let lease = state
			.continuations
			.take(&token, &context.caller, commander.as_ref())?;
		let (kind, body) = (lease.kind(), lease.body());
		return Ok((
			kind.into(),
			body,
			Some(Step::next(lease, context.caller.clone())),
		));
	}
	let step = measure::kind(kind)
		.filter(|_| context.choice.resumable)
		.map(|kind| {
			Step::first(
				&state.continuations,
				context.caller.clone(),
				commander,
				kind,
				body.clone(),
			)
		});
	Ok((kind.into(), body, step))
}

/// Answers a request for a search near a point again, from the center that it was
/// answered for, and says only how that went. It is the search of [`find`] with
/// another time, and no commander to ask: a request that needs one fails.
pub(crate) async fn repeat(
	reader: &GalaxyReader,
	kind: &str,
	body: &[u8],
	center: [f64; 3],
	time: Duration,
) -> StatusCode {
	let asked = Asked {
		source: Source::Pool(Some(reader)),
		commander: Err(fail(FailureKind::Forbidden, "no_commander_to_ask")),
		time,
		center: Some(center),
		step: None,
	};
	let most = time + DEADLINE.saturating_sub(DEFAULT_TIME);
	let mut execution = Execution::ordinary();
	match tokio::time::timeout(most, Box::pin(answer(asked, kind, body, &mut execution))).await {
		Ok(Ok(_)) => StatusCode::OK,
		Ok(Err((status, _))) => status,
		Err(_elapsed) => {
			measure::deadline();
			StatusCode::SERVICE_UNAVAILABLE
		}
	}
}

/// Why a search has to be answered by one request, or nothing if it can go on.
pub(crate) fn obstacle(kind: &str, body: &[u8]) -> Result<Option<search::Obstacle>, Error> {
	fn of<T: DeserializeOwned + Serialize + Default>(
		kind: &str,
		body: &[u8],
	) -> Result<Option<search::Obstacle>, Error> {
		let request: Around<T> = read(body)?;
		check_place(&request)?;
		search::obstacle(kind, &request.filter).map_err(|error| failure(&error))
	}
	match kind {
		"systems" => of::<SystemSearch>(kind, body),
		"bodies" => of::<BodySearch>(kind, body),
		"stations" => of::<StationSearch>(kind, body),
		"markets" => of::<MarketSearch>(kind, body),
		"carrier-materials" => of::<CarrierMaterialSearch>(kind, body),
		"colonies" => of::<ColonySearch>(kind, body),
		_ if measure::kind(kind).is_some() => Ok(Some(search::Obstacle::UnsupportedSearch)),
		_ => Err(error(StatusCode::NOT_FOUND, "no_such_search")),
	}
}

/// Checks a request as a search does, with its names and its place, but doesn't look for
/// anything. Answers the center and how it was found.
pub(crate) async fn check(
	reader: Option<&GalaxyReader>,
	commander: Result<&App, Failure>,
	kind: &str,
	body: &[u8],
) -> Result<([f64; 3], Value), Error> {
	let asked = Asked {
		source: Source::Pool(reader),
		commander,
		step: None,
		time: Duration::ZERO,
		center: None,
	};
	let mut execution = Execution::ordinary();
	let answer = tokio::time::timeout(
		DEADLINE,
		Box::pin(answer(asked, kind, body, &mut execution)),
	)
	.await;
	let Json(mut answer) = answer
		.map_err(|_elapsed| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout"))??;
	let center = serde_json::from_value(answer["center_ly"].take()).map_err(|cause| {
		log_cause("encoding_failed", cause);
		error(StatusCode::INTERNAL_SERVER_ERROR, "encoding_failed")
	})?;
	Ok((center, answer["center_context"].take()))
}

/// One part of a search that takes longer than a request, on a connection that is lent
/// for it. Also answers where the next part begins, if the time was up.
pub(crate) async fn part(
	db: &mut Session,
	commander: Result<&App, Failure>,
	kind: &str,
	body: &[u8],
	from: Option<Checkpoint>,
	time: Duration,
) -> (Result<Value, Error>, Option<Checkpoint>) {
	let asked = Asked {
		source: Source::Lent(db),
		commander,
		step: None,
		time,
		center: None,
	};
	let mut execution = Execution::from_checkpoint(from);
	let answer = Box::pin(answer(asked, kind, body, &mut execution)).await;
	let left = execution.take_checkpoint();
	(answer.map(|Json(answer)| answer), left)
}

async fn search_for(
	state: &Galaxy,
	kind: &str,
	context: &RequestContext,
	body: &[u8],
	step: Option<Step>,
	observer: Option<search::governor::Workload>,
) -> Result<Response, Error> {
	context.require_explicit_choice()?;
	let entry = &context.entry;
	let mut execution = continuation::execution(step.as_ref());
	if let Some(observer) = observer {
		execution = execution.with_systems_observer(observer);
	}
	let asked = Asked {
		source: Source::Pool(state.reader.as_ref()),
		commander: match entry {
			Ok(entry) => entry.app(),
			Err(refused) => Err(*refused),
		},
		step,
		time: state.time,
		center: None,
	};
	let found = tokio::time::timeout(
		DEADLINE,
		Box::pin(answer(asked, kind, body, &mut execution)),
	)
	.await
	.map_err(|_elapsed| {
		measure::deadline();
		error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout")
	})?;
	let mut response = found?.into_response();
	if let Ok(entry) = entry {
		commanders::name(&mut response, &entry.id);
	}
	Ok(response)
}

async fn answer(
	asked: Asked<'_>,
	kind: &str,
	body: &[u8],
	execution: &mut Execution,
) -> Result<Json<Value>, Error> {
	// These would begin again at the center without a word.
	if execution.is_resumed() && !search::RESUMABLE_KINDS.contains(&kind) {
		return Err(error(
			StatusCode::INTERNAL_SERVER_ERROR,
			"search_cannot_go_on",
		));
	}
	macro_rules! around {
		($find:path $(, $ctx:ident)?) => {{
			let mut start = Start::new(asked, body).await?;
			let found = $find(&mut start.db, &start.filter, &start.near, start.time $(, $ctx)?);
			let found = Box::pin(found).await;
			start.answer(found, None, execution).await
		}};
		// A search with a station filter, which may ask for a kind of broker. The
		// reports are read before a galaxy connection is taken.
		($find:path, $filter:ty, $station:expr, $rows_name_brokers:expr $(, $ctx:ident)?) => {{
			let mut request: Around<$filter> = read(body)?;
			check_place(&request)?;
			let station: fn(&mut $filter) -> &mut StationSearch = $station;
			let evidence = add_brokers(
				asked.commander,
				station(&mut request.filter),
				$rows_name_brokers,
			)
			.await?;
			let mut start = Start::with(asked, request).await?;
			let found = $find(&mut start.db, &start.filter, &start.near, start.time $(, $ctx)?);
			let found = Box::pin(found).await;
			let evidence = evidence.map(|coverage| ("technology_broker_reports", coverage));
			start.answer(found, evidence, execution).await
		}};
	}
	match kind {
		"systems" => answer_systems(asked, body, execution).await,
		"bodies" => answer_bodies(asked, body, execution).await,
		"stations" => around!(
			search::find_stations_with_execution,
			StationSearch,
			|f| f,
			true,
			execution
		),
		"markets" => around!(
			search::find_markets_with_execution,
			MarketSearch,
			|f| &mut f.station,
			false,
			execution
		),
		"trades" => around!(search::find_trades, TradeSearch, |f| &mut f.station, false),
		"hotspots" => around!(
			search::search_hotspots,
			HotspotSearch,
			|f| &mut f.station,
			false
		),
		"materials" => around!(
			search::search_materials,
			MaterialSearch,
			|f| &mut f.station,
			false
		),
		"carrier-materials" => around!(search::find_carrier_materials_with_execution, execution),
		"changes" => answer_changes(asked, body, execution).await,
		"colonies" => around!(search::find_colonies_with_execution, execution),
		"opportunities" => around!(search::find_opportunities),
		"boxel-gaps" => boxel_gaps(asked, body).await,
		"boxel-estimates" => boxel_estimates(asked, body).await,
		"route" => route(asked, body).await,
		"read-systems" => {
			let request: SystemRead = read(body)?;
			let systems = search::read_systems(&mut *asked.source.connect().await?, &request).await;
			named("systems", systems)
		}
		"read-station" => {
			let request: StationRead = read(body)?;
			let station = search::read_station(&mut *asked.source.connect().await?, &request).await;
			named("station", station)
		}
		"history" => {
			let request: HistorySearch = read(body)?;
			let history = search::read_history(&mut *asked.source.connect().await?, &request).await;
			named("history", history)
		}
		"terms" => {
			let request: Terms = read(body)?;
			let terms =
				search::list_terms(&mut *asked.source.connect().await?, &request.vocabulary).await;
			named("terms", terms)
		}
		_ => Err(error(StatusCode::NOT_FOUND, "no_such_search")),
	}
}

/// Answer changes using the search library's typed error contract.
async fn answer_changes(
	asked: Asked<'_>,
	body: &[u8],
	execution: &mut Execution,
) -> Result<Json<Value>, Error> {
	let mut start = Start::new(asked, body).await?;
	let found = search::find_changes(&mut start.db, &start.filter, &start.near, start.time);
	let found = Box::pin(found).await.map_err(search_failure)?;
	start.answer_found(found, None, execution).await
}

/// Find systems, including the default all-galaxy radius for a name search.
async fn answer_systems(
	asked: Asked<'_>,
	body: &[u8],
	execution: &mut Execution,
) -> Result<Json<Value>, Error> {
	let mut start = Start::<'_, SystemSearch>::new(asked, body).await?;
	if start.filter.name_prefix.is_some() && !start.has_radius {
		start.near = start
			.near
			.with_radius(WHOLE_GALAXY)
			.map_err(|error| failure(&error))?;
	}
	let found = search::find_systems_with_execution(
		&mut start.db,
		&start.filter,
		&start.near,
		start.time,
		execution,
	);
	let found = Box::pin(found).await;
	start.answer(found, None, execution).await
}

/// Find bodies with any requested private analysis evidence resolved first.
async fn answer_bodies(
	asked: Asked<'_>,
	body: &[u8],
	execution: &mut Execution,
) -> Result<Json<Value>, Error> {
	let request: Around<BodySearch> = read(body)?;
	check_place(&request)?;
	let resolved = resolve_analyses(asked.commander, &request.filter).await?;
	let evidence = resolved
		.analyses()
		.map(|analyses| ("analyzed_genera_reports", analyses.coverage.clone()));
	let mut start = Start::with(asked, request).await?;
	let found = search::find_bodies_with_execution(
		&mut start.db,
		&resolved,
		&start.near,
		start.time,
		execution,
	);
	let found = Box::pin(found).await;
	start.answer(found, evidence, execution).await
}

/// An answer with one field.
fn named(field: &str, found: anyhow::Result<impl Serialize>) -> Result<Json<Value>, Error> {
	let found = found.map_err(|error| failure(&error))?;
	Ok(Json(json!({ field: found })))
}

async fn boxel_gaps(asked: Asked<'_>, body: &[u8]) -> Result<Json<Value>, Error> {
	let request: GapSearch = read(body)?;
	let mut db = asked.source.connect().await?;
	let gaps = search::find_gaps(&mut db, &request, asked.time).await;
	Ok(Json(json!(gaps.map_err(|error| failure(&error))?)))
}

async fn boxel_estimates(asked: Asked<'_>, body: &[u8]) -> Result<Json<Value>, Error> {
	let request: search::boxel_estimate::EstimateSearch = read(body)?;
	let mut db = asked.source.connect().await?;
	let estimates = search::boxel_estimate::estimate_missing(&mut db, &request, asked.time).await;
	Ok(Json(json!(estimates.map_err(|error| failure(&error))?)))
}

async fn route(asked: Asked<'_>, body: &[u8]) -> Result<Json<Value>, Error> {
	let request: RouteSearch = read(body)?;
	// Before a galaxy connection is taken, as for every private fact.
	let confirmed = if request.from_system.is_none() {
		Some(confirmed_system(asked.commander).await?)
	} else {
		None
	};
	let mut db = asked.source.connect().await?;
	let (from, context) = match (&request.from_system, confirmed) {
		(Some(name), _) => {
			let place = named_place(&mut db, name).await?;
			(place, system_context(place, name))
		}
		(None, Some(confirmed)) => confirmed,
		(None, None) => return Err(no_start()),
	};
	let to = named_place(&mut db, &request.to_system).await?;
	let route = search::plot_route(&mut db, from, to, &request.rules, asked.time).await;
	// Route serializes its outcome to the existing flat wire response; the HTTP
	// layer alone adds evidence about how the commander's start was chosen.
	let mut answer = json!(route.map_err(|error| failure(&error))?);
	answer["start_context"] = context;
	Ok(Json(answer))
}

pub(super) fn no_start() -> Error {
	error(
		StatusCode::CONFLICT,
		"center_unavailable: no confirmed system of the commander; supply from_system",
	)
}

/// The system where the commander was last confirmed to be, and the evidence.
pub(super) async fn confirmed_system(
	commander: Result<&App, Failure>,
) -> Result<(Place, Value), Error> {
	let (position_ly, context) = resolve_center(commander, None).await?;
	let address = context["location"]["system_address"]
		.as_str()
		.and_then(|address| address.parse().ok())
		.and_then(SystemAddress::new)
		.ok_or_else(no_start)?;
	Ok((
		Place {
			address,
			position_ly,
		},
		context,
	))
}

pub(super) async fn named_place(db: &mut Session, name: &str) -> Result<Place, Error> {
	search::locate(db, name)
		.await
		.map_err(|error| failure(&error))?
		.ok_or_else(|| refused(&format!("unknown system {name:?}")))
}

pub(super) fn system_context(place: Place, name: &str) -> Value {
	json!({"kind": "system", "address": place.address.to_string(), "system": name})
}

/// Gives a station filter this commander's reports of brokers, from the private
/// journal index, never from the request. A search for a kind of broker needs
/// them; rows of other station searches only describe brokers with them, so a
/// failure to read them leaves those rows unknown. Answers the coverage of the
/// reports.
async fn add_brokers(
	commander: Result<&App, Failure>,
	station: &mut StationSearch,
	rows_name_brokers: bool,
) -> Result<Option<Value>, Error> {
	station.broker_reports = None;
	station
		.check_evidence_age()
		.map_err(|error| failure(&error))?;
	let strict = station.technology_broker_type.is_some();
	if !strict && !rows_name_brokers {
		return Ok(None);
	}
	let reports = match commander {
		Ok(app) => app.broker_reports().await,
		Err(failure) => Err(failure),
	};
	match reports {
		Ok(reports) => {
			let coverage = reports.coverage.clone();
			station.broker_reports = Some(Arc::new(reports));
			Ok(Some(coverage))
		}
		Err(failure) if strict => Err(failure.into()),
		Err(failure) => Ok(Some(
			json!({"status": "unavailable", "reason": failure.code}),
		)),
	}
}

/// Resolve the wire filter before connecting to the galaxy database. Only
/// exclusion requests read the selected commander's journal. This function is
/// shared by foreground, replay, checking and background search dispatch.
async fn resolve_analyses(
	commander: Result<&App, Failure>,
	search: &BodySearch,
) -> Result<ResolvedBodySearch, Error> {
	if !search.hide_completed {
		return ResolvedBodySearch::include_all(search).map_err(|error| failure(&error));
	}
	let analyzed = commander?.analyzed_genera().await?;
	ResolvedBodySearch::exclude_analyzed(search, Arc::new(analyzed))
		.map_err(|error| failure(&error))
}

pub(super) fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
	serde_json::from_slice(body).map_err(|error| refused(&error.to_string()))
}

/// Unlike other codes this one comes with a text, because it says what the
/// request has to look like.
fn refused(detail: &str) -> Error {
	(
		StatusCode::BAD_REQUEST,
		Json(json!({"error": "refused", "detail": detail})),
	)
}

pub(super) fn failure(failure: &anyhow::Error) -> Error {
	measure::failed(failure);
	match failure.downcast_ref::<Refused>() {
		Some(Refused(detail)) => refused(detail),
		None => query_failure(failure),
	}
}

/// Translate the typed changes-search error directly; never expose its source.
fn search_failure(failure: SearchError) -> Error {
	match failure {
		SearchError::Refused(Refused(detail)) => refused(&detail),
		SearchError::Execution(cause) => {
			measure::failed(&cause);
			query_failure(&cause)
		}
	}
}

/// A connection to a database that has the typed tables.
pub(super) async fn connect(state: &Galaxy) -> Result<Connection, Error> {
	connect_to(state.reader.as_ref()).await
}

pub(super) async fn connect_to(reader: Option<&GalaxyReader>) -> Result<Connection, Error> {
	let unavailable = || error(StatusCode::SERVICE_UNAVAILABLE, "typed_galaxy_unavailable");
	reader
		.ok_or_else(unavailable)?
		.connect()
		.await
		.map_err(|error| failure(&error))?
		.ok_or_else(unavailable)
}

fn check_place<T>(request: &Around<T>) -> Result<(), Error> {
	request
		.validated_origin()
		.map(|_| ())
		.map_err(|error| failure(&error))
}

/// A search near a place, ready to run.
struct Start<'a, T> {
	db: Db<'a>,
	near: Near,
	/// Whether the request says how far to look.
	has_radius: bool,
	context: Value,
	filter: T,
	time: Duration,
	step: Option<Step>,
}

impl<'a, T: DeserializeOwned + Serialize + Default> Start<'a, T> {
	/// Finds the place that the request names.
	async fn new(asked: Asked<'a>, body: &[u8]) -> Result<Self, Error> {
		let request: Around<T> = read(body)?;
		check_place(&request)?;
		Self::with(asked, request).await
	}

	/// Finds the place that a request read already names.
	async fn with(asked: Asked<'a>, request: Around<T>) -> Result<Self, Error> {
		let origin = request
			.validated_origin()
			.map_err(|error| failure(&error))?;
		let mut step = asked.step;
		let mut db = asked.source.connect().await?;
		if let Some(step) = &mut step {
			step.begin(&mut db).await?;
		}
		// The place stays what it was, also if the commander has moved since.
		if let Some((near, context)) = step.as_ref().and_then(Step::place) {
			return Ok(Self {
				db,
				near,
				has_radius: true,
				context,
				filter: request.filter,
				time: asked.time,
				step,
			});
		}
		let (center, context) = if let Some(center) = asked.center {
			(center, Value::Null)
		} else {
			match origin {
				SearchOrigin::NamedSystem(name) => {
					let place = named_place(&mut db, name).await?;
					(place.position_ly, system_context(place, name))
				}
				SearchOrigin::Coordinates(center) => {
					resolve_center(asked.commander, Some(center)).await?
				}
				SearchOrigin::Commander => resolve_center(asked.commander, None).await?,
			}
		};
		Ok(Self {
			db,
			near: Near::new(
				center,
				request.radius_ly.unwrap_or(DEFAULT_RADIUS),
				request.limit,
			)
			.map_err(|error| failure(&error))?,
			has_radius: request.radius_ly.is_some(),
			context,
			filter: request.filter,
			time: asked.time,
			step,
		})
	}

	async fn answer(
		self,
		found: anyhow::Result<impl measure::Answer>,
		evidence: Option<(&str, Value)>,
		execution: &mut Execution,
	) -> Result<Json<Value>, Error> {
		let found = found.map_err(|error| failure(&error))?;
		self.answer_found(found, evidence, execution).await
	}

	async fn answer_found(
		mut self,
		found: impl measure::Answer,
		evidence: Option<(&str, Value)>,
		execution: &mut Execution,
	) -> Result<Json<Value>, Error> {
		measure::answered(&found, self.near.radius_ly());
		measure::outlined(&found, &self.near).map_err(|cause| {
			log_cause("encoding_failed", cause);
			error(StatusCode::INTERNAL_SERVER_ERROR, "encoding_failed")
		})?;
		let mut answer = serde_json::to_value(found).map_err(|cause| {
			log_cause("encoding_failed", cause);
			error(StatusCode::INTERNAL_SERVER_ERROR, "encoding_failed")
		})?;
		if let Some(mut step) = self.step.take() {
			step.record(execution);
			let continuation = step.end(&mut self.db, &self.filter, &self.context, &answer);
			if let Some(continuation) = continuation.await? {
				answer["continuation"] = continuation;
			}
		}
		answer["center_ly"] = json!(self.near.center());
		answer["center_context"] = self.context;
		if let Some((key, evidence)) = evidence {
			answer[key] = evidence;
		}
		Ok(Json(answer))
	}
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod measure_tests;

#[cfg(test)]
mod comparison_tests;
