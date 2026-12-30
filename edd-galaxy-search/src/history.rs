//! What was different before.
use crate::{
	Found, Near, Refused, SearchError, locate,
	near::{Best, walk},
	refuse, refuse_unless,
	station::CARRIERS,
	terms::goods,
};
use anyhow::Result;
use edd_galaxy_model::vocabulary::COMMODITY;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, QueryBuilder};
use std::time::Duration;

/// Whose history. Name either a system or a station.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct HistorySearch {
	/// A name or address, for its population and the influence of its factions.
	pub system: Option<String>,
	/// The game's market ID as a decimal string, for its prices.
	pub station_id: Option<String>,
	/// With `station_id`: only the prices of this commodity.
	pub commodity: Option<String>,
	/// How many days back, 1 to 3650, 30 if left out.
	pub days: i32,
}

impl Default for HistorySearch {
	fn default() -> Self {
		Self {
			system: None,
			station_id: None,
			commodity: None,
			days: 30,
		}
	}
}

/// SQL for the rows of a history table `h` that say what was the case in the last
/// `$2` days: the changes since then, and the one before them. `key` compares
/// the rest of the key with a row `e` of the same table.
fn recent(table: &str, key: &str) -> String {
	format!(
		"h.changed_at >= coalesce((SELECT max(e.changed_at) FROM galaxy.{table} AS e
			WHERE {key} AND e.changed_at < now() - make_interval(days => $2)), '-infinity')"
	)
}

/// Reads how the population and influence in a system, or the prices at a station,
/// changed.
///
/// `None` means that the catalog does not have the system or station. For a system, the
/// answer is a JSON object with:
///
/// - `system`: its `address` and `name`
/// - `population`: a list with `at` and `population`
/// - `influence`: a list with each `faction` and its `changes`, which have `at` and
///   `influence_percent`. A faction that left the system has 0.
/// - `factions_at`: when the factions were last reported
/// - `influence_since`: the time of the first change stored for any faction of the system,
///   whatever [`HistorySearch::days`] says
///
/// For a station it has:
///
/// - `station`: its `id` and `name`
/// - `prices`: a list with each `commodity` and its `changes`, which have `at`,
///   `buy_price` and `sell_price`
///
/// Changes are in the order of their time. Each value holds from its time until the next
/// one. The first can be from before the period, because it still held when the period
/// began. A list is null if the catalog has no change of that kind, also none from before
/// the period.
///
/// The function sets no time limit.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request does not name exactly one of a system
/// and a station, if a number is outside its range, or if the commodity is unknown.
/// Returns [`SearchError::Execution`] if the database fails.
pub async fn read_history(
	db: &mut PgConnection,
	search: &HistorySearch,
) -> Result<Option<Value>, SearchError> {
	refuse_unless!((1..=3650).contains(&search.days), "ask for 1 to 3650 days");
	match (&search.system, &search.station_id) {
		(Some(system), None) => {
			let Some(place) = locate(db, system).await? else {
				return Ok(None);
			};
			let statement = format!(
				"SELECT jsonb_build_object(
					'system', jsonb_build_object('address', s.address::text,
						'name', galaxy.system_name(s.address, s.region, s.name)),
					'factions_at', s.factions_at,
					'influence_since', (SELECT min(h.changed_at) FROM galaxy.influence_history AS h
						WHERE h.system_address = $1),
					'population', (SELECT jsonb_agg(jsonb_build_object('at', h.changed_at, 'population', h.population)
							ORDER BY h.changed_at)
						FROM galaxy.population_history AS h WHERE h.system_address = $1 AND {population}),
					'influence', (SELECT jsonb_agg(jsonb_build_object('faction', n.name, 'changes', c.changes)
							ORDER BY n.name)
						FROM (SELECT h.faction_id, jsonb_agg(jsonb_build_object('at', h.changed_at,
									'influence_percent', round((h.influence * 100)::numeric, 2)) ORDER BY h.changed_at) AS changes
							FROM galaxy.influence_history AS h WHERE h.system_address = $1 AND {influence}
							GROUP BY h.faction_id) AS c
						JOIN galaxy.faction AS n ON n.id = c.faction_id))
				FROM galaxy.system AS s WHERE s.address = $1",
				population = recent("population_history", "e.system_address = h.system_address"),
				influence = recent(
					"influence_history",
					"e.system_address = h.system_address AND e.faction_id = h.faction_id"
				),
			);
			Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(statement))
				.bind(place.address.to_i64())
				.bind(search.days)
				.fetch_optional(db)
				.await?)
		}
		(None, Some(station)) => {
			let id: i64 = station
				.trim()
				.parse()
				.map_err(|_not_a_number| refuse("the ID of a station is a number"))?;
			let commodity = match &search.commodity {
				Some(name) => Some(goods(db, &COMMODITY, std::slice::from_ref(name)).await?[0]),
				None => None,
			};
			let statement = format!(
				"SELECT jsonb_build_object('station', jsonb_build_object('id', t.id::text, 'name', t.name),
					'prices', (SELECT jsonb_agg(jsonb_build_object('commodity', coalesce(n.name, n.symbol),
							'changes', c.changes) ORDER BY n.name)
						FROM (SELECT h.commodity_id, jsonb_agg(jsonb_build_object('at', h.changed_at,
									'buy_price', h.buy_price, 'sell_price', h.sell_price) ORDER BY h.changed_at) AS changes
							FROM galaxy.price_history AS h
							WHERE h.station_id = $1 AND ($3 IS NULL OR h.commodity_id = $3) AND {prices}
							GROUP BY h.commodity_id) AS c
						JOIN galaxy.commodity AS n ON n.id = c.commodity_id))
				FROM galaxy.station AS t WHERE t.id = $1",
				prices = recent(
					"price_history",
					"e.station_id = h.station_id AND e.commodity_id = h.commodity_id"
				),
			);
			Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(statement))
				.bind(id)
				.bind(search.days)
				.bind(commodity)
				.fetch_optional(db)
				.await?)
		}
		_ => Err(refuse("name either a system or a station").into()),
	}
}

