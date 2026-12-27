//! The bookmarks of whoever is signed in. The session says whose they are, and no request can
//! name another account. Without accounts, the browser keeps them itself.
use super::secured;
use crate::{Credential, http_boundary};
use axum::{
	Extension, Json, Router,
	body::Bytes,
	extract::{DefaultBodyLimit, State},
	http::StatusCode,
	response::{IntoResponse, Response},
	routing::{get, post},
};
use edd_accounts::{Accounts, Failure, MOST_BOOKMARKS, NewBookmark, Session};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

pub(super) const PATH: &str = "/v1/dashboard/bookmarks";
/// Enough for as many as an account may keep, which come back at once if somebody takes back
/// that they were removed.
const MOST_BODY: usize = 1 << 20;

type Own = (State<Option<Accounts>>, Option<Extension<Session>>);

/// Reads have places of their own, so that a slow change keeps nobody from them.
pub(super) fn router(reader: Credential, accounts: Option<Accounts>) -> Router {
	let reads = Router::new().route(PATH, get(list));
	let changes = Router::new()
		.route(PATH, post(add).patch(change))
		.route(&format!("{PATH}/remove"), post(remove))
		.layer(DefaultBodyLimit::max(MOST_BODY));
	http_boundary::protect_with_body_limit(reads, reader, 0)
		.merge(http_boundary::protect_with_body_limit(
			changes, reader, MOST_BODY,
		))
		.with_state(accounts)
}

/// Whose bookmarks a request is about.
fn own((State(accounts), session): Own) -> Result<(Accounts, Session), Failure> {
	let accounts = accounts.ok_or(Failure::NotFound)?;
	let Extension(session) = session.ok_or(Failure::SignedOut)?;
	Ok((accounts, session))
}

fn read<T: DeserializeOwned>(body: &Bytes) -> Result<T, Failure> {
	serde_json::from_slice(body).map_err(|_withheld| Failure::Invalid)
}

fn respond(answer: Result<impl IntoResponse, Failure>) -> Response {
	match answer {
		Ok(answer) => secured(answer),
		Err(refused) => secured(refused),
	}
}

async fn list(own_request: Own) -> Response {
	if own_request.0.is_none() {
		return secured(Json(json!({"kept": "browser", "most": MOST_BOOKMARKS})));
	}
	respond(
		async {
			let (accounts, session) = own(own_request)?;
			let bookmarks = accounts.bookmarks(&session).await?;
			Ok(Json(
				json!({"kept": "account", "most": MOST_BOOKMARKS, "bookmarks": bookmarks}),
			))
		}
		.await,
	)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
	bookmarks: Vec<NewBookmark>,
}

async fn add(own_request: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = own(own_request)?;
			let new: New = read(&body)?;
			let kept = accounts.add_bookmarks(&session, new.bookmarks).await?;
			Ok(Json(json!({"bookmarks": kept})))
		}
		.await,
	)
}

async fn change(own_request: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = own(own_request)?;
			let changed = accounts.change_bookmarks(&session, read(&body)?).await?;
			Ok(Json(json!({"bookmarks": changed})))
		}
		.await,
	)
}

async fn remove(own_request: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = own(own_request)?;
			accounts.remove_bookmarks(&session, read(&body)?).await?;
			Ok(StatusCode::NO_CONTENT)
		}
		.await,
	)
}

#[cfg(test)]
mod tests;
