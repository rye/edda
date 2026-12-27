//! The same few facts about many systems, for example to annotate a route.
use crate::{
	station::LARGEST_PAD,
	system::{CatalogState, evidence},
	terms::{name_of, names_of},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use edd_galaxy_model::vocabulary::{
	BODY_CLASS, BODY_SIGNAL, STATION_SERVICE, STATION_TYPE, TERRAFORMING,
};
use serde::Deserialize;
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

/// A moment by which every earlier write to the catalog had ended. A row that was
/// written before it was in the catalog at that moment, just as it is now.
///
/// The tables have no time at which a system was first stored, and a system that
/// only plotted routes name has no time at all. The transaction number that
/// `PostgreSQL` keeps with each row tells whether it is older than a mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogMark {
	at: DateTime<Utc>,
	/// Every transaction below this number had ended.
	transaction: i64,
	/// When the server started. Another server has other transaction numbers.
	server: DateTime<Utc>,
}

impl CatalogMark {
	/// When the mark was set, by the clock of the database.
	#[must_use]
	pub fn at(&self) -> DateTime<Utc> {
		self.at
	}
}

/// Sets a mark for a later [`read_catalog`]. It writes nothing.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn mark_catalog(db: &mut PgConnection) -> Result<CatalogMark> {
	// The clock is read after the snapshot, so nothing between the two counts as
	// older than the mark.
	let (transaction, at, server) = sqlx::query_as(
		"SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint, clock_timestamp(),
			pg_postmaster_start_time()",
	)
	.fetch_one(db)
	.await?;
	Ok(CatalogMark {
		at,
		transaction,
		server,
	})
}

/// What the catalog had about many systems at one moment.
#[derive(Clone, Debug)]
pub struct CatalogRead {
	/// Not after the moment, by the clock of the database.
	pub checked_at: DateTime<Utc>,
	/// When the full stream was verified. A contiguous prefix alone cannot prove
	/// that the loader reached the end of the dump.
	pub dump_loaded_at: Option<DateTime<Utc>>,
	/// When a source of later reports was last merged.
	pub merged_at: Option<DateTime<Utc>>,
	/// The systems that the catalog has. Any other that was asked for is not in it.
	pub systems: HashMap<i64, CatalogEntry>,
}

/// What the catalog has about one system.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CatalogEntry {
	/// The row was written before the mark. False also if there was no mark.
	#[serde(default)]
	pub stored_before_mark: bool,
	/// When somebody in the system last reported anything.
	pub updated_at: Option<DateTime<Utc>>,
	/// The oldest time that a stored fact about the system or its bodies has. Older
	/// reports can have been replaced.
	pub oldest_report_at: Option<DateTime<Utc>>,
	pub state: CatalogState,
	pub reported_total: Option<i64>,
	/// Stars, planets and moons.
	pub cataloged: i64,
	/// Cataloged bodies without a class or a complete scan.
	pub lacking_detail: i64,
	/// Nothing but plotted routes names the system.
	pub route_only: bool,
}

/// Reads which systems the catalog has, and how completely each is surveyed. The
/// answer is `None` if it would be larger than `most_bytes`.
///
/// Run it in a transaction with one snapshot, or its parts can be from different
/// moments.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn read_catalog(
	db: &mut PgConnection,
	addresses: &[i64],
	mark: Option<&CatalogMark>,
	most_bytes: usize,
) -> Result<Option<CatalogRead>> {
	let (checked_at, dump_loaded_at, merged_at, server): (_, _, _, DateTime<Utc>) = sqlx::query_as(
		"SELECT now(),
			(SELECT CASE WHEN batches.first = 0 AND batches.last = batches.total - 1
					AND receipt.expected = batches.total AND receipt.sealed >= batches.loaded
				THEN receipt.sealed END
			 FROM (SELECT count(*) AS total, min(step) AS first, max(step) AS last, max(done_at) AS loaded
				   FROM galaxy.progress WHERE task = 'load') AS batches
			 CROSS JOIN (SELECT min(step) AS expected, min(done_at) AS sealed
				   FROM galaxy.progress WHERE task LIKE 'verified-stream %' HAVING count(*) = 1) AS receipt),
			(SELECT max(updated_at) FROM galaxy.source_position),
			pg_postmaster_start_time()",
	)
	.fetch_one(&mut *db)
	.await?;
	let mark = mark.filter(|mark| mark.server == server);
	let mut budget = most_bytes;
	let Some(rows) = read(db, &catalog(mark), addresses, &mut budget).await? else {
		return Ok(None);
	};
	let systems = rows
		.into_iter()
		.map(|(address, row)| Ok((address, serde_json::from_value(row)?)))
		.collect::<Result<_>>()?;
	Ok(Some(CatalogRead {
		checked_at,
		dump_loaded_at,
		merged_at,
		systems,
	}))
}

/// A star, planet or moon that the catalog has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct CatalogBody {
	pub body_id: i64,
	/// Without a class or a complete scan.
	pub lacks_detail: bool,
	/// The game's time of the newest scan that somebody reported.
	pub scanned_at: Option<DateTime<Utc>>,
}

/// Reads the bodies that [`CatalogEntry::cataloged`] counts, by system. A system
/// without any is missing. The answer is `None` if it would be larger than
/// `most_bytes`.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn read_catalog_bodies(
	db: &mut PgConnection,
	addresses: &[i64],
	most_bytes: usize,
) -> Result<Option<HashMap<i64, Vec<CatalogBody>>>> {
	let statement = "SELECT b.system_address, jsonb_build_object('body_id', b.body_id,
			'lacks_detail', b.class IS NULL OR b.scanned_at IS NULL, 'scanned_at', b.scanned_at)
		FROM galaxy.body AS b WHERE b.system_address = ANY($1) AND b.kind IN (2, 3)
		ORDER BY b.system_address, b.body_id";
	let mut budget = most_bytes;
	let Some(rows) = read(db, statement, addresses, &mut budget).await? else {
		return Ok(None);
	};
	let mut systems: HashMap<i64, Vec<CatalogBody>> = HashMap::new();
	for (address, row) in rows {
		let bodies = systems.entry(address).or_default();
		bodies.push(serde_json::from_value(row)?);
	}
	Ok(Some(systems))
}

fn catalog(mark: Option<&CatalogMark>) -> String {
	// A row has the lower 32 bits of its transaction, which is less than 2^32 before
	// the next one. If a row is older than that, it only looks newer than it is.
	let stored = mark.map_or_else(
		|| "false".to_owned(),
		|mark| {
			format!(
				"n.next - mod(n.next - s.xmin::text::bigint, 4294967296) < {}",
				mark.transaction
			)
		},
	);
	format!(
		"SELECT s.address, jsonb_build_object(
			'stored_before_mark', {stored}, 'updated_at', s.updated_at,
			'oldest_report_at', least(s.updated_at, s.society_at, s.factions_at, s.power_at,
				(SELECT min(least(b.scanned_at, b.signals_at, b.genera_at))
					FROM galaxy.body AS b WHERE b.system_address = s.address)),
			'state', k.facts->'state', 'reported_total', k.facts->'reported_total',
			'cataloged', k.facts->'cataloged', 'lacking_detail', k.facts->'lacking_detail',
			'route_only', k.facts->'route_only')
		FROM (SELECT pg_snapshot_xmax(pg_current_snapshot())::text::bigint AS next) AS n,
			galaxy.system AS s CROSS JOIN LATERAL {evidence} AS k (facts)
		WHERE s.address = ANY($1)",
		evidence = evidence("s"),
	)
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
