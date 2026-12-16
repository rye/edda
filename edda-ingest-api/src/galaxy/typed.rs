//! Searches in the typed `galaxy` tables, for API readers and the dashboard.
use super::{DEADLINE, Error, Galaxy, error, query_failure, resolve_center};
use axum::{
	Json,
	extract::{Path, State},
	http::StatusCode,
};
use edda_galaxy_search::{
	self as search, Around, DEFAULT_RADIUS, DEFAULT_TIME, HistorySearch, Near, Refused,
	StationRead, SystemRead, SystemSearch, WHOLE_GALAXY, is_ready,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{Postgres, pool::PoolConnection};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Terms {
	vocabulary: String,
}

pub(super) async fn find(
	State(state): State<Galaxy>,
	Path(kind): Path<String>,
	body: axum::body::Bytes,
) -> Result<Json<Value>, Error> {
	tokio::time::timeout(DEADLINE, answer(state, &kind, &body))
		.await
		.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "galaxy_query_timeout"))?
}

async fn answer(state: Galaxy, kind: &str, body: &[u8]) -> Result<Json<Value>, Error> {
	macro_rules! around {
		($find:path) => {{
			let mut start = Start::new(&state, body).await?;
			let found = $find(&mut start.db, &start.filter, &start.near, DEFAULT_TIME).await;
			start.answer(found)
		}};
	}
	match kind {
		"systems" => {
			let mut start = Start::<SystemSearch>::new(&state, body).await?;
			if start.filter.name_prefix.is_some() && !start.has_radius {
				start.near.radius_ly = WHOLE_GALAXY;
			}
			let found =
				search::find_systems(&mut start.db, &start.filter, &start.near, DEFAULT_TIME);
			let found = found.await;
			start.answer(found)
		}
		"bodies" => around!(search::find_bodies),
		"stations" => around!(search::find_stations),
		"markets" => around!(search::find_markets),
		"trades" => around!(search::find_trades),
		"hotspots" => around!(search::find_hotspots),
		"materials" => around!(search::find_materials),
		"carrier-materials" => around!(search::find_carrier_materials),
		"changes" => around!(search::find_changes),
		"read-systems" => {
			let request: SystemRead = read(body)?;
			let systems = search::read_systems(&mut *connect(&state).await?, &request).await;
			Ok(Json(
				json!({"systems": systems.map_err(|error| failure(&error))?}),
			))
		}
		"read-station" => {
			let request: StationRead = read(body)?;
			let station = search::read_station(&mut *connect(&state).await?, &request).await;
			Ok(Json(
				json!({"station": station.map_err(|error| failure(&error))?}),
			))
		}
		"history" => {
			let request: HistorySearch = read(body)?;
			let history = search::read_history(&mut *connect(&state).await?, &request).await;
			Ok(Json(
				json!({"history": history.map_err(|error| failure(&error))?}),
			))
		}
		"terms" => {
			let request: Terms = read(body)?;
			let terms = search::list_terms(&mut *connect(&state).await?, &request.vocabulary).await;
			Ok(Json(
				json!({"terms": terms.map_err(|error| failure(&error))?}),
			))
		}
		_ => Err(error(StatusCode::NOT_FOUND, "no_such_search")),
	}
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
	serde_json::from_slice(body).map_err(|error| refused(&error.to_string()))
}

/// Unlike other codes this one comes with a text, because it says what the
/// request has to look like.
fn refused(detail: &str) -> Error {
	(
		StatusCode::BAD_REQUEST,
		Json(json!({"error": "refused", "detail": detail})),
	)
}

fn failure(failure: &anyhow::Error) -> Error {
	match failure.downcast_ref::<Refused>() {
		Some(Refused(detail)) => refused(detail),
		None => query_failure(failure),
	}
}

/// A connection to a database that has the typed tables.
pub(super) async fn connect(state: &Galaxy) -> Result<PoolConnection<Postgres>, Error> {
	let unavailable = || error(StatusCode::SERVICE_UNAVAILABLE, "typed_galaxy_unavailable");
	let pool = state.pool.as_ref().ok_or_else(unavailable)?;
	let mut db = pool
		.acquire()
		.await
		.map_err(|error| query_failure(&error.into()))?;
	if is_ready(&mut db).await.map_err(|error| failure(&error))? {
		Ok(db)
	} else {
		Err(unavailable())
	}
}

/// A search near a place, ready to run.
struct Start<T> {
	db: PoolConnection<Postgres>,
	near: Near,
	/// Whether the request says how far to look.
	has_radius: bool,
	context: Value,
	filter: T,
}

impl<T: DeserializeOwned + Default> Start<T> {
	/// Finds the place that the request names.
	async fn new(state: &Galaxy, body: &[u8]) -> Result<Self, Error> {
		let request: Around<T> = read(body)?;
		if request.center.is_some() && request.near_system.is_some() {
			return Err(refused("give either center or near_system"));
		}
		let mut db = connect(state).await?;
		let (center, context) = if let Some(name) = &request.near_system {
			let place = search::locate(&mut db, name)
				.await
				.map_err(|error| failure(&error))?
				.ok_or_else(|| refused(&format!("unknown system {name:?}")))?;
			(
				place.position_ly,
				json!({"kind": "system", "address": place.address.to_string(), "system": name}),
			)
		} else {
			resolve_center(state, request.center).await?
		};
		Ok(Self {
			db,
			near: Near {
				center,
				radius_ly: request.radius_ly.unwrap_or(DEFAULT_RADIUS),
				limit: request.limit,
			},
			has_radius: request.radius_ly.is_some(),
			context,
			filter: request.filter,
		})
	}

	fn answer(self, found: anyhow::Result<impl Serialize>) -> Result<Json<Value>, Error> {
		let found = found.map_err(|error| failure(&error))?;
		let mut answer = serde_json::to_value(found)
			.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "encoding_failed"))?;
		answer["center_ly"] = json!(self.near.center);
		answer["center_context"] = self.context;
		Ok(Json(answer))
	}
}

#[cfg(test)]
mod tests;
