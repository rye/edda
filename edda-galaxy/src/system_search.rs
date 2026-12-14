//! Nearest live systems that satisfy optional cutoffs.
//!
//! System rows are scattered across the heap, so heap visits dominate the cost
//! of a search. A server-side cursor reads systems by distance on the galaxy
//! plane in small batches and stops at the result limit, the radius or a work
//! budget. Distance on the plane never exceeds the distance in space, so every
//! system nearer than the plane distance reached has been read.
use crate::directory::prefix_pattern;
use anyhow::{Result, bail, ensure};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use edda_domain::query::SystemQuery;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::time::{Duration, Instant};

const SEARCH: &str = include_str!("system_search.sql");
const ACCESS_PATH: &str = "/* access path */";
const PLANE_DISTANCE: &str = "/* plane distance */";
/// Bound on each coordinate of a center and of a system. A system beyond it has
/// no usable position.
const EXTENT: f64 = 1e7;
/// How far ahead of this clock an observation can be and still count as now.
const CLOCK_TOLERANCE: TimeDelta = TimeDelta::minutes(5);
/// Systems per FETCH, the unit of work between budget checks. An uncached
/// system costs about 1 ms, and over 10 ms on a busy disk. Batches grow only
/// while reads come from memory.
const BATCH: usize = 50;
const MAX_BATCH: usize = 200;
const CACHED_BATCH: Duration = Duration::from_millis(20);
/// Upper bound of one statement, so a stalled batch cannot consume the deadline.
const STATEMENT_TIMEOUT_MS: i64 = 2000;
/// The same for a read by name, which a nearest-first batch may still follow.
const NAME_TIMEOUT_MS: i64 = 1000;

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

