//! A few facts about many systems, for annotating routes.
use super::{Error, Galaxy, directory_unavailable, error, typed::connect};
use axum::{
	body::Bytes,
	extract::State,
	http::{StatusCode, header},
	response::{IntoResponse, Response},
};
use edda_galaxy_search::{BatchRead, DEFAULT_TIME, read_batch};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::collections::HashSet;

pub(super) const REQUEST_BYTES: usize = 8192;
const RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_ADDRESSES: usize = 256;

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Include {
	BodySignals,
	HighValueBodies,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
	addresses: Vec<String>,
	#[serde(default)]
	include: HashSet<Include>,
}

impl Request {
	fn parse(body: &[u8]) -> Option<Self> {
		let mut request: Self = serde_json::from_slice(body).ok()?;
		if !(1..=MAX_ADDRESSES).contains(&request.addresses.len()) {
			return None;
		}
		let mut unique = HashSet::new();
		for address in &mut request.addresses {
			if !address.bytes().all(|byte| byte.is_ascii_digit()) {
				return None;
			}
			let number: u64 = address.parse().ok()?;
			if !unique.insert(number) {
				return None;
			}
			*address = number.to_string();
		}
		Some(request)
	}
}

fn response_too_large() -> Error {
	error(
		StatusCode::UNPROCESSABLE_ENTITY,
		"galaxy_batch_response_too_large",
	)
}

async fn read(db: &mut PgConnection, request: Request) -> Result<Value, Error> {
	let batch = BatchRead {
		// No system has an address that the column can't hold.
		addresses: request
			.addresses
			.iter()
			.filter_map(|address| address.parse().ok())
			.collect(),
		body_signals: request.include.contains(&Include::BodySignals),
		high_value_bodies: request.include.contains(&Include::HighValueBodies),
	};
	let mut found = read_batch(db, &batch, RESPONSE_BYTES)
		.await
		.map_err(|_| directory_unavailable())?
		.ok_or_else(response_too_large)?;
	let systems: Vec<_> = request
		.addresses
		.into_iter()
		.map(|address| {
			let system = address.parse().ok().and_then(|at: i64| found.remove(&at));
			let status = if system.is_some() { "found" } else { "unknown" };
			let mut system = system.unwrap_or_default();
			system.insert("address".into(), json!(address));
			system.insert("status".into(), json!(status));
			system
		})
		.collect();
	Ok(json!({ "systems": systems }))
}

pub(super) async fn batch(State(state): State<Galaxy>, body: Bytes) -> Result<Response, Error> {
	let request = Request::parse(&body)
		.ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid_galaxy_batch"))?;
	let mut db = connect(&state).await?;
	// Every part of the answer is from one moment.
	let mut tx = db
		.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.await
		.map_err(|_| directory_unavailable())?;
	sqlx::query("SELECT set_config('statement_timeout', $1, true)")
		.bind(DEFAULT_TIME.as_millis().to_string())
		.execute(&mut *tx)
		.await
		.map_err(|_| directory_unavailable())?;
	let result = read(&mut tx, request).await?;
	tx.commit().await.map_err(|_| directory_unavailable())?;
	let body = serde_json::to_vec(&result).map_err(|_| directory_unavailable())?;
	if body.len() > RESPONSE_BYTES {
		return Err(response_too_large());
	}
	Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

#[cfg(test)]
mod tests;
