//! Everything about one system or station, and systems by name.
use crate::{
	SearchError, StationFacts, StationId, body, measure, refuse, refuse_unless,
	station::{self, Shape},
	system,
	terms::name_of,
};
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::SystemAddress,
	names::address_of,
	report::{MATERIALS, Source},
	vocabulary::{BODY_SIGNAL, LUMINOSITY},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use std::fmt::Write;

/// Systems that one request may name.
const MOST_SYSTEMS: usize = 100;
/// Bodies and stations of a system in one answer. An address has room for 512
/// bodies, so only stations and carriers can be more.
const MOST_PARTS: u16 = 1000;

/// Which systems, and how much about them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SystemRead {
	/// Names in any letter case, or addresses as decimal strings. Up to 100, for
	/// example the stops of a route.
	pub systems: Vec<String>,
	/// With every body, ring, signal and organism.
	pub bodies: bool,
	/// With every station, settlement and carrier.
	pub stations: bool,
	/// How many bodies and stations of each system to skip, for the next page.
	pub offset: u16,
	/// Most bodies and most stations of each system, 1 to 1000, 40 if left out.
	/// `known_bodies` and `known_stations` say how many there are.
	pub limit: Option<u16>,
}

/// The address and position of a system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
	/// The system-only address, never a station ID or a body address.
	pub address: SystemAddress,
	pub position_ly: [f64; 3],
}

impl Place {
	/// The place in the `system` object of a search row without a type.
	///
	/// # Errors
	/// Returns an error if the object lacks a valid address or position. The query
	/// always gives both, so a caller cannot go on with a made-up place.
	pub(crate) fn of_row(system: &Value) -> Result<Self> {
		let address = system["address"]
			.as_str()
			.and_then(|address| address.parse().ok())
			.and_then(SystemAddress::new)
			.context("invalid system address in search row")?;
		let position_ly = <[f64; 3]>::deserialize(&system["position_ly"])
			.context("invalid system position in search row")?;
		Ok(Self {
			address,
			position_ly,
		})
	}
}

/// Finds a system by its name in any letter case or its address.
///
/// # Errors
/// Returns [`SearchError::Execution`] if the database fails or a matching row has an
/// invalid address. An unknown system is no error.
pub async fn locate(db: &mut PgConnection, system: &str) -> Result<Option<Place>, SearchError> {
	let name = system.trim();
	// A generated name spells its address.
	let address = name
		.parse::<i64>()
		.ok()
		.and_then(SystemAddress::from_i64)
		.or_else(|| address_of(name));
	let mut addressed = None;
	if let Some(address) = address {
		let measured = measure::statement();
		let found: Option<(i64, f32, f32, f32, bool)> = sqlx::query_as(
			"SELECT address, x, y, z, address::text = $2
				OR lower(galaxy.system_name(address, region, name)) = lower($2)
			FROM galaxy.system WHERE address = $1",
		)
		.bind(address.to_i64())
		.bind(name)
		.fetch_optional(&mut *db)
		.await?;
		drop(measured);
		if let Some((address, x, y, z, is_it)) = found {
			addressed = Some((address, x, y, z));
			if is_it {
				return Ok(Some(at(address, x, y, z)?));
			}
		}
	}
	// Two systems can have one name. The busier one is the likelier meaning.
	let _measured = measure::statement();
	let named: Option<(i64, f32, f32, f32)> = sqlx::query_as(
		"SELECT address, x, y, z FROM galaxy.system WHERE lower(name) = lower($1)
		ORDER BY population DESC NULLS LAST, address LIMIT 1",
	)
	.bind(name)
	.fetch_optional(db)
	.await?;
	// Somebody can also call a system by the name that the game would have made.
	Ok(named
		.or(addressed)
		.map(|(address, x, y, z)| at(address, x, y, z))
		.transpose()?)
}

/// Decode a system row without interpreting body bits as part of its identity.
pub(crate) fn at(address: i64, x: f32, y: f32, z: f32) -> Result<Place> {
	Ok(Place {
		address: SystemAddress::from_i64(address).context("invalid stored system address")?,
		position_ly: [x, y, z].map(f64::from),
	})
}

