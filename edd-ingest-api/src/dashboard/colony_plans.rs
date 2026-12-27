//! The colony plans of whoever is signed in. As with bookmarks, a change names the account that
//! it is meant for. It also names the revision that it is based on, so that two tabs or devices
//! can't overwrite each other's work. Without accounts, the browser keeps the plans itself.
use super::own::{Own, read, respond, signed_in};
use crate::{Credential, http_boundary};
use axum::{
	Json, Router,
	body::Bytes,
	extract::DefaultBodyLimit,
	http::StatusCode,
	response::{IntoResponse, Response},
	routing::{get, post, put},
};
use edd_accounts::{Accounts, MOST_COLONY_PLANS, MOST_PLAN_BYTES, Saved};
use serde_json::json;

pub(super) const PATH: &str = "/v1/dashboard/colony-plans";
/// One plan, and whose it is.
const MOST_BODY: usize = MOST_PLAN_BYTES + 1024;

/// Reads have places of their own, so that a slow change keeps nobody from them.
pub(super) fn router(reader: Credential, accounts: Option<Accounts>) -> Router {
	let reads = Router::new().route(PATH, get(list));
	let changes = Router::new()
		.route(PATH, put(save))
		.route(&format!("{PATH}/remove"), post(remove))
		.layer(DefaultBodyLimit::max(MOST_BODY));
	http_boundary::protect_with_body_limit(reads, reader, 0)
		.merge(http_boundary::protect_with_body_limit(
			changes, reader, MOST_BODY,
		))
		.with_state(accounts)
}

async fn list(own: Own) -> Response {
	respond(
		async {
			if own.0.is_none() {
				return Ok(Json(json!({"kept": "browser", "most": MOST_COLONY_PLANS})));
			}
			let (accounts, session) = signed_in(own)?;
			let plans = accounts.colony_plans(&session).await?;
			Ok(Json(
				json!({"kept": "account", "account": session.account(), "most": MOST_COLONY_PLANS, "plans": plans}),
			))
		}
		.await,
	)
}

fn answer(saved: Saved) -> Response {
	match saved {
		Saved::Yes => Json(json!({})).into_response(),
		Saved::ChangedElsewhere(now) => (
			StatusCode::CONFLICT,
			Json(json!({"error": "changed_elsewhere", "now": now})),
		)
			.into_response(),
	}
}

async fn save(own: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = signed_in(own)?;
			let saved = accounts.save_colony_plan(&session, read(&body)?).await?;
			Ok(answer(saved))
		}
		.await,
	)
}

async fn remove(own: Own, body: Bytes) -> Response {
	respond(
		async {
			let (accounts, session) = signed_in(own)?;
			let removed = accounts.remove_colony_plan(&session, read(&body)?).await?;
			Ok(answer(removed))
		}
		.await,
	)
}

#[cfg(test)]
mod tests;
