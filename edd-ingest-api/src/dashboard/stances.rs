//! Whom a commander supports or opposes, for whoever is signed in. Like
//! [bookmarks](super::bookmarks), the list is the account's own and a change names the account.
//! It also belongs to one commander. Without accounts, the browser keeps it itself.
use super::{
	own::{read, respond},
	secured,
};
use crate::{commanders::Commanders, http_boundary, routes::HttpError};
use axum::{
	Extension, Json, Router,
	body::Bytes,
	extract::{DefaultBodyLimit, Query, State},
	response::Response,
	routing::{get, patch},
};
use edd_accounts::{Accounts, Failure, MOST_STANCES, Session, StanceChanges};
use serde::Deserialize;
use serde_json::json;

pub(super) const PATH: &str = "/v1/dashboard/stances";
/// Enough for every name that a list may have.
const MOST_BODY: usize = 256 << 10;

type Own = (
	State<(Option<Accounts>, Commanders)>,
	Option<Extension<Session>>,
);

/// Reads have places of their own, so that a slow change keeps nobody from them.
pub(super) fn router(commanders: &Commanders, accounts: Option<Accounts>) -> Router {
	let reader = commanders.reader;
	let changes = Router::new()
		.route(PATH, patch(change))
		.layer(DefaultBodyLimit::max(MOST_BODY));
	http_boundary::protect_with_body_limit(Router::new().route(PATH, get(list)), reader, 0)
		.merge(http_boundary::protect_with_body_limit(
			changes, reader, MOST_BODY,
		))
		.with_state((accounts, commanders.clone()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
	/// Only a list of several commanders needs it.
	commander: Option<String>,
}

async fn list(
	(State((accounts, commanders)), session): Own,
	Query(choice): Query<Choice>,
) -> Response {
	let commander = match commanders.choose(choice.commander.as_deref()) {
		Ok(entry) => entry.id.clone(),
		Err(refused) => return secured(HttpError::from(refused)),
	};
	let Some(accounts) = accounts else {
		return secured(Json(
			json!({"kept": "browser", "commander": commander, "most": MOST_STANCES}),
		));
	};
	respond(
		async {
			let Extension(session) = session.ok_or(Failure::SignedOut)?;
			let stances = accounts.stances(&session, commander.as_str()).await?;
			Ok(Json(
				json!({"kept": "account", "account": session.account(), "commander": commander, "most": MOST_STANCES, "stances": stances}),
			))
		}
		.await,
	)
}

async fn change((State((accounts, commanders)), session): Own, body: Bytes) -> Response {
	let changes: StanceChanges = match read(&body) {
		Ok(changes) => changes,
		Err(refused) => return respond(Err::<(), _>(refused)),
	};
	if let Err(refused) = commanders.choose(Some(&changes.commander)) {
		return secured(HttpError::from(refused));
	}
	respond(
		async {
			let accounts = accounts.ok_or(Failure::NotFound)?;
			let Extension(session) = session.ok_or(Failure::SignedOut)?;
			let stances = accounts.change_stances(&session, changes).await?;
			Ok(Json(json!({"stances": stances})))
		}
		.await,
	)
}

#[cfg(test)]
mod tests;
