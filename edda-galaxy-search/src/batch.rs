//! The same few facts about many systems, for example to annotate a route.
use crate::{
	station::LARGEST_PAD,
	terms::{name_of, names_of},
};
use anyhow::Result;
use edda_galaxy_model::vocabulary::{
	BODY_CLASS, BODY_SIGNAL, STATION_SERVICE, STATION_TYPE, TERRAFORMING,
};
use serde_json::{Map, Value};
use sqlx::PgConnection;
use std::collections::HashMap;

/// Which systems, and what about them besides their stations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchRead {
	pub addresses: Vec<i64>,
	/// The bodies and rings with signals or genera, as `body_signals`.
	pub body_signals: bool,
	/// The bodies that are worth a detour to scan and map, as `high_value_bodies`.
	pub high_value_bodies: bool,
}

/// Reads systems by address. One that nobody reported is missing from the answer,
/// and so is every fact that nobody reported. The answer is `None` if it would be
/// larger than `most_bytes`.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn read_batch(
	db: &mut PgConnection,
	request: &BatchRead,
	most_bytes: usize,
) -> Result<Option<HashMap<i64, Map<String, Value>>>> {
	let mut lists = vec![("stations", stations())];
	if request.body_signals {
		lists.push(("body_signals", body_signals()));
	}
	if request.high_value_bodies {
		lists.push(("high_value_bodies", high_value_bodies()));
	}
	let mut budget = most_bytes;
	let mut answer = HashMap::new();
	let Some(systems) = read(db, &systems(), &request.addresses, &mut budget).await? else {
		return Ok(None);
	};
	for (address, system) in systems {
		if let Value::Object(mut system) = system {
			for (name, _) in &lists {
				system.insert((*name).into(), Value::Array(Vec::new()));
			}
			answer.insert(address, system);
		}
	}
	for (name, statement) in lists {
		let Some(rows) = read(db, &statement, &request.addresses, &mut budget).await? else {
			return Ok(None);
		};
		for (address, row) in rows {
			if let Some(Value::Array(list)) = answer
				.get_mut(&address)
				.and_then(|system| system.get_mut(name))
			{
				list.push(row);
			}
		}
	}
	Ok(Some(answer))
}

/// Runs a statement that gives rows `(address, fact)` for the addresses `$1`.
/// Takes their size from the budget, or returns `None` if they don't fit in it.
async fn read(
	db: &mut PgConnection,
	statement: &str,
	addresses: &[i64],
	budget: &mut usize,
) -> Result<Option<Vec<(i64, Value)>>> {
	// The server adds up the sizes, so that nothing too large is sent.
	let rows: Vec<(i64, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
		"SELECT address, CASE WHEN size <= $2 THEN fact END FROM (
			SELECT address, fact, number, sum(octet_length(fact)) OVER (ORDER BY number) AS size
			FROM (SELECT address, jsonb_strip_nulls(fact)::text AS fact, row_number() OVER () AS number
				FROM ({statement}) AS facts (address, fact)) AS texts
		) AS sized ORDER BY number"
	)))
	.bind(addresses)
	.bind(i64::try_from(*budget)?)
	.fetch_all(db)
	.await?;
	let mut found = Vec::with_capacity(rows.len());
	for (address, text) in rows {
		let Some(text) = text else {
			return Ok(None);
		};
		*budget = budget.saturating_sub(text.len());
		found.push((address, serde_json::from_str(&text)?));
	}
	Ok(Some(found))
}

fn systems() -> String {
	format!(
		"SELECT s.address, jsonb_build_object(
			'name', galaxy.system_name(s.address, s.region, s.name),
			'position_ly', jsonb_build_array(s.x, s.y, s.z),
			'star_class', {star_class}, 'body_count', s.body_count, 'updated_at', s.updated_at)
		FROM galaxy.system AS s WHERE s.address = ANY($1)",
		star_class = name_of(&BODY_CLASS, "s.star_class"),
	)
}

fn stations() -> String {
	format!(
		"SELECT t.system_address, jsonb_build_object(
			'id', t.id::text, 'name', coalesce(t.given_name || ' ' || t.name, t.name), 'type', {kind},
			'pads', nullif(jsonb_strip_nulls(jsonb_build_object(
				'small', t.small_pads, 'medium', t.medium_pads, 'large', t.large_pads)), '{{}}'),
			'largest_pad', ('{{small,medium,large}}'::text[])[{LARGEST_PAD}],
			'services', {services}, 'arrival_ls', t.arrival_ls, 'updated_at', t.updated_at)
		FROM galaxy.station AS t WHERE t.system_address = ANY($1)
		ORDER BY t.system_address, t.arrival_ls NULLS LAST, t.id",
		kind = name_of(&STATION_TYPE, "t.kind"),
		services = names_of(&STATION_SERVICE, "t.services"),
	)
}

/// SQL for the name of a body `b` of a system `s`.
const BODY_NAME: &str = "coalesce(b.name, CASE WHEN b.designation IS NOT NULL THEN btrim(concat(
	galaxy.system_name(s.address, s.region, s.name), ' ', b.designation)) END)";

fn body_signals() -> String {
	format!(
		"SELECT g.system_address, jsonb_build_object(
			'body_id', g.body_id, 'name', {BODY_NAME}, 'signals', g.signals,
			'signals_at', b.signals_at, 'genera_at', b.genera_at)
		FROM (SELECT g.system_address, g.body_id, jsonb_agg(jsonb_build_object(
				'name', {signal}, 'count', g.count, 'ring', nullif(g.ring, 0)) ORDER BY g.ring, g.signal) AS signals
			FROM galaxy.body_signal AS g WHERE g.system_address = ANY($1)
			GROUP BY g.system_address, g.body_id) AS g
		JOIN galaxy.system AS s ON s.address = g.system_address
		LEFT JOIN galaxy.body AS b ON b.system_address = g.system_address AND b.body_id = g.body_id
		ORDER BY g.system_address, g.body_id",
		signal = name_of(&BODY_SIGNAL, "g.signal"),
	)
}

fn high_value_bodies() -> String {
	format!(
		"SELECT v.system_address, jsonb_build_object(
			'body_id', v.body_id, 'name', {BODY_NAME}, 'class', {class}, 'terraforming', {terraforming},
			'landable', b.landable, 'arrival_ls', b.arrival_ls, 'value_cr', v.value_cr,
			'scanned_at', b.scanned_at)
		FROM galaxy.body_value AS v
		JOIN galaxy.system AS s ON s.address = v.system_address
		JOIN galaxy.body AS b ON b.system_address = v.system_address AND b.body_id = v.body_id
		WHERE v.system_address = ANY($1)
		ORDER BY v.system_address, v.value_cr DESC, v.body_id",
		class = name_of(&BODY_CLASS, "b.class"),
		terraforming = name_of(&TERRAFORMING, "b.terraforming"),
	)
}
