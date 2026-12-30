//! Stations and bodies by the start of their name, to suggest while somebody types.
//!
//! Only indexes and keys are read, never the map, so no center or radius is needed.
use crate::{
	SearchError, directory::pattern, near::run, place::locate, refuse_unless, terms::name_of,
};
use anyhow::Result;
use edd_galaxy_model::vocabulary::{BODY_CLASS, STATION_TYPE};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::time::{Duration, Instant};

/// The most that a request may ask of each kind.
const MOST: usize = 20;
/// How many words a designation such as `A 2 b` or `A Belt Cluster 4` has at most.
const DESIGNATION_WORDS: usize = 4;

/// Stations and bodies whose names start with a text.
#[derive(Clone, Debug, Serialize)]
pub struct Named {
	/// JSON objects with `id`, `name`, `type`, `system` and `updated_at`, in the order of
	/// their names.
	pub stations: Vec<Value>,
	/// JSON objects with `body_id`, `name`, `class` and `system`. First come bodies with a
	/// name of their own in the order of the names, then those that are named after their
	/// system in the order of their IDs.
	pub bodies: Vec<Value>,
	/// Whether no others match. If not, there are more than the limit, or the time
	/// was up.
	pub search_complete: bool,
}

/// Finds stations and bodies whose names start with a text in any letter case, for
/// example to suggest them while somebody types.
///
/// The text needs at least two characters, and `limit` is 1 to 20 for each of the two
/// lists. The name of a carrier is its call sign. The bodies are those with a name of
/// their own. If the text is the name of a system, a space and more, for example
/// `Colonia 2`, the bodies of that system whose designation starts so are there too.
///
/// For systems, see [`find_by_name`](crate::find_by_name).
///
/// # Errors
/// Returns [`SearchError::Refused`] if the text or the limit makes no sense, and
/// [`SearchError::Execution`] if the database fails.
pub async fn find_names(
	db: &mut PgConnection,
	prefix: &str,
	limit: usize,
	time: Duration,
) -> Result<Named, SearchError> {
	let prefix = prefix.trim();
	refuse_unless!(
		prefix.chars().nth(1).is_some() && prefix.len() <= 256 && !prefix.contains('\0'),
		"the start of a name must have 2 characters to 256 bytes"
	);
	refuse_unless!((1..=MOST).contains(&limit), "the limit must be 1 to {MOST}");
	let end = Instant::now() + time;
	let (stations, all_stations) = first(db, stations(prefix, limit)?, limit, end).await?;
	let (mut bodies, mut all_bodies) = first(db, named_bodies(prefix, limit)?, limit, end).await?;
	// Exactly a page of named bodies can still hide a system's designated bodies.
	// Probe for one more even when there is no room left on the page.
	if all_bodies && prefix.contains(char::is_whitespace) {
		match tokio::time::timeout_at(end.into(), split(db, prefix)).await {
			Ok(result) => {
				if let Some((system, designation)) = result? {
					let room = limit - bodies.len();
					let query = designated_bodies(system, designation, room)?;
					let (more, all) = first(db, query, room, end).await?;
					all_bodies = all;
					bodies.extend(more);
				}
			}
			Err(_) => all_bodies = false,
		}
	}
	Ok(Named {
		stations,
		bodies,
		search_complete: all_stations && all_bodies,
	})
}

/// The first rows of a statement, and whether these are all.
async fn first(
	db: &mut PgConnection,
	query: QueryBuilder<Postgres>,
	limit: usize,
	end: Instant,
) -> Result<(Vec<Value>, bool)> {
	let left = end.saturating_duration_since(Instant::now());
	if left < Duration::from_millis(5) {
		return Ok((Vec::new(), false));
	}
	let Some(rows) = run(db, query, left).await? else {
		return Ok((Vec::new(), false));
	};
	let complete = rows.len() <= limit;
	let rows = rows.iter().take(limit).map(|row| row.try_get("row"));
	Ok((rows.collect::<Result<_, _>>()?, complete))
}

/// Reads a text as a system and the start of the designation of one of its bodies.
async fn split<'a>(db: &mut PgConnection, text: &'a str) -> Result<Option<(i64, &'a str)>> {
	let spaces = text.char_indices().rev().filter(|(_, c)| c.is_whitespace());
	for (at, _) in spaces.take(DESIGNATION_WORDS) {
		let (system, designation) = text.split_at(at);
		if let Some(place) = locate(db, system).await? {
			return Ok(Some((place.address.to_i64(), designation.trim_start())));
		}
	}
	Ok(None)
}

/// Adds the end of a statement for the first rows and one more.
fn push_limit(query: &mut QueryBuilder<Postgres>, limit: usize) -> Result<()> {
	query.push(" LIMIT ").push_bind(i64::try_from(limit)? + 1);
	Ok(())
}

fn stations(prefix: &str, limit: usize) -> Result<QueryBuilder<Postgres>> {
	let mut query = QueryBuilder::new(format!(
		"SELECT jsonb_build_object('id', t.id::text, 'name', t.name, 'type', {},
			'system', CASE WHEN s.address IS NOT NULL THEN jsonb_build_object('address', s.address::text,
				'name', galaxy.system_name(s.address, s.region, s.name)) END,
			'updated_at', t.updated_at) AS row
		FROM (SELECT id, name, kind, system_address, updated_at FROM galaxy.station
			WHERE lower(name) LIKE lower(",
		name_of(&STATION_TYPE, "t.kind")
	));
	query.push_bind(pattern(prefix));
	query.push(") ORDER BY lower(name) USING ~<~, id");
	push_limit(&mut query, limit)?;
	query.push(
		") AS t LEFT JOIN galaxy.system AS s ON s.address = t.system_address
		ORDER BY lower(t.name) USING ~<~, t.id",
	);
	Ok(query)
}

fn named_bodies(prefix: &str, limit: usize) -> Result<QueryBuilder<Postgres>> {
	let mut query = QueryBuilder::new(bodies_from());
	query.push("name IS NOT NULL AND lower(name) LIKE lower(");
	query.push_bind(pattern(prefix));
	query.push(") ORDER BY lower(name) USING ~<~, system_address, body_id");
	push_limit(&mut query, limit)?;
	query.push(BODIES_END);
	Ok(query)
}

fn designated_bodies(
	system: i64,
	designation: &str,
	limit: usize,
) -> Result<QueryBuilder<Postgres>> {
	let mut query = QueryBuilder::new(bodies_from());
	query.push("system_address = ").push_bind(system);
	query.push(" AND lower(designation) LIKE lower(");
	query.push_bind(pattern(designation));
	query.push(") ORDER BY body_id");
	push_limit(&mut query, limit)?;
	query.push(BODIES_END);
	Ok(query)
}

fn bodies_from() -> String {
	format!(
		"SELECT jsonb_build_object('body_id', b.body_id, 'class', {},
			'name', coalesce(b.name, btrim(concat(galaxy.system_name(s.address, s.region, s.name), ' ', b.designation))),
			'system', jsonb_build_object('address', s.address::text,
				'name', galaxy.system_name(s.address, s.region, s.name))) AS row
		FROM (SELECT system_address, body_id, class, name, designation FROM galaxy.body WHERE ",
		name_of(&BODY_CLASS, "b.class")
	)
}

const BODIES_END: &str = ") AS b JOIN galaxy.system AS s ON s.address = b.system_address
	ORDER BY lower(b.name) USING ~<~ NULLS LAST, b.system_address, b.body_id";
