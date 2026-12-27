//! The bookmarks of whoever is signed in. The session says whose they are. A change also names
//! the account that it is meant for, and is refused if somebody else has signed in meanwhile.
//! Without accounts, the browser keeps them itself.
use super::{
	own::{Own, read, respond, signed_in},
	secured,
};
use crate::{Credential, http_boundary};
use axum::{
	Json, Router,
	body::Bytes,
	extract::DefaultBodyLimit,
	response::Response,
	routing::{get, post},
};
use edd_accounts::{Accounts, MOST_BOOKMARKS};
use serde_json::json;

pub(super) const PATH: &str = "/v1/dashboard/bookmarks";
/// A page that adds more sends it in several requests.
const MOST_BODY: usize = 1 << 20;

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

async fn list(own_request: Own) -> Response {
	if own_request.0.is_none() {
		return secured(Json(json!({"kept": "browser", "most": MOST_BOOKMARKS})));
	}
	respond(
		async {
			let (accounts, session) = signed_in(own_request)?;
			let bookmarks = accounts.bookmarks(&session).await?;
			Ok(Json(
				json!({"kept": "account", "account": session.account(), "most": MOST_BOOKMARKS, "bookmarks": bookmarks}),
			))
		}
		.await,
	)
}

async fn add(own_request: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = signed_in(own_request)?;
			let kept = accounts.add_bookmarks(&session, read(&body)?).await?;
			Ok(Json(json!({"bookmarks": kept})))
		}
		.await,
	)
}

async fn change(own_request: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = signed_in(own_request)?;
			let changed = accounts.change_bookmarks(&session, read(&body)?).await?;
			Ok(Json(json!({"bookmarks": changed})))
		}
		.await,
	)
}

async fn remove(own_request: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = signed_in(own_request)?;
			let removed = accounts.remove_bookmarks(&session, read(&body)?).await?;
			Ok(Json(json!({"bookmarks": removed})))
		}
		.await,
	)
}

#[cfg(test)]
mod tests;
