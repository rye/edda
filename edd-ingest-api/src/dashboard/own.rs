//! What bookmarks and colony plans share: requests about what belongs to one account alone.
use super::secured;
use axum::{
	Extension,
	body::Bytes,
	extract::State,
	response::{IntoResponse, Response},
};
use edd_accounts::{Accounts, Failure, Session};
use serde::de::DeserializeOwned;

/// The accounts, if the server has any, and who asks.
pub(super) type Own = (State<Option<Accounts>>, Option<Extension<Session>>);

pub(super) fn signed_in((State(accounts), session): Own) -> Result<(Accounts, Session), Failure> {
	let accounts = accounts.ok_or(Failure::NotFound)?;
	let Extension(session) = session.ok_or(Failure::SignedOut)?;
	Ok((accounts, session))
}

pub(super) fn read<T: DeserializeOwned>(body: &Bytes) -> Result<T, Failure> {
	serde_json::from_slice(body).map_err(|_withheld| Failure::Invalid)
}

pub(super) fn respond(answer: Result<impl IntoResponse, Failure>) -> Response {
	match answer {
		Ok(answer) => secured(answer),
		Err(refused) => secured(refused),
	}
}

#[cfg(test)]
pub(super) mod tests;
