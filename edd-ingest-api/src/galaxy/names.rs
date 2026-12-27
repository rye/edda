//! Stations and bodies by the start of their name, for the dashboard's search bar.
use super::{
	Error, Galaxy,
	typed::{connect, failure, read},
};
use axum::{Json, body::Bytes, extract::State};
use edd_galaxy_search::{DIRECTORY_TIME, Named, find_names};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameQuery {
	prefix: String,
	#[serde(default = "default_limit")]
	limit: usize,
}

const fn default_limit() -> usize {
	8
}

/// Public facts only: nothing here depends on the commander.
pub(super) async fn names(State(state): State<Galaxy>, body: Bytes) -> Result<Json<Named>, Error> {
	let NameQuery { prefix, limit } = read(&body)?;
	let mut db = connect(&state).await?;
	find_names(&mut db, &prefix, limit, DIRECTORY_TIME)
		.await
		.map(Json)
		.map_err(|error| failure(&error))
}