/// Finds where systems are that a message names.
///
/// A system counts only if it has exactly that name, and the address if the message gives
/// one. If two systems have the name, there is no position, and neither if there is none.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn positions(
	db: &mut PgConnection,
	systems: &[(String, Option<SystemAddress>)],
) -> Result<Vec<Option<[f64; 3]>>> {
	let (mut names, mut addresses, mut by_name) = (Vec::new(), Vec::new(), Vec::new());
	for (name, address) in systems {
		names.push(&**name);
		// A generated name spells its address.
		addresses.push(
			address
				.or_else(|| address_of(name))
				.map(SystemAddress::to_i64),
		);
		by_name.push(address.is_none());
	}
	let found: Vec<(i64, f32, f32, f32)> = sqlx::query_as(
		"SELECT q.number, s.x, s.y, s.z
		FROM unnest($1::text[], $2::bigint[], $3::boolean[]) WITH ORDINALITY
				AS q (name, address, by_name, number),
			LATERAL (
				SELECT s.address, s.x, s.y, s.z FROM galaxy.system AS s
				WHERE s.address = q.address AND galaxy.system_name(s.address, s.region, s.name) = q.name
				UNION
				SELECT s.address, s.x, s.y, s.z FROM galaxy.system AS s
				WHERE q.by_name AND lower(s.name) = lower(q.name) AND s.name = q.name
				LIMIT 2
			) AS s
		ORDER BY q.number",
	)
	.bind(names)
	.bind(addresses)
	.bind(by_name)
	.fetch_all(db)
	.await?;
	let mut positions = vec![None; systems.len()];
	for same in found.chunk_by(|one, other| one.0 == other.0) {
		if let &[(number, x, y, z)] = same
			&& let Some(position) = usize::try_from(number - 1)
				.ok()
				.and_then(|at| positions.get_mut(at))
		{
			*position = Some([x, y, z].map(f64::from));
		}
	}
	Ok(positions)
}

/// Reads systems in the order of the request. One that nobody reported gives
/// null.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the database fails.
pub async fn read_systems(
	db: &mut PgConnection,
	request: &SystemRead,
) -> Result<Vec<Value>, SearchError> {
	refuse_unless!(
		(1..=MOST_SYSTEMS).contains(&request.systems.len()),
		"name 1 to 100 systems"
	);
	let limit = request.limit.unwrap_or(40);
	refuse_unless!(
		(1..=MOST_PARTS).contains(&limit),
		"the limit must be 1 to 1000"
	);
	let statement = whole_system(request.bodies, request.stations);
	let mut answers = Vec::with_capacity(request.systems.len());
	for name in &request.systems {
		let found = match locate(db, name).await? {
			Some(place) => {
				sqlx::query_scalar(sqlx::AssertSqlSafe(statement.as_str()))
					.bind(place.address.to_i64())
					.bind(i64::from(request.offset))
					.bind(i64::from(limit))
					.fetch_optional(&mut *db)
					.await?
			}
			None => None,
		};
		answers.push(found.unwrap_or(Value::Null));
	}
	Ok(answers)
}

/// Reads one system with its bodies and stations, up to 1000 of each, or nothing
/// if nobody reported it. `known_bodies` and `known_stations` say how many there
/// are.
///
/// The argument must represent a system, not a raw market or body ID.
///
/// ```no_run
/// use edd_galaxy_model::address::SystemAddress;
/// use edd_galaxy_search::read_system;
/// async fn right(db: &mut sqlx::PgConnection, system: SystemAddress) {
///     let _ = read_system(db, system).await;
/// }
/// ```
///
/// The same call with a plain integer does not compile:
///
/// ```compile_fail
/// use edd_galaxy_search::read_system;
/// async fn wrong(db: &mut sqlx::PgConnection, station_id: i64) {
///     let _ = read_system(db, station_id).await;
/// }
/// ```
///
/// # Errors
/// Returns an error if the database fails.
pub async fn read_system(db: &mut PgConnection, address: SystemAddress) -> Result<Option<Value>> {
	Ok(
		sqlx::query_scalar(sqlx::AssertSqlSafe(whole_system(true, true)))
			.bind(address.to_i64())
			.bind(0_i64)
			.bind(i64::from(MOST_PARTS))
			.fetch_optional(db)
			.await?,
	)
}

