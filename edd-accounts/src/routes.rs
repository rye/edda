//! `/v1/account`: signing in and managing one's own account.
use crate::{
	failure::Failure,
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

/// Passkey answers are a few kilobytes at most.
const MAX_BODY: usize = 64 * 1024;
/// Anyone can send a body, and each one holds a connection until it is complete.
const BODY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_NAME: usize = 64;

impl Accounts {
	pub fn routes(&self) -> Router {
		Router::new()
			.route("/v1/account", get(overview))
			.route("/v1/account/session", get(session))
			.route("/v1/account/sign-in/start", post(start_sign_in))
			.route("/v1/account/sign-in/finish", post(finish_sign_in))
			.route("/v1/account/enroll/start", post(start_enrollment))
			.route("/v1/account/enroll/finish", post(finish_enrollment))
			.route("/v1/account/verify/start", post(start_check))
			.route("/v1/account/verify/finish", post(finish_check))
			.route("/v1/account/passkeys/start", post(start_passkey))
			.route("/v1/account/passkeys/finish", post(finish_passkey))
			.route("/v1/account/passkeys/{id}", delete(remove_passkey))
			.route("/v1/account/sessions/{id}", delete(end_session))
			.route("/v1/account/sign-out", post(sign_out))
			.layer(DefaultBodyLimit::max(MAX_BODY))
			.layer(middleware::from_fn_with_state(self.clone(), guard))
			.with_state(self.clone())
	}
}

/// Refuses other sites before anything else happens, also for routes that need no session.
async fn guard(State(accounts): State<Accounts>, request: Request, next: Next) -> Response {
	if !accounts.permits(request.method(), request.headers()) {
		return Failure::WrongOrigin.into_response();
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

	async fn from_request(request: Request, state: &S) -> Result<Self, Failure> {
		match timeout(BODY_TIMEOUT, Json::from_request(request, state)).await {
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
struct Named {
	name: String,
}

/// The name of a passkey, as its owner will recognize it.
fn name(text: &str) -> Result<String, Failure> {
	let text = text.trim();
	if text.is_empty() || text.chars().count() > MAX_NAME || text.chars().any(char::is_control) {
		return Err(Failure::Invalid);
	}
	Ok(text.to_owned())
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
		"session": overview.session.id,
		"recently_verified": overview.session.is_recent,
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

async fn start_sign_in(State(accounts): State<Accounts>) -> Result<Json<Value>, Failure> {
	accounts.start_sign_in().map(|asked| question(&asked))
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
	Body(body): Body<Enrollment>,
) -> Result<Json<Value>, Failure> {
	let (question, email) = accounts
		.start_enrollment(&body.link, name(&body.name)?)
		.await?;
	Ok(Json(json!({
		"ceremony": question.ceremony, "options": question.options, "email": email,
	})))
}

async fn finish_enrollment(
	State(accounts): State<Accounts>,
	headers: HeaderMap,
	Body(answer): Body<Answer<RegisterPublicKeyCredential>>,
) -> Result<impl IntoResponse, Failure> {
	let token = accounts
		.finish_enrollment(answer.ceremony, &answer.credential, &headers)
		.await?;
	Ok(signed_in(&token))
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
