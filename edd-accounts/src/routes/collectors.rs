//! What a collector asks before it has a credential: the two endpoints of the
//! OAuth 2.0 device authorization flow (RFC 8628). No browser calls them.
use super::BODY_TIMEOUT;
use crate::{
	database::NewCollector,
	device::{INTERVAL, LIFETIME, Refusal},
	failure::Failure,
	secret::TokenHash,
	service::Accounts,
};
use axum::{
	Form, Json, Router,
	extract::{DefaultBodyLimit, FromRequest, Request, State},
	http::{HeaderValue, StatusCode, header},
	response::{IntoResponse, Response},
	routing::post,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use tokio::time::timeout;
use uuid::Uuid;

/// The only client, which has no secret of its own.
const CLIENT: &str = "eddington-collector";
/// The only thing that a collector's credential allows.
const SCOPE: &str = "upload";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const MAX_BODY: usize = 4096;

pub(super) fn routes() -> Router<Accounts> {
	Router::new()
		.route("/v1/collector/pair", post(start))
		.route("/v1/collector/token", post(token))
		.layer(DefaultBodyLimit::max(MAX_BODY))
}

/// An error of RFC 6749, section 5.2, or RFC 8628, section 3.5.
struct OAuthError(StatusCode, &'static str);

const INVALID: OAuthError = OAuthError(StatusCode::BAD_REQUEST, "invalid_request");

impl From<Failure> for OAuthError {
	fn from(failure: Failure) -> Self {
		match failure {
			Failure::CollectorRefused => Refusal::Denied.into(),
			_ => Self(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable"),
		}
	}
}

impl From<Refusal> for OAuthError {
	fn from(refusal: Refusal) -> Self {
		let code = match refusal {
			Refusal::Pending => "authorization_pending",
			Refusal::SlowDown => "slow_down",
			Refusal::Denied => "access_denied",
			Refusal::Expired => "expired_token",
			Refusal::Unknown => "invalid_grant",
		};
		Self(StatusCode::BAD_REQUEST, code)
	}
}

impl IntoResponse for OAuthError {
	fn into_response(self) -> Response {
		no_store((self.0, Json(json!({ "error": self.1 }))))
	}
}

fn no_store(body: impl IntoResponse) -> Response {
	let mut response = body.into_response();
	response
		.headers_mut()
		.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
	response
}

/// A form whose errors don't repeat what was sent.
struct Fields<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Fields<T> {
	type Rejection = OAuthError;

	async fn from_request(req: Request, state: &S) -> Result<Self, OAuthError> {
		match timeout(BODY_TIMEOUT, Form::from_request(req, state)).await {
			Ok(Ok(Form(fields))) => Ok(Self(fields)),
			Ok(Err(_)) | Err(_) => Err(INVALID),
		}
	}
}

#[derive(Deserialize)]
struct Start {
	client_id: String,
	scope: Option<String>,
	/// The collector's ID, by which its user recognizes it.
	collector: String,
	installation: Uuid,
}

async fn start(
	State(accounts): State<Accounts>,
	Fields(asked): Fields<Start>,
) -> Result<Response, OAuthError> {
	if asked.client_id != CLIENT {
		return Err(OAuthError(StatusCode::BAD_REQUEST, "invalid_client"));
	}
	if asked.scope.is_some_and(|scope| scope != SCOPE) {
		return Err(OAuthError(StatusCode::BAD_REQUEST, "invalid_scope"));
	}
	let name = asked.collector;
	if !(1..=128).contains(&name.len()) || name.chars().any(char::is_control) {
		return Err(INVALID);
	}
	let started = accounts
		.start_pairing(NewCollector {
			installation: asked.installation,
			name,
		})?
		.ok_or(OAuthError(
			StatusCode::TOO_MANY_REQUESTS,
			"temporarily_unavailable",
		))?;
	let (page, code) = (accounts.pairing_page(), started.code.shown());
	Ok(no_store(Json(json!({
		"device_code": started.device.expose(),
		"user_code": code,
		"verification_uri": page,
		// No address with the code in it: whoever approves has to type what their own
		// collector shows, and can't just follow somebody's link.
		"expires_in": LIFETIME.as_secs(),
		"interval": INTERVAL.as_secs(),
	}))))
}

#[derive(Deserialize)]
struct Ask {
	grant_type: String,
	device_code: String,
	client_id: String,
}

async fn token(
	State(accounts): State<Accounts>,
	Fields(asked): Fields<Ask>,
) -> Result<Response, OAuthError> {
	if asked.grant_type != GRANT {
		return Err(OAuthError(
			StatusCode::BAD_REQUEST,
			"unsupported_grant_type",
		));
	}
	if asked.client_id != CLIENT {
		return Err(OAuthError(StatusCode::BAD_REQUEST, "invalid_client"));
	}
	let device = TokenHash::of(&asked.device_code).ok_or(Refusal::Unknown)?;
	// Finishes even if the collector hangs up, so that no approval gets lost halfway.
	let finished = tokio::spawn(async move { accounts.finish_pairing(device).await });
	let token = finished.await.unwrap_or(Err(Failure::Unavailable))??;
	Ok(no_store(Json(json!({
		"access_token": token.expose(),
		"token_type": "Bearer",
		"scope": SCOPE,
	}))))
}
