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

/// What [`read_batch`] reads: which systems, and what about them besides their stations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchRead {
	/// The addresses of the systems, from
	/// [`SystemAddress::to_i64`](edd_galaxy_model::address::SystemAddress::to_i64). The
	/// order does not matter.
	pub addresses: Vec<i64>,
	/// The bodies and rings with signals or genera, as `body_signals`.
	pub body_signals: bool,
	/// The bodies that are worth a detour to scan and map, as `high_value_bodies`.
	pub high_value_bodies: bool,
}

/// Reads a few facts about many systems by address, for example to annotate a route.
///
/// The answer has a JSON object for each address that the catalog knows. It always has
/// the list `stations`, and the lists that the request asks for. A system that nobody
/// reported is missing from the answer, and so is every fact that nobody reported. A list
/// is empty where nothing of its kind is known.
///
/// - **The system** has `name`, `position_ly`, `star_class` of the arrival star,
///   `body_count` and `updated_at`.
/// - **`stations`**, the nearest to the arrival star first: `id` as a string, `name`,
///   `type`, `pads` with the number of `small`, `medium` and `large` ones, `largest_pad`,
///   `services`, `arrival_ls` and `updated_at`.
/// - **`body_signals`**: `body_id`, `name`, `signals`, `signals_at` and `genera_at`. Each
///   signal has `name`, `count` (missing for a genus) and `ring` (missing on the surface).
/// - **`high_value_bodies`**, the most valuable first: `body_id`, `name`, `class`,
///   `terraforming`, `landable`, `arrival_ls`, `scanned_at` and `value_cr`, which
///   [`BodySearch::min_value_cr`](crate::BodySearch::min_value_cr) explains.
///
/// The answer is `None` if it would be larger than `most_bytes`. The function sets no
/// time limit. Its parts are separate statements, so run it in a transaction with one
/// snapshot and with a `statement_timeout`.
///
/// # Errors
/// Returns an error if the database fails, also if a statement takes too long.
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

/// A moment, to find out later which systems have not changed in the catalog since.
///
/// [`mark_catalog`] sets it, and [`read_catalog`] compares with it. It works until the
/// database server restarts. After that, no system counts as older than the mark.
//
// The tables have no time at which a system was first stored, and a system that only
// plotted routes name has no time at all. The transaction number that PostgreSQL keeps
// with each row tells whether it is older than a mark.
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
	/// When the transaction of the read started, by the clock of the database.
	pub checked_at: DateTime<Utc>,
	/// When it was confirmed that a dump of the whole galaxy had been loaded to its end.
	/// `None` if that was not confirmed.
	pub dump_loaded_at: Option<DateTime<Utc>>,
	/// When reports from after the dump were last merged. Only a source that remembers how
	/// far it was read counts.
	pub merged_at: Option<DateTime<Utc>>,
	/// The systems that the catalog has, by address. Any other that was asked for is not
	/// in it.
	pub systems: HashMap<i64, CatalogEntry>,
}

/// What the catalog has about one system.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CatalogEntry {
	/// Whether the row of the system was there before the mark and has not been written
	/// since.
	///
	/// `false` does not mean that the system was unknown then, because a later report
	/// can write the row again. It is also `false` without a mark.
	#[serde(default)]
	pub stored_before_mark: bool,
	/// When somebody in the system last reported anything. `None` if that is unknown, as
	/// for a system that only plotted routes name.
	pub updated_at: Option<DateTime<Utc>>,
	/// The oldest time that a stored fact about the system or its bodies has. Older
	/// reports can have been replaced.
	pub oldest_report_at: Option<DateTime<Utc>>,
	/// How completely the system is surveyed.
	pub state: CatalogState,
	/// How many stars, planets and moons a discovery scan counted. `None` if nobody
	/// reported a count.
	pub reported_total: Option<i64>,
	/// How many of its stars, planets and moons the catalog has.
	pub cataloged: i64,
	/// Cataloged bodies without a class or a complete scan.
	pub lacking_detail: i64,
	/// Whether the system is only known from routes that players plotted.
	pub route_only: bool,
}

/// Reads which systems the catalog has, and how completely each is surveyed.
///
/// The answer is `None` if it would be larger than `most_bytes`. The function sets no time
/// limit. Its parts are separate statements, so run it in a transaction with one snapshot.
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
	/// The number that the game gives the body within its system.
	pub body_id: i64,
	/// Whether its class or a complete scan is missing.
	pub lacks_detail: bool,
	/// The game's time of the newest scan that somebody reported.
	pub scanned_at: Option<DateTime<Utc>>,
}

/// Reads the bodies that [`CatalogEntry::cataloged`] counts, by the address of the system.
///
/// A system without any is missing. The answer is `None` if it would be larger than
/// `most_bytes`. The function sets no time limit.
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
