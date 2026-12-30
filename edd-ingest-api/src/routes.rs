//! HTTP and SSE adapters. No storage authority selection belongs here.
use crate::{
	App, Credential,
	commanders::{self, Commanders},
	credentials::Authorization,
	failure::{FailureKind, fail},
	http_boundary, store_reads, valid_event_type,
};
use anyhow::Result;
use axum::{
	Extension, Json, Router,
	extract::{DefaultBodyLimit, Query, RawQuery, State, rejection::QueryRejection},
	http::{HeaderMap, StatusCode},
	response::sse::{Event, KeepAlive, Sse},
	routing::get,
};
use edd_domain::CoarseInterest;
use edd_events::{DEFAULT_QUEUE_CAPACITY, HubError, StreamMessage, Subscription};
use edd_journal_protocol::{BatchReceipt, JournalBatch, MAX_BATCH_BYTES};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, convert::Infallible, sync::Arc, time::Duration};
fn authorized(headers: &HeaderMap, credential: &Credential) -> bool {
	credential.authorizes(headers)
}
pub(crate) type HttpError = (StatusCode, Json<Value>);
fn error(status: StatusCode, code: &str) -> HttpError {
	(status, Json(json!({"error": code})))
}

pub(crate) async fn ingest(
	State(app): State<App>,
	headers: HeaderMap,
	Extension(permit): Extension<Arc<http_boundary::UploadPermit>>,
	Json(batch): Json<JournalBatch>,
) -> std::result::Result<Json<BatchReceipt>, HttpError> {
	if !authorized(&headers, &app.credentials.collector) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.accept(batch, permit).await?))
}
pub(crate) async fn context(
	State(app): State<App>,
	headers: HeaderMap,
) -> std::result::Result<Json<Value>, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.context().await?))
}
pub(crate) async fn construction(
	State(app): State<App>,
	headers: HeaderMap,
	Query(query): Query<edd_domain::query::ConstructionQuery>,
) -> std::result::Result<Json<Value>, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.construction(query).await?))
}
async fn body_scans(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<crate::body_scans::ScanQuery>, QueryRejection>,
) -> std::result::Result<Json<Value>, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let keys = query
		.ok()
		.and_then(|Query(query)| query.keys())
		.ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid_body_scan_query"))?;
	Ok(Json(app.body_scans(keys).await?))
}
async fn unsold_data(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::UnsoldDataQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_unsold_data_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.unsold_data(query).await?),
	))
}
/// The dashboard's unsold-data card: the totals and coverage of
/// `/v1/commander/unsold-data` without a page of rows. The query string is
/// ignored, so the alias reads no systems, samples, sales or losses.
pub(crate) async fn dashboard_unsold_totals(
	State(app): State<App>,
	headers: HeaderMap,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let query = edd_domain::query::UnsoldDataQuery {
		limit: Some(1),
		..Default::default()
	};
	let view = crate::unsold_data::without_page(app.unsold_data(query).await?);
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(view),
	))
}
pub(crate) async fn owned_ships(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::OwnedShipsQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_owned_ships_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.owned_ships(query).await?),
	))
}
pub(crate) async fn missions(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::MissionsQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_missions_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.missions(query).await?),
	))
}
pub(crate) async fn vouchers(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::VouchersQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_vouchers_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.vouchers(query).await?),
	))
}
pub(crate) async fn crime_debts(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::CrimeDebtsQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_crime_debts_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.crime_debts(query).await?),
	))
}
pub(crate) async fn trades(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::TradesQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_trades_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.trades(query).await?),
	))
}
/// The whole answer is small, so a query is refused.
pub(crate) async fn commander_profile(
	State(app): State<App>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if query.is_some() {
		return Err(error(
			StatusCode::BAD_REQUEST,
			"invalid_commander_profile_query",
		));
	}
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.commander_profile().await?),
	))
}
pub(crate) async fn wealth(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::WealthQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_wealth_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.wealth(query).await?),
	))
}
pub(crate) async fn faction_reputation(
	State(app): State<App>,
	headers: HeaderMap,
	query: std::result::Result<Query<edd_domain::query::FactionReputationQuery>, QueryRejection>,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	let Query(query) =
		query.map_err(|_invalid| error(StatusCode::BAD_REQUEST, "invalid_factions_query"))?;
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.faction_reputation(query).await?),
	))
}
/// The whole answer is bounded, so a query is refused.
pub(crate) async fn engineers(
	State(app): State<App>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if query.is_some() {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_engineers_query"));
	}
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.engineers().await?),
	))
}
/// The whole answer is small, so a query is refused.
pub(crate) async fn ranks(
	State(app): State<App>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if query.is_some() {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_ranks_query"));
	}
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.ranks().await?),
	))
}
/// The whole answer is bounded, so a query is refused.
pub(crate) async fn community_goals(
	State(app): State<App>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if query.is_some() {
		return Err(error(
			StatusCode::BAD_REQUEST,
			"invalid_community_goals_query",
		));
	}
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.community_goals().await?),
	))
}
/// The whole answer is bounded, so a query is refused.
pub(crate) async fn powerplay(
	State(app): State<App>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if query.is_some() {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_powerplay_query"));
	}
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.powerplay().await?),
	))
}
/// The current system only, so a query is refused.
pub(crate) async fn system_survey(
	State(app): State<App>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> std::result::Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	if query.is_some() {
		return Err(error(
			StatusCode::BAD_REQUEST,
			"invalid_system_survey_query",
		));
	}
	Ok((
		[(axum::http::header::CACHE_CONTROL, "no-store")],
		Json(app.system_survey().await?),
	))
}
pub(crate) async fn coarse_interest(
	State(app): State<App>,
	headers: HeaderMap,
) -> std::result::Result<Json<CoarseInterest>, HttpError> {
	let authorized = app
		.credentials
		.interest
		.as_ref()
		.is_some_and(|token| token.authorizes(&headers));
	if !authorized {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.interest().await?))
}
pub(crate) async fn body_context(
	State(app): State<App>,
	headers: HeaderMap,
) -> std::result::Result<Json<Value>, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.body_context().await?))
}
pub(crate) async fn inventory(
	State(app): State<App>,
	headers: HeaderMap,
) -> std::result::Result<Json<Value>, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.inventory().await?))
}

