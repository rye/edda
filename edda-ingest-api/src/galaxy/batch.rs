//! Bounded, projection-only reads for annotating routes.
use super::{Error, Galaxy, configure_directory_transaction, directory_unavailable, error};
use axum::{
	body::Bytes,
	extract::State,
	http::{StatusCode, header},
	response::{IntoResponse, Response},
};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::{HashMap, HashSet};

pub(super) const REQUEST_BYTES: usize = 8192;
const RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_ADDRESSES: usize = 256;

// Keep the indexed entity keys on the left of the text comparisons. Limit
// what crosses the database connection even when a single projection is huge.
macro_rules! bounded_rows {
	($query:expr) => {
		concat!(
			"SELECT address, CASE WHEN octet_length(payload) <= $2 THEN payload END FROM (",
			$query,
			") AS projected(address, payload)"
		)
	};
}

const SYSTEMS: &str = bounded_rows!(
	"SELECT key, jsonb_build_object(
		'name',data->'name','coords',data->'coords',
		'mainStarClass',data->'mainStarClass','bodyCount',data->'bodyCount',
		'observed_at',least(
			provenance->'v'->coalesce((provenance->'x'->>'name')::int,0)->>0,
			CASE WHEN data ? 'coords' THEN
				provenance->'v'->coalesce((provenance->'x'->>'coords')::int,0)->>0
			END
		)
	)::text FROM edda_galaxy.entity
	WHERE world='live' AND kind='system' AND key=ANY($1)"
);
// Keep the station lookup correlated so the planner probes the address index
// for each system instead of scanning the station partition of the primary key.
const STATIONS: &str = bounded_rows!(
	"SELECT requested.address,jsonb_build_object(
		'name',data->'name','type',data->'type','landingPads',data->'landingPads',
		'services',data->'services','distanceToArrival',data->'distanceToArrival',
		'padInferredFromType',data->'padInferredFromType'
	)::text FROM unnest($1::text[]) AS requested(address)
	CROSS JOIN LATERAL (
		SELECT key,data FROM edda_galaxy.entity
		WHERE world='live' AND kind='station'
			AND (data->'position'->>'systemAddress')=requested.address
		OFFSET 0
	) AS station
	ORDER BY station.key"
);

const BODY_SIGNALS: &str = bounded_rows!(
	"SELECT requested.address,to_jsonb(signal)::text
	FROM unnest($1::text[]) AS requested(address)
	CROSS JOIN LATERAL (
		SELECT * FROM edda_galaxy.body_signal
		WHERE system_address=requested.address OFFSET 0
	) AS signal
	ORDER BY requested.address, signal.body_id"
);

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Include {
	BodySignals,
	HighValueBodies,
}

macro_rules! facet_rows {
	($table:literal) => {
		bounded_rows!(concat!(
			"SELECT requested.address,to_jsonb(facet)::text FROM unnest($1::text[]) AS requested(address)
			JOIN ", $table, " AS facet ON facet.system_address =
				(jsonb_populate_record(NULL::", $table, ",
					jsonb_build_object('system_address',requested.address))).system_address
			ORDER BY requested.address, facet.body_id, to_jsonb(facet)"
		))
	};
}

impl Include {
	fn contract(self) -> (&'static str, &'static str, &'static str) {
		match self {
			Self::BodySignals => ("body_signals", "edda_galaxy.body_signal", BODY_SIGNALS),
			Self::HighValueBodies => (
				"high_value_bodies",
				"edda_galaxy.body_value",
				facet_rows!("edda_galaxy.body_value"),
			),
		}
	}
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

async fn read_rows(
	db: &mut PgConnection,
	query: &str,
	addresses: &[String],
	budget: &mut usize,
	mut append: impl FnMut(String, Value),
) -> Result<(), Error> {
	let mut rows = sqlx::query_as::<_, (String, Option<String>)>(query)
		.bind(addresses)
		.bind(i32::try_from(RESPONSE_BYTES).unwrap())
		.fetch(db);
	while let Some((address, payload)) =
		rows.try_next().await.map_err(|_| directory_unavailable())?
	{
		let payload = payload.ok_or_else(response_too_large)?;
		*budget = budget
			.checked_sub(payload.len())
			.ok_or_else(response_too_large)?;
		let mut value: Value =
			serde_json::from_str(&payload).map_err(|_| directory_unavailable())?;
		if let Some(object) = value.as_object_mut() {
			object.retain(|_, field| !field.is_null());
		}
		append(address, value);
	}
	Ok(())
}

async fn read_batch(db: &mut PgConnection, request: Request) -> Result<Value, Error> {
	let mut systems = HashMap::new();
	let mut budget = RESPONSE_BYTES;
	read_rows(
		db,
		SYSTEMS,
		&request.addresses,
		&mut budget,
		|address, mut system| {
			system["address"] = json!(address);
			system["status"] = json!("found");
			system["stations"] = json!([]);
			systems.insert(address, system);
		},
	)
	.await?;

	let known: Vec<_> = request
		.addresses
		.iter()
		.filter(|a| systems.contains_key(*a))
		.cloned()
		.collect();
	read_rows(db, STATIONS, &known, &mut budget, |address, station| {
		systems.get_mut(&address).unwrap()["stations"]
			.as_array_mut()
			.unwrap()
			.push(station);
	})
	.await?;

	let mut includes = json!({});
	for include in request.include {
		let (name, table, query) = include.contract();
		let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
			.bind(table)
			.fetch_one(&mut *db)
			.await
			.map_err(|_| directory_unavailable())?;
		includes[name] = json!(if exists { "available" } else { "unavailable" });
		if exists {
			for system in systems.values_mut() {
				system[name] = json!([]);
			}
			read_rows(db, query, &known, &mut budget, |address, mut facet| {
				// The enclosing system already carries the lossless address.
				facet.as_object_mut().unwrap().remove("system_address");
				systems.get_mut(&address).unwrap()[name]
					.as_array_mut()
					.unwrap()
					.push(facet);
			})
			.await?;
		}
	}
	let systems: Vec<_> = request
		.addresses
		.into_iter()
		.map(|address| {
			systems
				.remove(&address)
				.unwrap_or_else(|| json!({"address": address, "status": "unknown"}))
		})
		.collect();
	Ok(json!({ "systems": systems, "includes": includes }))
}

pub(super) async fn batch(State(state): State<Galaxy>, body: Bytes) -> Result<Response, Error> {
	let request = Request::parse(&body)
		.ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid_galaxy_batch"))?;
	let pool = state.pool.as_ref().ok_or_else(directory_unavailable)?;
	let mut tx = pool
		.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.await
		.map_err(|_| directory_unavailable())?;
	configure_directory_transaction(&mut tx).await?;
	let result = read_batch(&mut tx, request).await?;
	tx.commit().await.map_err(|_| directory_unavailable())?;
	let body = serde_json::to_vec(&result).map_err(|_| directory_unavailable())?;
	if body.len() > RESPONSE_BYTES {
		return Err(response_too_large());
	}
	Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

#[cfg(test)]
mod tests;