/// SQL for the system with the address `$1`. Its bodies and stations skip `$2` of
/// each and end after `$3`.
fn whole_system(bodies: bool, stations: bool) -> String {
	let mut statement = format!(
		"SELECT {} - 'distance_ly' || coalesce((SELECT jsonb_build_object('same_name', jsonb_agg(
				jsonb_build_object('address', o.address::text, 'name', o.name,
					'position_ly', jsonb_build_array(o.x, o.y, o.z), 'population', o.population)))
			FROM (SELECT * FROM galaxy.system AS n
				WHERE lower(n.name) = lower(galaxy.system_name(f.address, f.region, f.name))
					AND n.address <> f.address LIMIT 20) AS o
			HAVING count(*) > 0), '{{}}')",
		system::answer("f")
	);
	if bodies {
		let _ = write!(
			statement,
			" || jsonb_build_object(
				'known_bodies', (SELECT count(*) FROM galaxy.body AS b WHERE b.system_address = f.address),
				'bodies', (SELECT jsonb_agg({} ORDER BY b.body_id)
				FROM (SELECT f.address AS system_address, f.region, f.name AS system_name, f.x, f.y, f.z,
					f.distance) AS g,
					LATERAL (SELECT * FROM galaxy.body AS b WHERE b.system_address = g.system_address
						ORDER BY b.body_id OFFSET page.skip LIMIT page.most) AS b))",
			whole_body()
		);
	}
	if stations {
		let _ = write!(
			statement,
			" || jsonb_build_object(
				'known_stations', (SELECT count(*) FROM galaxy.station AS a WHERE a.system_address = f.address),
				'stations', (SELECT jsonb_agg({} - 'system' - 'distance_ly' ORDER BY t.arrival_ls NULLS LAST, t.id)
				FROM (SELECT *, 0::float8 AS distance FROM galaxy.station AS a
					WHERE a.system_address = f.address
					ORDER BY a.arrival_ls NULLS LAST, a.id OFFSET page.skip LIMIT page.most) AS t))",
			station::answer("t")
		);
	}
	statement
		+ " FROM (SELECT *, 0::float8 AS distance FROM galaxy.system WHERE address = $1) AS f,
			(SELECT $2::bigint AS skip, $3::bigint AS most) AS page"
}

/// SQL for every fact about a body `b` of a system `g`: the columns as they are,
/// with names in place of codes.
///
/// The mean anomaly says where the body was at one instant. A message is about the
/// time of the scan itself, which is `mean_anomaly_at`. A dump has the time of its
/// latest change, and older imports kept that without the place's own time, so
/// `mean_anomaly_by` only says that it was no later. Without either, nobody knows.
///
/// Older imports also kept the last mean anomaly when a newer message had none.
/// Nothing in a row says so, and `mean_anomaly_at` is too late for it.
fn whole_body() -> String {
	let mut coded = String::from(
		"'system_address', 'kind', 'class', 'luminosity', 'atmosphere', 'volcanism', 'terraforming',
			'reserve', 'scan_source', 'designation', 'name'",
	);
	for name in MATERIALS {
		let _ = write!(coded, ", 'material_{name}_pct'");
	}
	format!(
		"jsonb_strip_nulls((to_jsonb(b) - ARRAY[{coded}]) || ({answer} - 'system' - 'distance_ly')
			|| jsonb_build_object(
				'kind', CASE b.kind WHEN 1 THEN 'barycenter' WHEN 2 THEN 'star' WHEN 3 THEN 'planet' END,
				'luminosity', {luminosity},
				'mean_anomaly_at', CASE WHEN b.mean_anomaly_deg IS NOT NULL AND b.scan_source = {eddn}
					THEN b.scanned_at END,
				'mean_anomaly_by', CASE WHEN b.mean_anomaly_deg IS NOT NULL AND b.scan_source = {spansh}
					THEN b.scanned_at END,
				'organisms', (SELECT jsonb_agg(jsonb_build_object('genus', {genus}, 'species', o.species,
						'variant', o.variant, 'first_observed_at', o.first_observed_at,
						'last_observed_at', o.last_observed_at) ORDER BY o.species)
					FROM galaxy.body_organism AS o
					WHERE o.system_address = b.system_address AND o.body_id = b.body_id)))",
		answer = body::answer("g"),
		luminosity = name_of(&LUMINOSITY, "b.luminosity"),
		genus = name_of(&BODY_SIGNAL, "o.genus"),
		eddn = Source::Eddn as i16,
		spansh = Source::Spansh as i16,
	)
}

/// The station with the ID `$1`, with the distance that [`station::answer`] needs.
const ONE_STATION: &str =
	" FROM (SELECT *, 0::float8 AS distance FROM galaxy.station WHERE id = $1) AS t";