pub(crate) async fn opportunities(
	State(app): State<App>,
	headers: HeaderMap,
) -> std::result::Result<Json<Value>, HttpError> {
	if !authorized(&headers, &app.credentials.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	Ok(Json(app.opportunities().await?))
}

async fn reader_ready(
	State(commanders): State<Commanders>,
	headers: HeaderMap,
) -> Result<impl axum::response::IntoResponse, HttpError> {
	if !authorized(&headers, &commanders.reader) {
		return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
	}
	commanders.ready().await?;
	Ok((
		StatusCode::NO_CONTENT,
		[(axum::http::header::CACHE_CONTROL, "no-store")],
	))
}

async fn ready(
	State(commanders): State<Commanders>,
) -> std::result::Result<Json<Value>, HttpError> {
	Ok(Json(commanders.ready().await?))
}

#[derive(Default, Deserialize)]
pub(crate) struct EventQuery {
	pub(crate) types: Option<String>,
}

pub(crate) fn event_filter(types: Option<&str>) -> Result<Vec<String>, HubError> {
	let Some(types) = types.filter(|types| !types.is_empty()) else {
		return Ok(Vec::new());
	};
	let mut output = BTreeSet::new();
	let mut count = 0;
	for kind in types.split(',') {
		count += 1;
		if count > 64 || !valid_event_type(kind) {
			return Err(HubError::InvalidEventTypes);
		}
		output.insert(kind.to_owned());
	}
	Ok(output.into_iter().collect())
}

pub(crate) const EVENT_KEEPALIVE: Duration = Duration::from_secs(15);

pub(crate) fn encode_event(message: &StreamMessage) -> Option<String> {
	serde_json::to_string(message).ok()
}

pub(crate) async fn subscribe_events(
	app: &App,
	headers: &HeaderMap,
	session: Option<Extension<edd_accounts::Guard>>,
	query: EventQuery,
) -> Result<(Subscription, Authorization), HttpError> {
	let authorization = app
		.credentials
		.reader
		.authorization(headers)
		.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?
		.with_session(session.map(|Extension(guard)| guard));
	if headers.contains_key("last-event-id") {
		return Err(error(StatusCode::BAD_REQUEST, "replay_not_supported"));
	}
	let types = event_filter(query.types.as_deref())
		.map_err(|refusal| error(StatusCode::BAD_REQUEST, refusal.as_str()))?;
	let hub = app.hub.clone();
	let subscription = store_reads::offload(&app.read_slots, move || {
		hub.subscribe(types, DEFAULT_QUEUE_CAPACITY)
			.map_err(|refusal| {
				let kind = match refusal {
					HubError::InvalidEventTypes | HubError::InvalidQueueCapacity => {
						FailureKind::Invalid
					}
					HubError::TooManySubscribers => FailureKind::Busy,
					HubError::SubscriptionUnavailable | HubError::Unavailable => {
						FailureKind::Unavailable
					}
				};
				fail(kind, refusal.as_str())
			})
	})
	.await?;
	Ok((subscription, authorization))
}

pub(crate) async fn events(
	voice: Option<Extension<crate::footfall::Sources>>,
	session: Option<Extension<edd_accounts::Guard>>,
	State(app): State<App>,
	headers: HeaderMap,
	Query(query): Query<EventQuery>,
) -> std::result::Result<
	Sse<impl futures_util::Stream<Item = std::result::Result<Event, Infallible>>>,
	HttpError,
> {
	let enabled = query
		.types
		.as_deref()
		.is_some_and(|types| types.split(',').any(|kind| kind == "FootfallContext"));
	let (subscription, authorization) = subscribe_events(&app, &headers, session, query).await?;
	let subscription =
		crate::footfall::Stream::new(subscription, voice.filter(|_| enabled).map(|v| v.0));
	// The initial Ready frame states live-only delivery and a sequence watermark;
	// raw history remains private durable input, not an unbounded feed replay API.
	let stream = futures_util::stream::unfold(
		(subscription, app.shutdown.clone(), authorization),
		|(mut subscription, mut shutdown, authorization)| async move {
			if !authorization.valid() {
				return None;
			}
			let message = tokio::select! {
				biased;
				() = authorization.ended() => return None,
				message = receive_event(&mut subscription, &mut shutdown) => message?,
			};
			if !authorization.valid() {
				return None;
			}
			let encoded = encode_event(&message)?;
			Some((
				Ok::<Event, Infallible>(Event::default().event("edda").data(encoded)),
				(subscription, shutdown, authorization),
			))
		},
	);
	Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(EVENT_KEEPALIVE).text("edd-live")))
}

