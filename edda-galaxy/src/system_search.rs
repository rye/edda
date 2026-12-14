//! Nearest live systems that satisfy optional cutoffs, read through
//! [`crate::nearest`].
use crate::directory::prefix_pattern;
use crate::nearest::{
	EXTENT, Limits, Nearest, Outcome, STATEMENT_TIMEOUT_MS, STOPPED, canonical, half_width,
	response, scan, seen_within, timed_out,
};
use anyhow::{Result, bail, ensure};
use chrono::{DateTime, TimeDelta, Utc};
use edda_domain::query::SystemQuery;
use serde_json::Value;
use sqlx::PgConnection;
use std::time::{Duration, Instant};

const SEARCH: &str = include_str!("system_search.sql");
const ACCESS_PATH: &str = "/* access path */";
const PLANE_DISTANCE: &str = "/* plane distance */";
const MAX_BATCH: usize = 200;
/// The statement timeout of a read by name, which a nearest-first batch may
/// still follow.
const NAME_TIMEOUT_MS: i64 = 1000;
const KNOWN_ONLY: &str = "Known systems only. A cutoff on a star class, body count, population, allegiance or observation time excludes systems where that value is unknown.";

/// Bounds on the work of one search. A search that reaches one returns the
/// exact results within the distance it covered.
#[derive(Debug, Clone, Copy)]
pub struct SystemSearchBudget {
	/// Systems read in nearest-first order.
	pub visits: usize,
	/// Systems read by name before a prefix counts as too broad for that path.
	pub names: usize,
	/// Time after which no further batch starts. The last batch can add two
	/// seconds, its statement timeout.
	pub time: Duration,
}

impl Default for SystemSearchBudget {
	fn default() -> Self {
		Self {
			visits: 200_000,
			names: 2000,
			time: Duration::from_millis(3500),
		}
	}
}

/// An index that returns systems in the order a search needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessPath {
	/// By name, for a prefix.
	Name,
	/// Nearest first among populated or allied systems.
	Settled,
	/// Nearest first among systems with a star class, body count or population.
	Described,
	/// Nearest first among all systems.
	Every,
}

impl AccessPath {
	const fn index(self) -> &'static str {
		match self {
			Self::Name => "galaxy_system_prefix",
			Self::Settled => "galaxy_system_settled_xz",
			Self::Described => "galaxy_system_described_xz",
			Self::Every => "galaxy_system_xz",
		}
	}

	/// The predicate repeats the partial index predicate literally, so the
	/// planner can prove that the index holds every possible match.
	fn sql(self) -> String {
		let predicate = match self {
			Self::Name => {
				// No box excludes wild coordinates here, and their distance can overflow.
				return SEARCH.replace(PLANE_DISTANCE, "NULL::float8").replace(
					ACCESS_PATH,
					"lower(data->>'name') LIKE lower($4) ORDER BY lower(data->>'name') USING ~<~",
				);
			}
			Self::Settled => "(data->'population' > '0'::jsonb OR data->>'allegiance' <> '') AND",
			Self::Described => "data ?| '{mainStarClass,bodyCount,population}'::text[] AND",
			Self::Every => "",
		};
		SEARCH
			.replace(
				PLANE_DISTANCE,
				"point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8) <-> point($1,$2)",
			)
			.replace(
				ACCESS_PATH,
				&format!(
					"{predicate} point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8)
					<@ box(point($1-$3,$2-$3),point($1+$3,$2+$3))
				ORDER BY point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8)
					<-> point($1,$2)"
				),
			)
	}

	/// The most selective nearest-first path whose index holds every match.
	fn nearest(query: &SystemQuery) -> Self {
		if query.min_population.is_some_and(|n| n > 0) || !query.allegiances.is_empty() {
			Self::Settled
		} else if !query.star_classes.is_empty()
			|| query.min_bodies.is_some()
			|| query.max_bodies.is_some()
			|| query.min_population.is_some()
			|| query.max_population.is_some()
		{
			Self::Described
		} else {
			Self::Every
		}
	}
}

/// Values bound to the search statement, in placeholder order.
struct Cutoffs {
	x: f64,
	z: f64,
	half_width: f64,
	name: Option<String>,
	star_classes: Option<Vec<String>>,
	min_population: Option<i64>,
	max_population: Option<i64>,
	allegiances: Option<Vec<String>>,
	min_bodies: Option<i64>,
	max_bodies: Option<i64>,
	seen_after: Option<String>,
	seen_before: Option<String>,
}

impl Cutoffs {
	fn new(query: &SystemQuery, center: [f64; 3], now: DateTime<Utc>) -> Result<Self> {
		let list = |values: Vec<String>| (!values.is_empty()).then_some(values);
		let count = |n: Option<u64>| n.map(i64::try_from).transpose();
		let [seen_after, seen_before] = seen_within(query.max_age_seconds, now)?;
		let not_seen_since = count(query.min_age_seconds)?
			.map(|seconds| canonical(now - TimeDelta::seconds(seconds)));
		Ok(Self {
			x: center[0],
			z: center[2],
			half_width: half_width(query.radius().unwrap_or(f64::INFINITY)),
			name: query
				.name_prefix
				.as_deref()
				.map(|prefix| prefix_pattern(prefix.trim())),
			star_classes: list(query.star_classes.clone()),
			min_population: count(query.min_population)?,
			max_population: count(query.max_population)?,
			allegiances: list(
				query
					.allegiances
					.iter()
					.map(|a| a.trim().to_lowercase())
					.collect(),
			),
			min_bodies: query.min_bodies.map(i64::from),
			max_bodies: query.max_bodies.map(i64::from),
			seen_after,
			seen_before: not_seen_since.or(seen_before),
		})
	}