/// Reads the facts of one station, or nothing if nobody reported it.
///
/// # Errors
/// Returns an error if the database fails or the row does not have the expected
/// fields.
pub async fn read_station_facts(
	db: &mut PgConnection,
	id: StationId,
) -> Result<Option<StationFacts>> {
	const SHAPE: Shape = Shape {
		name: "station",
		offer: &[],
		mismatch: "station row shape mismatch",
		undecoded: "decode station fields",
	};
	let statement = format!(
		"SELECT {} - 'distance_ly'{ONE_STATION}",
		station::answer("t")
	);
	let row: Option<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(statement))
		.bind(id.get())
		.fetch_optional(db)
		.await?;
	row.map(|row| SHAPE.row(row)).transpose()
}

/// Which stations, and how much about them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct StationRead {
	/// The game's market ID as a decimal string, as the searches give it.
	pub id: String,
	/// With everything that it buys and sells.
	pub market: bool,
	/// With the modules and ships for sale.
	pub outfitting: bool,
}

/// Reads one station as clients get it, or nothing if nobody reported it. A caller
/// that needs its facts and not its goods has [`read_station_facts`].
///
/// # Errors
/// Returns [`SearchError::Refused`] if the ID is not a number, and
/// [`SearchError::Execution`] if the database fails.
pub async fn read_station(
	db: &mut PgConnection,
	request: &StationRead,
) -> Result<Option<Value>, SearchError> {
	let id: i64 = request
		.id
		.trim()
		.parse()
		.map_err(|_not_a_number| refuse("the ID of a station is a number"))?;
	let mut statement = format!("SELECT {} - 'distance_ly'", station::answer("t"));
	if request.market {
		statement += " || jsonb_build_object('market', (SELECT jsonb_agg(jsonb_build_object(
					'commodity', coalesce(c.name, c.symbol), 'category', c.category, 'rare', c.rare,
					'buy_price', m.buy_price, 'sell_price', m.sell_price, 'supply', m.supply,
					'demand', m.demand) ORDER BY c.category, c.name)
				FROM galaxy.market AS m JOIN galaxy.commodity AS c ON c.id = m.commodity_id
				WHERE m.station_id = t.id),
			'prohibited', (SELECT jsonb_agg(coalesce(c.name, c.symbol) ORDER BY c.name)
				FROM galaxy.commodity AS c WHERE c.id = ANY(t.prohibited)))";
	}
	if request.outfitting {
		statement += " || jsonb_build_object('modules', (SELECT jsonb_agg(jsonb_strip_nulls(jsonb_build_object(
					'name', coalesce(c.name, c.symbol), 'class', c.class, 'rating', c.rating, 'ship', c.ship,
					'category', c.category)) ORDER BY c.category, c.name, c.class, c.rating)
				FROM galaxy.module AS c WHERE c.id = ANY(t.modules)),
			'ships', (SELECT jsonb_agg(coalesce(c.name, c.symbol) ORDER BY c.name)
				FROM galaxy.ship AS c WHERE c.id = ANY(t.ships)))";
	}
	statement += ONE_STATION;
	Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(statement))
		.bind(id)
		.fetch_optional(db)
		.await?)
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn the_place_of_a_row_is_whole_or_an_error() -> Result<()> {
		let row = json!({"address": "36028797018963967", "position_ly": [1, 2, 3.5]});
		let place = Place::of_row(&row)?;
		assert_eq!(place.address.get(), (1 << 55) - 1);
		assert_eq!(place.address.to_string(), row["address"]);
		assert_eq!(place.position_ly, [1.0, 2.0, 3.5]);
		let refused = |row: Value| Place::of_row(&row).unwrap_err().to_string();
		for invalid in [
			json!("-1"),
			json!("36028797018963968"),
			json!(1),
			Value::Null,
		] {
			let row = json!({"address": invalid, "position_ly": [1, 2, 3]});
			assert_eq!(refused(row), "invalid system address in search row");
		}
		for invalid in [json!([1, 2]), json!([1, null, 3]), Value::Null] {
			let row = json!({"address": "1", "position_ly": invalid});
			assert_eq!(refused(row), "invalid system position in search row");
		}
		Ok(())
	}

	#[test]
	fn stored_place_requires_a_system_address() -> Result<()> {
		let largest = (1_i64 << 55) - 1;
		let place = at(largest, 1.0, 2.0, 3.0)?;
		assert_eq!(place.address.to_i64(), largest);
		assert_eq!(place.address.to_string(), "36028797018963967");
		assert_eq!(place.position_ly, [1.0, 2.0, 3.0]);
		for invalid in [-1, 1_i64 << 55, i64::MAX] {
			assert_eq!(
				at(invalid, 0.0, 0.0, 0.0)
					.err()
					.map(|error| error.to_string())
					.as_deref(),
				Some("invalid stored system address")
			);
		}
		Ok(())
	}
}