fn canonical(time: DateTime<Utc>) -> String {
	time.to_rfc3339_opts(SecondsFormat::Nanos, true)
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
		let clock = |age: Option<u64>| -> Result<Option<String>> {
			Ok(count(age)?.map(|seconds| canonical(now - TimeDelta::seconds(seconds))))
		};
		Ok(Self {
			x: center[0],
			z: center[2],
			// The box only prunes the scan. Widen it past any rounding of its
			// edges, but never to wild coordinates whose distance can overflow.
			half_width: query.radius().unwrap_or(f64::INFINITY).min(2.0 * EXTENT) + 0.001,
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
			seen_after: clock(query.max_age_seconds)?,
			seen_before: match (query.min_age_seconds, query.max_age_seconds) {
				// A clock in the future is not evidence that a system was seen lately.
				(None, Some(_)) => Some(canonical(now + CLOCK_TOLERANCE)),
				(age, _) => clock(age)?,
			},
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

/// Whether a plane distance exceeds a distance in space by more than the
/// rounding of either, so that nothing unread can still be as near.
fn beyond(planar: f64, distance: f64) -> bool {
	planar > distance * (1.0 + 1e-12)
}

/// The nearest matches so far, ordered by distance and then by address.
struct Nearest {
	center: [f64; 3],
	radius: f64,
	limit: usize,
	rows: Vec<(f64, String, Value)>,
}

impl Nearest {
	fn offer(&mut self, address: String, found: Value) -> Result<()> {
		let Some(y) = found["coords"][1].as_f64() else {
			return Ok(());
		};
		let (Some(x), Some(z)) = (found["coords"][0].as_f64(), found["coords"][2].as_f64()) else {
			return Ok(());
		};
		// Source coordinates are multiples of 1/32, so equal distances stay equal.
		let distance = [x, y, z]
			.iter()
			.zip(self.center)
			.map(|(at, center)| (at - center).powi(2))
			.sum::<f64>()
			.sqrt();
		ensure!(distance.is_finite(), "invalid system coordinates");
		if distance > self.radius {
			return Ok(());
		}
		// Canonical decimal addresses compare as numbers by length, then text.
		let position = self.rows.partition_point(|(d, a, _)| {
			d.total_cmp(&distance)
				.then_with(|| (a.len(), a).cmp(&(address.len(), &address)))
				.is_lt()
		});
		if position < self.limit {
			self.rows.insert(position, (distance, address, found));
			self.rows.truncate(self.limit);
		}
		Ok(())
	}

	/// Whether no system at this plane distance or beyond can enter the results.
	fn complete_at(&self, planar: f64) -> bool {
		self.rows.len() == self.limit
			&& self.rows.last().is_some_and(|(d, _, _)| beyond(planar, *d))
	}

	fn into_json(self, now: DateTime<Utc>) -> Vec<Value> {
		self.rows
			.into_iter()
			.map(|(distance, address, mut row)| {
				let age = row["observed_at"]
					.as_str()
					.and_then(|at| DateTime::parse_from_rfc3339(at).ok())
					.map(|at| now - at.to_utc())
					.filter(|age| *age >= -CLOCK_TOLERANCE)
					.map(|age| age.num_seconds().max(0));
				row["system_address"] = json!(address);
				row["distance_ly"] = json!(distance);
				row["observation_age_seconds"] = json!(age);
				row
			})
			.collect()
	}
}

/// How far a scan got.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
	/// Every candidate that could enter the results was read, out to this
	/// plane distance.
	Complete(f64),
	/// The budget ran out at this plane distance.
	Partial(f64),
}

fn timed_out(error: &sqlx::Error) -> bool {
	error
		.as_database_error()
		.and_then(sqlx::error::DatabaseError::code)
		.is_some_and(|code| code == "57014")
}

struct Scan<'a> {
	cutoffs: &'a Cutoffs,
	budget: SystemSearchBudget,
	started: Instant,
}

impl Scan<'_> {
	/// Reads systems through one index until the results are settled or the
	/// budget ends. A timeout before the first batch arrives is an error.
	async fn run(
		&self,
		db: &mut PgConnection,
		path: AccessPath,
		nearest: &mut Nearest,
	) -> Result<Outcome> {
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION READ ONLY")
			.execute(&mut *tx)
			.await?;
		sqlx::query(
			"SELECT set_config('enable_seqscan','off',true),
				set_config('enable_bitmapscan','off',true),
				set_config('enable_sort','off',true),
				set_config('jit','off',true),
				set_config('statement_timeout',least(nullif(setting::bigint,0),$1)::text,true)
			 FROM pg_catalog.pg_settings WHERE name='statement_timeout'",
		)
		.bind(match path {
			AccessPath::Name => NAME_TIMEOUT_MS,
			_ => STATEMENT_TIMEOUT_MS,
		})
		.execute(&mut *tx)
		.await?;
		let declare = path.sql();
		self.cutoffs.bind(&declare).execute(&mut *tx).await?;
		let outcome = self.read(&mut tx, path, nearest).await;
		// Also clears the failed transaction after a statement timeout.
		tx.rollback().await?;
		outcome
	}

	async fn read(
		&self,
		db: &mut PgConnection,
		path: AccessPath,
		nearest: &mut Nearest,
	) -> Result<Outcome> {
		let (visits, time) = match path {
			// Leave time for the nearest-first search that a broad prefix needs.
			AccessPath::Name => (self.budget.names, self.budget.time / 2),
			_ => (self.budget.visits, self.budget.time),
		};
		let mut batch = BATCH;
		let mut visited = 0;
		let mut reached = 0.0;
		loop {
			let fetching = Instant::now();
			let fetch = format!("FETCH FORWARD {batch} FROM system_search");
			let fetched = sqlx::query(&fetch)
				.persistent(false)
				.fetch_all(&mut *db)
				.await;
			let rows = match fetched {
				Ok(rows) => rows,
				Err(error) if visited > 0 && timed_out(&error) => {
					return Ok(Outcome::Partial(reached));
				}
				Err(error) => return Err(error.into()),
			};
			for row in &rows {
				// The name path reports no plane distance.
				if let Some(planar) = row.try_get(1)? {
					reached = planar;
				}
				if let Some(found) = row.try_get::<Option<Value>, _>(2)? {
					nearest.offer(row.try_get(0)?, found)?;
				}
			}
			visited += rows.len();
			if rows.len() < batch {
				return Ok(Outcome::Complete(nearest.radius));
			}
			batch = if fetching.elapsed() < CACHED_BATCH {
				MAX_BATCH.min(2 * batch)
			} else {
				BATCH
			};
			// Only the nearest-first paths can rule out systems not yet read.
			if path != AccessPath::Name
				&& (beyond(reached, nearest.radius) || nearest.complete_at(reached))
			{
				return Ok(Outcome::Complete(reached.min(nearest.radius)));
			}
			if visited >= visits || self.started.elapsed() >= time {
				return Ok(Outcome::Partial(reached));
			}
		}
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
	let scan = Scan {
		cutoffs: &cutoffs,
		budget,
		started: Instant::now(),
	};
	let nearest = || -> Result<Nearest> {
		Ok(Nearest {
			center,
			radius: query.radius().unwrap_or(f64::INFINITY),
			limit: usize::try_from(query.limit)?,
			rows: Vec::new(),
		})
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
		match scan.run(db, AccessPath::Name, &mut named).await {
			Ok(Outcome::Complete(_)) => {
				return Ok(response(
					named,
					now,
					center,
					query.radius(),
					true,
					Vec::new(),
				));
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
	let (reached, complete) = match scan.run(db, path, &mut found).await? {
		// Without a radius, no distance bounds a finished search.
		Outcome::Complete(reached) => (query.radius().map(|_| reached), true),
		Outcome::Partial(reached) => {
			// Systems at exactly this plane distance may remain unread.
			found
				.rows
				.retain(|(distance, _, _)| beyond(reached, *distance));
			limitations.push(
				"The search stopped at its work budget: results are complete only nearer than searched_radius_ly.",
			);
			if query.name_prefix.is_some() {
				limitations.push(
					"This name prefix could not be searched by name alone, so systems were read nearest first. A longer prefix may be found at any distance.",
				);
			}
			(Some(reached), false)
		}
	};
	Ok(response(found, now, center, reached, complete, limitations))
}

fn response(
	nearest: Nearest,
	now: DateTime<Utc>,
	center: [f64; 3],
	searched_radius_ly: Option<f64>,
	search_complete: bool,
	mut limitations: Vec<&str>,
) -> Value {
	limitations.push(
		"Known systems only. A cutoff on a star class, body count, population, allegiance or observation time excludes systems where that value is unknown.",
	);
	json!({
		"results": nearest.into_json(now),
		"world": "live",
		"coverage": "partial",
		"center_ly": center,
		"searched_radius_ly": searched_radius_ly,
		"search_complete": search_complete,
		"limitations": limitations,
	})
}

#[cfg(test)]
mod tests;