pub(crate) async fn receive_event(
	subscription: &mut crate::footfall::Stream,
	shutdown: &mut tokio::sync::watch::Receiver<bool>,
) -> Option<StreamMessage> {
	loop {
		if *shutdown.borrow() {
			return None;
		}
		tokio::select! {
			biased;
			changed = shutdown.changed() => {
				if changed.is_err() || *shutdown.borrow() { return None; }
			}
			message = subscription.recv() => return message,
		}
	}
}

/// The routes that read no commander's data.
pub(crate) fn shared_router(commanders: Commanders) -> Router {
	Router::new()
		.route(
			"/health/live",
			get(|| async { Json(json!({"status":"ok"})) }),
		)
		.route("/health/ready", get(ready))
		.route("/health/reader", axum::routing::head(reader_ready))
		.route("/v1/commanders", get(commanders::list))
		.with_state(commanders)
}

#[cfg(test)]
pub(crate) fn router(app: App) -> Router {
	shared_router(app.clone().into()).merge(private_router(app))
}

/// The routes of one commander.
pub(crate) fn private_router(app: App) -> Router {
	Router::new()
		.merge(http_boundary::upload_router(&app))
		.route("/v1/commander/context", get(context))
		.route(
			"/v1/commander/events/recent",
			get(crate::recent_events::recent_events),
		)
		.route("/v1/commander/construction", get(construction))
		.route("/v1/commander/body-scans", get(body_scans))
		.route("/v1/commander/unsold-data", get(unsold_data))
		.route("/v1/commander/ships", get(owned_ships))
		.route("/v1/commander/missions", get(missions))
		.route("/v1/commander/vouchers", get(vouchers))
		.route("/v1/commander/crime-debts", get(crime_debts))
		.route("/v1/commander/trades", get(trades))
		.route("/v1/commander/system-survey", get(system_survey))
		.route("/v1/commander/profile", get(commander_profile))
		.route("/v1/commander/wealth", get(wealth))
		.route("/v1/commander/ranks", get(ranks))
		.route("/v1/commander/factions", get(faction_reputation))
		.route("/v1/commander/engineers", get(engineers))
		.route("/v1/commander/community-goals", get(community_goals))
		.route("/v1/commander/powerplay", get(powerplay))
		.route("/internal/v1/commander-interest", get(coarse_interest))
		.route("/v1/commander/body-context", get(body_context))
		.route("/v1/commander/inventory", get(inventory))
		.route("/v1/commander/opportunities", get(opportunities))
		.route("/v1/commander/events", get(events))
		.route(
			"/v1/commander/events/ws",
			get(crate::event_ws::commander_events),
		)
		.layer(DefaultBodyLimit::max(MAX_BATCH_BYTES))
		.with_state(app)
}

impl From<crate::failure::Failure> for HttpError {
	fn from(value: crate::failure::Failure) -> Self {
		let status = match value.kind {
			FailureKind::Invalid => StatusCode::BAD_REQUEST,
			FailureKind::Forbidden => StatusCode::FORBIDDEN,
			FailureKind::NotFound => StatusCode::NOT_FOUND,
			FailureKind::Conflict => StatusCode::CONFLICT,
			FailureKind::Busy => StatusCode::TOO_MANY_REQUESTS,
			FailureKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
			FailureKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
		};
		error(status, value.code)
	}
}
