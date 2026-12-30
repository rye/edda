//! Systems by name or area, for API readers and the dashboard.
use super::{
	Error, Galaxy, directory_unavailable, error,
	typed::{connect, refused},
};
use axum::{
	Json,
	extract::{Path, Query, State},
	http::StatusCode,
};
use edd_galaxy_model::address::SystemAddress;
use edd_galaxy_search::{
	DIRECTORY_TIME, Listed, Refused, SearchError, find_by_name, find_in_area, read_system,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DirectoryQuery {
	q: Option<String>,
	x0: Option<f64>,
	z0: Option<f64>,
	x1: Option<f64>,
	z1: Option<f64>,
	limit: Option<u32>,
}

enum Wanted {
	Name(String),
	Area([f64; 4]),
}

impl DirectoryQuery {
	fn wanted(self) -> Option<Wanted> {
		match (self.q, [self.x0, self.z0, self.x1, self.z1]) {
			(Some(q), [None, None, None, None]) => {
				let q = q.trim();
				(!q.is_empty() && q.len() <= 256 && !q.contains('\0'))
					.then(|| Wanted::Name(q.to_owned()))
			}
			(None, [Some(x0), Some(z0), Some(x1), Some(z1)]) => {
				let area = [x0, z0, x1, z1];
				(area.iter().all(|at| at.is_finite()) && x0 < x1 && z0 < z1)
					.then_some(Wanted::Area(area))
			}
			_ => None,
		}
	}
}

pub(super) async fn systems(
	State(state): State<Galaxy>,
	Query(query): Query<DirectoryQuery>,
) -> Result<Json<Listed>, Error> {
	let limit = query.limit.unwrap_or(50).min(50) as usize;
	if limit == 0 {
		return Err(error(StatusCode::BAD_REQUEST, "invalid_system_limit"));
	}
	let wanted = query
		.wanted()
		.ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid_system_query"))?;
	let mut db = connect(&state).await?;
	match wanted {
		Wanted::Name(prefix) => find_by_name(&mut db, &prefix, limit, DIRECTORY_TIME).await,
		Wanted::Area(area) => find_in_area(&mut db, area, limit, DIRECTORY_TIME).await,
	}
	.map(Json)
	.map_err(|error| match error {
		SearchError::Refused(Refused(detail)) => refused(&detail),
		SearchError::Execution(cause) => directory_unavailable(cause),
	})
}

/// One system with all its bodies and stations.
pub(super) async fn system(
	State(state): State<Galaxy>,
	Path(address): Path<u64>,
) -> Result<Json<Value>, Error> {
	let not_found = || error(StatusCode::NOT_FOUND, "system_not_found");
	// Numeric paths outside the system domain are absent, not malformed.
	let address = SystemAddress::new(address).ok_or_else(not_found)?;
	let mut db = connect(&state).await?;
	read_system(&mut db, address)
		.await
		.map_err(directory_unavailable)?
		.map(Json)
		.ok_or_else(not_found)
}
