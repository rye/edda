//! `/v1/account`: signing in and managing one's own account.
use crate::{
	database::PersonChange,
	failure::Failure,
	permission::{Operation, Resource},
	service::{Accounts, Question, set_cookie},
};
use axum::{
	Json, Router,
	extract::{DefaultBodyLimit, FromRequest, Path, Request, State, rejection::PathRejection},
	http::{HeaderMap, HeaderValue, Method, StatusCode, header},
	middleware::{self, Next},
	response::{IntoResponse, Response},
	routing::{delete, get, post},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;
use uuid::Uuid;
use webauthn_rs::prelude::{PublicKeyCredential, RegisterPublicKeyCredential};

mod collectors;

/// Passkey answers are a few kilobytes at most.
const MAX_BODY: usize = 64 * 1024;
/// Anyone can send a body, and each one holds a connection until it is complete.
const BODY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_NAME: usize = 64;
const MAX_EMAIL: usize = 254;

impl Accounts {
	/// The routes for the browser's account pages and for pairing collectors.
	///
	/// They are the ones below `/v1/account`, and `/v1/collector/pair` and
	/// `/v1/collector/token`. They have their paths in full, so merge them into the
	/// server's router without a prefix. They check sessions, origins and rights
	/// themselves.
	pub fn routes(&self) -> Router {
		Router::new()
			.route("/v1/account", get(overview))
			.route("/v1/account/session", get(session))
			.route("/v1/account/session/maintenance", get(maintenance_session))
			.route("/v1/account/sign-in/start", post(start_sign_in))
			.route("/v1/account/sign-in/finish", post(finish_sign_in))
			.route("/v1/account/link", post(link))
			.route("/v1/account/move", post(start_move))
			.route("/v1/account/email", post(ask_email))
			.route("/v1/account/email/confirm", post(change_email))
			.route("/v1/account/people", get(people).post(invite))
			.route("/v1/account/people/history", get(history))
			.route("/v1/account/people/{id}", post(change_person))
			.route("/v1/account/people/{id}/link", post(send_link))
			.route("/v1/account/enroll/start", post(start_enrollment))
			.route("/v1/account/enroll/finish", post(finish_enrollment))
			.route("/v1/account/verify/start", post(start_check))
			.route("/v1/account/verify/finish", post(finish_check))
			.route("/v1/account/passkeys/start", post(start_passkey))
			.route("/v1/account/passkeys/finish", post(finish_passkey))
			.route("/v1/account/passkeys/{id}", delete(remove_passkey))
			.route("/v1/account/sessions/{id}", delete(end_session))
			.route("/v1/account/sign-out", post(sign_out))
			.route("/v1/account/pairing", post(waiting_collector))
			.route("/v1/account/pairing/answer", post(answer_collector))
			.route("/v1/account/collectors", get(collectors))
			.route("/v1/account/collectors/{id}", delete(revoke_collector))
			.route(
				"/v1/account/collectors/{id}/commanders",
				post(answer_commander),
			)
			.layer(DefaultBodyLimit::max(MAX_BODY))
			.layer(middleware::from_fn_with_state(self.clone(), guard))
			.merge(collectors::routes())
			.with_state(self.clone())
	}
}

/// Refuses other sites before anything else happens, also for routes that need no session.
async fn guard(State(accounts): State<Accounts>, request: Request, next: Next) -> Response {
	if let Err(refused) = accounts.permits(request.method(), request.headers()) {
		return refused.into_response();
	}
	let mut response = next.run(request).await;
	response
		.headers_mut()
		.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
	response
}

/// A JSON body whose errors don't repeat what was sent.
struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
	type Rejection = Failure;

	async fn from_request(req: Request, state: &S) -> Result<Self, Failure> {
		match timeout(BODY_TIMEOUT, Json::from_request(req, state)).await {
			Ok(Ok(Json(body))) => Ok(Self(body)),
			Ok(Err(_)) | Err(_) => Err(Failure::Invalid),
		}
	}
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer<T> {
	ceremony: Uuid,
	credential: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
	link: String,
	name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkToken {
	link: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewEmail {
	email: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
	email: String,
	name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
	change: PersonChange,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
	name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Code {
	code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeAnswer {
	code: String,
	approve: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommanderAnswer {
	frontier_id: String,
	accept: bool,
}

/// The name of a passkey, as its owner will recognize it.
fn name(text: &str) -> Result<String, Failure> {
	let text = text.trim();
	if text.is_empty() || text.chars().count() > MAX_NAME || text.chars().any(char::is_control) {
		return Err(Failure::Invalid);
	}
	Ok(text.to_owned())
}

/// An address that the database and a mail server accept.
fn email(text: &str) -> Result<String, Failure> {
	let text = text.trim();
	let odd = |ch: char| ch.is_whitespace() || ch.is_control() || ch == '"';
	if text.chars().count() > MAX_EMAIL
		|| text.contains(odd)
		|| text.matches('@').count() != 1
		|| text.parse::<lettre::Address>().is_err()
	{
		return Err(Failure::Invalid);
	}
	Ok(text.to_owned())
}

/// Finishes the work even if the browser hangs up, so that no message goes out
/// for a link that is never stored.
async fn to_the_end<T: Send + 'static>(
	work: impl Future<Output = Result<T, Failure>> + Send + 'static,
) -> Result<T, Failure> {
	tokio::spawn(work)
		.await
		.unwrap_or(Err(Failure::Unavailable))
}

type Id = Result<Path<Uuid>, PathRejection>;

fn id(path: &Id) -> Result<Uuid, Failure> {
	path.as_ref()
		.map(|Path(id)| *id)
		.map_err(|_invalid| Failure::NotFound)
}

fn question(question: &Question) -> Json<Value> {
	Json(json!({"ceremony": question.ceremony, "options": question.options}))
}

fn signed_in(token: &crate::secret::Token) -> impl IntoResponse + use<> {
	(
		StatusCode::NO_CONTENT,
		[(header::SET_COOKIE, set_cookie(Some(token)))],
	)
}

async fn overview(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::GET, &headers).await?;
	let overview = accounts.overview(session).await?;
	let account = &overview.session.account;
	Ok(Json(json!({
		"account": {
			"id": account.id, "email": account.email, "name": account.name,
			"is_admin": account.is_admin,
		},
		// What the page offers. The API checks each request again.
		"can": {
			"manage_people": account.can(Operation::Change, Resource::People),
			"maintain": account.can(Operation::Change, Resource::Maintenance),
		},
		"session": overview.session.id,
		"recently_verified": overview.session.is_recent,
		"sends_mail": accounts.has_mail(),
		"moved": overview.moved,
		"passkeys": overview.passkeys,
		"sessions": overview.sessions,
	})))
}

/// Whether the request is signed in, which the dashboard server asks before it
/// answers from its own data.
async fn session(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<StatusCode, Failure> {
	accounts.session(&Method::GET, &headers).await?;
	Ok(StatusCode::NO_CONTENT)
}

/// Whether the request may read how the installation runs. An address of its own, so that
/// an API that cannot tell refuses instead.
async fn maintenance_session(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::GET, &headers).await?;
	session.require(Operation::Read, Resource::Maintenance)?;
	Ok(StatusCode::NO_CONTENT)
}

async fn start_sign_in(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	accounts
		.start_sign_in(&headers)
		.map(|asked| question(&asked))
}

async fn finish_sign_in(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(answer): Body<Answer<PublicKeyCredential>>,
) -> Result<impl IntoResponse, Failure> {
	let token = accounts
		.finish_sign_in(answer.ceremony, &answer.credential, &headers)
		.await?;
	Ok(signed_in(&token))
}

async fn start_enrollment(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(body): Body<Enrollment>,
) -> Result<Json<Value>, Failure> {
	let asked = accounts
		.start_enrollment(&body.link, name(&body.name)?, &headers)
		.await?;
	Ok(question(&asked))
}

/// What a link is for, so that its page can ask before it uses the link.
async fn link(
	State(accounts): State<Accounts>,
	Body(body): Body<LinkToken>,
) -> Result<Json<Value>, Failure> {
	let link = accounts.link(&body.link).await?;
	Ok(Json(json!({
		"purpose": link.purpose, "name": link.account.name, "email": link.account.email,
		"sent_to": link.sent_to,
	})))
}

/// Where to go on. The address comes from the settings alone.
async fn start_move(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	Ok(Json(json!({ "url": accounts.start_move(&session).await? })))
}

async fn ask_email(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(body): Body<NewEmail>,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let email = email(&body.email)?;
	to_the_end(async move { accounts.ask_email(&session, &email).await }).await?;
	Ok(StatusCode::ACCEPTED)
}

async fn change_email(
	State(accounts): State<Accounts>,
	Body(body): Body<LinkToken>,
) -> Result<StatusCode, Failure> {
	accounts.change_email(&body.link).await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn people(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::GET, &headers).await?;
	let people = accounts.people(&session).await?;
	Ok(Json(
		json!({ "people": people, "moving_to": accounts.moving_to() }),
	))
}

async fn invite(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(body): Body<Invite>,
) -> Result<impl IntoResponse, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let (email, name) = (email(&body.email)?, name(&body.name)?);
	let link = to_the_end(async move { accounts.invite(&session, &email, &name).await }).await?;
	Ok((StatusCode::CREATED, Json(json!({ "link": link }))))
}

async fn history(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::GET, &headers).await?;
	Ok(Json(json!({ "events": accounts.history(&session).await? })))
}

async fn change_person(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	path: Id,
	Body(body): Body<Change>,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	accounts
		.change_person(&session, id(&path)?, body.change)
		.await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn send_link(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	path: Id,
) -> Result<impl IntoResponse, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let id = id(&path)?;
	let link = to_the_end(async move { accounts.send_link(&session, id).await }).await?;
	Ok((StatusCode::CREATED, Json(json!({ "link": link }))))
}

async fn finish_enrollment(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(answer): Body<Answer<RegisterPublicKeyCredential>>,
) -> Result<impl IntoResponse, Failure> {
	let token = accounts
		.finish_enrollment(answer.ceremony, &answer.credential, &headers)
		.await?;
	Ok(token.map_or_else(
		|| StatusCode::NO_CONTENT.into_response(),
		|token| signed_in(&token).into_response(),
	))
}

async fn start_check(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let asked = accounts.start_check(&session).await?;
	Ok(question(&asked))
}

async fn finish_check(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(answer): Body<Answer<PublicKeyCredential>>,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	accounts
		.finish_check(&session, answer.ceremony, &answer.credential)
		.await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn start_passkey(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(body): Body<Named>,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let asked = accounts.start_passkey(&session, name(&body.name)?).await?;
	Ok(question(&asked))
}

async fn finish_passkey(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(answer): Body<Answer<RegisterPublicKeyCredential>>,
) -> Result<impl IntoResponse, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let id = accounts
		.finish_passkey(&session, answer.ceremony, &answer.credential)
		.await?;
	Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

async fn remove_passkey(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	path: Id,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::DELETE, &headers).await?;
	accounts.remove_passkey(&session, id(&path)?).await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn end_session(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	path: Id,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::DELETE, &headers).await?;
	accounts.end_session(&session, Some(id(&path)?)).await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn sign_out(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<impl IntoResponse, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	accounts.end_session(&session, None).await?;
	Ok((
		StatusCode::NO_CONTENT,
		[(header::SET_COOKIE, set_cookie(None))],
	))
}

/// The collector that shows a code, so that the page can ask about it by name.
async fn waiting_collector(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(body): Body<Code>,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	let (name, is_known) = accounts.waiting_collector(&session, &body.code).await?;
	Ok(Json(json!({"name": name, "is_known": is_known})))
}

async fn answer_collector(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(body): Body<CodeAnswer>,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	accounts
		.answer_collector(&session, &body.code, body.approve)
		.await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn collectors(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
) -> Result<Json<Value>, Failure> {
	let session = accounts.session(&Method::GET, &headers).await?;
	Ok(Json(
		json!({"collectors": accounts.collectors(&session).await?}),
	))
}

async fn revoke_collector(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	path: Id,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::DELETE, &headers).await?;
	accounts.revoke_collector(&session, id(&path)?).await?;
	Ok(StatusCode::NO_CONTENT)
}

async fn answer_commander(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	path: Id,
	Body(body): Body<CommanderAnswer>,
) -> Result<StatusCode, Failure> {
	let session = accounts.session(&Method::POST, &headers).await?;
	accounts
		.answer_commander(&session, id(&path)?, &body.frontier_id, body.accept)
		.await?;
	Ok(StatusCode::NO_CONTENT)
}