	fn bind<'q>(
		&'q self,
		sql: &'q str,
	) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
		sqlx::query(sql)
			// Cursor statements are planned for their values on every execution.
			.persistent(false)
			.bind(self.x)
			.bind(self.z)
			.bind(self.half_width)
			.bind(&self.name)
			.bind(&self.star_classes)
			.bind(self.min_population)
			.bind(self.max_population)
			.bind(&self.allegiances)
			.bind(self.min_bodies)
			.bind(self.max_bodies)
			.bind(&self.seen_after)
			.bind(&self.seen_before)
	}
}

/// Find the nearest systems that satisfy every cutoff.
///
/// A name prefix shared by few systems is read through the name index. Any
/// other search reads systems nearest first through the most selective index
/// that is installed.
///
/// # Errors
/// Returns an error if the query or resolved coordinates are invalid, the store
/// uses the tiered layout or lacks `galaxy_system_xz`, or the database fails or
/// times out before any system was read.
pub async fn find_system(
	db: &mut PgConnection,
	query: &SystemQuery,
	center: [f64; 3],
	budget: SystemSearchBudget,
) -> Result<Value> {
	ensure!(
		query.is_valid() && center.iter().all(|n| n.abs() <= EXTENT),
		"invalid system query"
	);
	// System attributes are projected only into the legacy entity rows.
	ensure!(
		!crate::tiered::enabled(db).await?,
		"system search requires the legacy galaxy layout"
	);
	let now = Utc::now();
	let cutoffs = Cutoffs::new(query, center, now)?;
	let started = Instant::now();
	let nearest = || -> Result<Nearest> {
		Ok(Nearest::new(
			center,
			query.radius().unwrap_or(f64::INFINITY),
			usize::try_from(query.limit)?,
		))
	};
	let indexes: Vec<String> = sqlx::query_scalar(
		"SELECT c.relname::text FROM pg_catalog.pg_index i
		 JOIN pg_catalog.pg_class c ON c.oid=i.indexrelid
		 WHERE i.indrelid=to_regclass('edda_galaxy.entity')
			AND i.indisvalid AND i.indisready AND i.indislive",
	)
	.fetch_all(&mut *db)
	.await?;
	let installed = |path: AccessPath| indexes.iter().any(|name| name == path.index());

	if query.name_prefix.is_some() && installed(AccessPath::Name) {
		let mut named = nearest()?;
		let limits = Limits {
			visits: budget.names,
			batch: MAX_BATCH,
			started,
			// Leave time for the nearest-first search that a broad prefix needs.
			time: budget.time / 2,
			statement_timeout_ms: NAME_TIMEOUT_MS,
		};
		let declare = AccessPath::Name.sql();
		match scan(db, cutoffs.bind(&declare), limits, &mut named).await {
			Ok(outcome @ Outcome::Complete(_)) => {
				let rows = named.into_rows(outcome, now);
				return Ok(response(&rows, center, query.radius(), true, &[KNOWN_ONLY]));
			}
			// Too many names or too slow: the prefix is an ordinary cutoff below.
			Ok(Outcome::Partial(_)) => {}
			Err(error) if error.downcast_ref::<sqlx::Error>().is_some_and(timed_out) => {}
			Err(error) => return Err(error),
		}
	}

	let wanted = AccessPath::nearest(query);
	let path = if installed(wanted) {
		wanted
	} else {
		AccessPath::Every
	};
	if !installed(path) {
		bail!(
			"system search requires the {} index; run the online galaxy migration",
			path.index()
		);
	}
	let mut limitations = Vec::new();
	if path != wanted {
		limitations.push(
			"The index for these cutoffs is not installed, so the search reads every system and may stop sooner.",
		);
	}
	let mut found = nearest()?;
	let limits = Limits {
		visits: budget.visits,
		batch: MAX_BATCH,
		started,
		time: budget.time,
		statement_timeout_ms: STATEMENT_TIMEOUT_MS,
	};
	let declare = path.sql();
	let outcome = scan(db, cutoffs.bind(&declare), limits, &mut found).await?;
	let (reached, complete) = match outcome {
		// Without a radius, no distance bounds a finished search.
		Outcome::Complete(reached) => (query.radius().map(|_| reached), true),
		Outcome::Partial(reached) => {
			limitations.push(STOPPED);
			if query.name_prefix.is_some() {
				limitations.push(
					"This name prefix could not be searched by name alone, so systems were read nearest first. A longer prefix may be found at any distance.",
				);
			}
			(Some(reached), false)
		}
	};
	limitations.push(KNOWN_ONLY);
	let rows = found.into_rows(outcome, now);
	Ok(response(&rows, center, reached, complete, &limitations))
}

#[cfg(test)]
mod tests;
