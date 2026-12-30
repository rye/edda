//! Plans a Grand Tour for the time that a player has. See `docs/GRAND-TOUR.md`.
//!
//! A plan takes longer than a search, so it has a route and a place of its own: one at a
//! time, with one connection that no search waits for. When the client hangs up, the plan
//! ends with it.
use super::{
	Error, Galaxy, error,
	typed::{
		Choice, confirmed_system, connect_to, failure, named_place, no_start, read, system_context,
	},
};
use crate::{App, commanders, database::GalaxyReader, failure::Failure};
use axum::{
	Json, Router,
	body::Bytes,
	extract::{DefaultBodyLimit, Query, State},
	http::StatusCode,
	response::{IntoResponse, Response},
	routing::post,
};
use edd_commander_state::body_scans::BodyScans;
use edd_galaxy_search::{Done, MapSample, PaceSamples, TOUR_TIME, TourSearch, Traveler, plan_tour};
use serde_json::json;
use std::{collections::HashSet, time::Duration};

/// Bounds a whole plan, with the wait for a connection and for the journal.
const DEADLINE: Duration = Duration::from_secs(20);
const REQUEST_BYTES: usize = 8192;

pub(super) fn router(path: &str, galaxy: &Galaxy) -> Router {
	crate::http_boundary::protect_with_body_limit(
		Router::new()
			.route(path, post(plan))
			.layer(DefaultBodyLimit::max(REQUEST_BYTES)),
		galaxy.commanders.reader,
		REQUEST_BYTES,
	)
	.with_state(galaxy.clone())
}

async fn plan(
	State(galaxy): State<Galaxy>,
	Query(choice): Query<Choice>,
	body: Bytes,
) -> Result<Response, Error> {
	let request: TourSearch = read(&body)?;
	request.check().map_err(failure)?;
	let entry = galaxy.commanders.choose(choice.commander.as_deref())?;
	let (_place, reader) = match galaxy.reader.as_ref().map(GalaxyReader::for_tour) {
		Some(None) => return Err(error(StatusCode::SERVICE_UNAVAILABLE, "grand_tour_busy")),
		Some(Some((place, reader))) => (Some(place), Some(reader)),
		None => (None, None),
	};
	let planned = tokio::time::timeout(DEADLINE, find(reader.as_ref(), entry.app(), &request));
	let mut response = planned
		.await
		.map_err(|_elapsed| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout"))??;
	commanders::name(&mut response, &entry.id);
	Ok(response)
}

async fn find(
	reader: Option<&GalaxyReader>,
	commander: Result<&App, Failure>,
	request: &TourSearch,
) -> Result<Response, Error> {
	// All that is private is read before a galaxy connection is taken.
	let confirmed = if request.from_system.is_none() {
		Some(confirmed_system(commander).await?)
	} else {
		None
	};
	let known = match commander {
		Ok(commander) => traveler(commander).await,
		Err(failure) => Err(failure),
	};
	// With a start, a plan for somebody of whom nothing is known is better than none.
	let is_history_known = known.is_ok();
	let traveler = match known {
		Err(failure) if request.from_system.is_none() => return Err(failure.into()),
		known => known.unwrap_or_default(),
	};
	let mut db = connect_to(reader).await?;
	let (from, context) = match (&request.from_system, confirmed) {
		(Some(name), _) => {
			let place = named_place(&mut db, name).await?;
			(place, system_context(place, name))
		}
		(None, Some(confirmed)) => confirmed,
		(None, None) => return Err(no_start()),
	};
	let to = match &request.to_system {
		Some(name) => Some(named_place(&mut db, name).await?),
		None => None,
	};
	let tour = plan_tour(&mut db, request, from, to, traveler, TOUR_TIME).await;
	let mut answer = json!(tour.map_err(failure)?);
	answer["start_context"] = context;
	answer["is_history_known"] = json!(is_history_known);
	Ok(Json(answer).into_response())
}

/// How fast the commander is, and what is not new to them. It stays in this process.
async fn traveler(commander: &App) -> Result<Traveler, Failure> {
	commander
		.read_journal(|commander, _position| Ok(known(commander.body_scans())))
		.await
}

fn known(scans: &BodyScans) -> Traveler {
	let pace = scans.pace();
	let done = scans.done();
	// The database has no address that is larger.
	let system = |address: u64| i64::try_from(address).ok();
	let bodies = |bodies: HashSet<(u64, u64)>| -> HashSet<(i64, i64)> {
		let keys = bodies.into_iter();
		keys.filter_map(|(address, body)| system(address).zip(system(body)))
			.collect()
	};
	let maps = pace.maps.into_iter().map(|map| MapSample {
		distance_ls: map.distance_ls,
		seconds: map.seconds,
	});
	Traveler {
		pace: PaceSamples {
			jumps: pace.jumps.into(),
			finds: pace.finds.into(),
			maps: maps.collect(),
			landings: pace.landings.into(),
		},
		done: Done {
			bodies: bodies(done.bodies),
			systems: done.systems.into_iter().filter_map(system).collect(),
			walked: bodies(done.walked),
		},
	}
}

#[cfg(test)]
mod tests;