/// What to look for among the changes near a point.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ChangeSearch {
	/// Changes within so many hours, 1 to 87600, 168 if left out.
	pub hours: i32,
	/// Only influence that changed by at least so many percentage points, 5 if left out.
	/// From 10% to 15% are 5 points.
	pub min_influence_points: f32,
	/// Only prices that changed by at least so many percent, 20 if left out.
	pub min_price_percent: f32,
}

impl Default for ChangeSearch {
	fn default() -> Self {
		Self {
			hours: 168,
			min_influence_points: 5.0,
			min_price_percent: 20.0,
		}
	}
}

impl ChangeSearch {
	fn check(&self) -> Result<(), Refused> {
		if !(1..=87_600).contains(&self.hours) {
			return Err(Refused("ask for 1 to 87600 hours".into()));
		}
		Ok(())
	}
}

/// Price changes that the answer has for one system.
const MOST_PRICES: i32 = 10;

/// Finds the nearest inhabited systems where population, influence or prices changed.
///
/// It compares the newest value with the last one from before the period. If there is
/// none from before, it compares with the first one known.
///
/// Each row of the answer is one system. It has `system` with `address`, `name` and
/// `position_ly`, then `distance_ly`, and what changed. Each of these is null if nothing
/// changed enough:
///
/// - `population`: `before` and `now`, for any change
/// - `influence`: `faction`, `before_percent` and `now_percent`, the greatest change
///   first. A faction that left the system has 0 now.
/// - `prices`: `station`, `station_id`, `commodity`, and `buy_price` and `sell_price`,
///   each with `before` and `now`. These are the ten greatest changes at most, and none on
///   fleet carriers.
///
/// # Errors
/// Returns [`SearchError::Refused`] if [`ChangeSearch::hours`] is outside its range, and
/// [`SearchError::Execution`] if the database fails.
pub async fn find_changes(
	db: &mut PgConnection,
	search: &ChangeSearch,
	near: &Near,
	time: Duration,
) -> Result<Found, SearchError> {
	search.check()?;
	near.check()?;
	let limit = near.sql_limit()?;
	// The value at that time is the last one before it, or the first one known.
	let before = |table: &str, value: &str, key: &str| {
		format!(
			"(SELECT e.{value} FROM galaxy.{table} AS e WHERE {key}
				ORDER BY e.changed_at < c.since DESC,
					CASE WHEN e.changed_at < c.since THEN e.changed_at END DESC, e.changed_at LIMIT 1)"
		)
	};
	let population = before(
		"population_history",
		"population",
		"e.system_address = s.address",
	);
	let influence = before(
		"influence_history",
		"influence",
		"e.system_address = h.system_address AND e.faction_id = h.faction_id",
	);
	let price = |value| {
		before(
			"price_history",
			value,
			"e.station_id = h.station_id AND e.commodity_id = h.commodity_id",
		)
	};
	let (buy, sell) = (price("buy_price"), price("sell_price"));
	Ok(walk(db, near, Best::Nearest, time, |shell| {
		let mut query = QueryBuilder::new(
			"SELECT f.distance, jsonb_build_object(
				'system', jsonb_build_object('address', f.address::text,
					'name', galaxy.system_name(f.address, f.region, f.name),
					'position_ly', jsonb_build_array(f.x, f.y, f.z)),
				'distance_ly', round(f.distance::numeric, 2),
				'population', f.population_change, 'influence', f.influence_change, 'prices', f.price_change) AS row
			FROM (SELECT s.address, s.region, s.name, s.x, s.y, s.z, p.population_change, i.influence_change,
					m.price_change, ",
		);
		shell.distance(&mut query, "s");
		query.push(" AS distance FROM galaxy.system AS s CROSS JOIN (SELECT now() - make_interval(hours => ");
		query.push_bind(search.hours);
		query.push(format!(
			") AS since) AS c
				CROSS JOIN LATERAL (SELECT CASE WHEN EXISTS (SELECT FROM galaxy.population_history AS h
						WHERE h.system_address = s.address AND h.changed_at >= c.since)
					THEN jsonb_build_object('before', {population}, 'now', s.population) END AS population_change
				) AS p
				CROSS JOIN LATERAL (SELECT jsonb_agg(jsonb_build_object('faction', (SELECT name
							FROM galaxy.faction WHERE id = a.faction_id),
						'before_percent', round((a.before * 100)::numeric, 2),
						'now_percent', round((a.now * 100)::numeric, 2)) ORDER BY abs(a.now - a.before) DESC)
						AS influence_change
					FROM (SELECT h.faction_id, {influence} AS before, coalesce((SELECT influence
								FROM galaxy.system_faction WHERE system_address = h.system_address
									AND faction_id = h.faction_id), 0) AS now
						FROM (SELECT DISTINCT h.system_address, h.faction_id FROM galaxy.influence_history AS h
							WHERE h.system_address = s.address AND h.changed_at >= c.since) AS h) AS a
					WHERE abs(a.now - a.before) * 100 >= "
		));
		query.push_bind(search.min_influence_points);
		query.push(format!(
			") AS i
				CROSS JOIN LATERAL (SELECT jsonb_agg(jsonb_build_object('station', b.station, 'station_id', b.id::text,
						'commodity', (SELECT coalesce(name, symbol) FROM galaxy.commodity WHERE id = b.commodity_id),
						'buy_price', jsonb_build_object('before', b.buy, 'now', b.buy_price),
						'sell_price', jsonb_build_object('before', b.sell, 'now', b.sell_price)) ORDER BY b.change DESC)
						AS price_change
					FROM (SELECT *, greatest(
								abs(a.buy_price - a.buy) / nullif(a.buy, 0)::float8,
								abs(a.sell_price - a.sell) / nullif(a.sell, 0)::float8) AS change
						FROM (SELECT h.station, h.station_id AS id, h.commodity_id, {buy} AS buy, {sell} AS sell,
								n.buy_price, n.sell_price
							FROM (SELECT DISTINCT t.name AS station, h.station_id, h.commodity_id
								FROM galaxy.station AS t JOIN galaxy.price_history AS h ON h.station_id = t.id
								WHERE t.system_address = s.address AND h.changed_at >= c.since
									AND (t.kind IS NULL OR t.kind NOT IN ({CARRIERS}))) AS h
							JOIN galaxy.market AS n USING (station_id, commodity_id)) AS a
						ORDER BY change DESC NULLS LAST LIMIT {MOST_PRICES}) AS b
					WHERE b.change * 100 >= "
		));
		query.push_bind(search.min_price_percent);
		query.push(") AS m WHERE s.population > 0 AND ");
		shell.bound(&mut query, "s");
		query.push(
			" AND (p.population_change IS NOT NULL OR i.influence_change IS NOT NULL
				OR m.price_change IS NOT NULL) ORDER BY distance LIMIT ",
		);
		query.push_bind(limit);
		query.push(") AS f ORDER BY f.distance");
		query
	})
	.await?)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn refusal_has_safe_detail_and_execution_retains_the_source() {
		for hours in [0, -1, 87_601] {
			let search = ChangeSearch {
				hours,
				..ChangeSearch::default()
			};
			let Err(refusal) = search.check() else {
				panic!("invalid hours accepted");
			};
			let error = SearchError::from(refusal);
			assert!(
				matches!(&error, SearchError::Refused(Refused(detail)) if detail == "ask for 1 to 87600 hours")
			);
		}
		for hours in [1, 87_600] {
			let search = ChangeSearch {
				hours,
				..ChangeSearch::default()
			};
			if let Err(error) = search.check() {
				panic!("valid hours refused: {error}");
			}
		}
		let cause = anyhow::Error::new(sqlx::Error::PoolTimedOut).context("open search connection");
		let error = SearchError::from(cause);
		assert_eq!(error.to_string(), "galaxy search failed");
		let SearchError::Execution(cause) = error else {
			panic!("a failure became a refusal");
		};
		assert_eq!(cause.to_string(), "open search connection");
		assert!(cause.chain().any(|part| matches!(
			part.downcast_ref::<sqlx::Error>(),
			Some(sqlx::Error::PoolTimedOut)
		)));
	}
}
