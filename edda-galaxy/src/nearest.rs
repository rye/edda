//! Nearest-first reads of one spatial index within a work budget.
//!
//! Rows are scattered across the heap, so heap visits dominate the cost of a
//! search. A server-side cursor reads rows by distance on the galaxy plane in
//! small batches and stops at the result limit, the radius or a work budget.
//! Distance on the plane never exceeds the distance in space, so every row
//! nearer than the plane distance reached has been read.
use anyhow::{Result, ensure};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Postgres, Row, postgres::PgArguments};
use std::time::{Duration, Instant};

/// Bound on each coordinate of a center and of a system. A system beyond it has
/// no usable position.
pub(crate) const EXTENT: f64 = 1e7;
/// How far ahead of this clock an observation can be and still count as now.
pub(crate) const CLOCK_TOLERANCE: TimeDelta = TimeDelta::minutes(5);
/// Rows per FETCH, the unit of work between budget checks. An uncached system
/// costs about 1 ms, and over 10 ms on a busy disk. Batches grow only while
/// reads come from memory.
const BATCH: usize = 50;
const CACHED_BATCH: Duration = Duration::from_millis(20);
/// Upper bound of one statement, so a stalled batch cannot consume the deadline.
pub(crate) const STATEMENT_TIMEOUT_MS: i64 = 2000;
pub(crate) const STOPPED: &str = "The search stopped at its work budget: results are complete only nearer than searched_radius_ly.";

pub(crate) fn canonical(time: DateTime<Utc>) -> String {
	time.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// The observation times that satisfy a maximum age, as `[after, before]`. A
/// clock in the future is not evidence that something was seen lately.
pub(crate) fn seen_within(age: Option<u64>, now: DateTime<Utc>) -> Result<[Option<String>; 2]> {
	let Some(age) = age else {
		return Ok([None, None]);
	};
	let after = now - TimeDelta::seconds(i64::try_from(age)?);
	Ok([after, now + CLOCK_TOLERANCE].map(|time| Some(canonical(time))))
}

/// Half the side of the box that prunes the scan. It is wider than the radius by
/// more than any rounding, but never reaches coordinates whose distance can
/// overflow.
pub(crate) fn half_width(radius: f64) -> f64 {
	radius.min(2.0 * EXTENT) + 0.001
}

/// Whether a plane distance exceeds a distance in space by more than the
/// rounding of either, so that nothing unread can still be as near.
pub(crate) fn beyond(planar: f64, distance: f64) -> bool {
	planar > distance * (1.0 + 1e-12)
}

/// Canonical decimal numbers compare by length, then text. A body key is
/// `<system address>:<body ID>`.
fn identity(key: &str) -> impl Ord + '_ {
	let (address, body) = key.split_once(':').unwrap_or((key, ""));
	(address.len(), address, body.len(), body)
}

struct Match {
	/// Compared before the distance. Zero when distance alone ranks matches.
	rank: i64,
	distance: f64,
	key: String,
	found: Value,
}

/// The best matches so far, by rank, distance and identity.
pub(crate) struct Nearest {
	center: [f64; 3],
	radius: f64,
	limit: usize,
	highest: Option<&'static str>,
	matches: Vec<Match>,
}

impl Nearest {
	pub(crate) fn new(center: [f64; 3], radius: f64, limit: usize) -> Self {
		Self {
			center,
			radius,
			limit,
			highest: None,
			matches: Vec::new(),
		}
	}

	/// Ranks matches by the highest value of an integer field before distance.
	pub(crate) fn highest(mut self, field: &'static str) -> Self {
		self.highest = Some(field);
		self
	}

	fn offer(&mut self, key: String, found: Value) -> Result<()> {
		let at = [0, 1, 2].map(|axis| found["coords"][axis].as_f64());
		let [Some(x), Some(y), Some(z)] = at else {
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
		let rank = self
			.highest
			.map_or(0, |field| -found[field].as_i64().unwrap_or(0));
		let position = self.matches.partition_point(|m| {
			m.rank
				.cmp(&rank)
				.then(m.distance.total_cmp(&distance))
				.then_with(|| identity(&m.key).cmp(&identity(&key)))
				.is_lt()
		});
		// A match is out once enough better ones are at least as near, because a
		// partial answer that reaches it reaches all of them.
		let better = self.matches[..position]
			.iter()
			.filter(|m| m.distance <= distance)
			.count();
		if better < self.limit {
			self.matches.insert(
				position,
				Match {
					rank,
					distance,
					key,
					found,
				},
			);
		}
		if self.highest.is_none() {
			self.matches.truncate(self.limit);
		}
		Ok(())
	}

	/// Drops matches that enough settled ones outrank, and returns whether the
	/// results are final. Everything nearer than this plane distance is settled.
	fn settle(&mut self, planar: f64) -> bool {
		let mut settled = 0;
		let last = self.matches.iter().position(|m| {
			settled += usize::from(beyond(planar, m.distance));
			settled == self.limit
		});
		if let Some(last) = last {
			self.matches.truncate(last + 1);
		}
		last.is_some() && self.highest.is_none()
	}

	/// The results of a scan, nearest or highest first, with distances and ages.
	pub(crate) fn into_rows(mut self, outcome: Outcome, now: DateTime<Utc>) -> Vec<Value> {
		if let Outcome::Partial(reached) = outcome {
			// Rows at exactly this plane distance may remain unread.
			self.matches.retain(|m| beyond(reached, m.distance));
		}
		self.matches.truncate(self.limit);
		self.matches
			.into_iter()
			.map(|m| {
				let mut row = m.found;
				let age = row["observed_at"]
					.as_str()
					.and_then(|at| DateTime::parse_from_rfc3339(at).ok())
					.map(|at| now - at.to_utc())
					.filter(|age| *age >= -CLOCK_TOLERANCE)
					.map(|age| age.num_seconds().max(0));
				row["distance_ly"] = json!(m.distance);
				row["observation_age_seconds"] = json!(age);
				row
			})
			.collect()
	}
}

/// How far a scan got.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Outcome {
	/// Every row that could enter the results was read, out to this plane
	/// distance.
	Complete(f64),
	/// The budget ran out at this plane distance.
	Partial(f64),
}

pub(crate) fn timed_out(error: &sqlx::Error) -> bool {
	error
		.as_database_error()
		.and_then(sqlx::error::DatabaseError::code)
		.is_some_and(|code| code == "57014")
}

/// Bounds of one scan.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
	pub(crate) visits: usize,
	/// Rows in the largest batch, reached only while reads come from memory.
	pub(crate) batch: usize,
	pub(crate) started: Instant,
	/// Time after the start when no further batch begins.
	pub(crate) time: Duration,
	pub(crate) statement_timeout_ms: i64,
}

/// Starts a read-only transaction in which an ordered index scan is the only
/// cheap plan, whatever the statistics say.
pub(crate) async fn begin(
	db: &mut PgConnection,
	statement_timeout_ms: i64,
) -> Result<sqlx::Transaction<'_, Postgres>> {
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
	.bind(statement_timeout_ms)
	.execute(&mut *tx)
	.await?;
	Ok(tx)
}

/// Reads rows until the results are settled or the budget ends. A timeout before
/// the first batch arrives is an error.
///
/// `declare` opens the cursor `nearest` over the key, the plane distance and, for
/// a row that satisfies every cutoff, its JSON facts with `coords`. Rows come in
/// order of plane distance. A scan in any other order leaves it null, and then
/// only the end of the cursor completes the scan.
pub(crate) async fn scan(
	db: &mut PgConnection,
	declare: sqlx::query::Query<'_, Postgres, PgArguments>,
	limits: Limits,
	nearest: &mut Nearest,
) -> Result<Outcome> {
	let mut tx = begin(db, limits.statement_timeout_ms).await?;
	declare.execute(&mut *tx).await?;
	let outcome = read(&mut tx, limits, nearest).await;
	// Also clears the failed transaction after a statement timeout.
	tx.rollback().await?;
	outcome
}

async fn read(db: &mut PgConnection, limits: Limits, nearest: &mut Nearest) -> Result<Outcome> {
	let mut batch = BATCH;
	let mut visited = 0;
	let mut reached = 0.0;
	loop {
		let fetching = Instant::now();
		let fetch = format!("FETCH FORWARD {batch} FROM nearest");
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
			limits.batch.min(2 * batch)
		} else {
			BATCH
		};
		if nearest.settle(reached) || beyond(reached, nearest.radius) {
			return Ok(Outcome::Complete(reached.min(nearest.radius)));
		}
		if visited >= limits.visits || limits.started.elapsed() >= limits.time {
			return Ok(Outcome::Partial(reached));
		}
	}
}

/// The response envelope shared by nearest-first searches.
pub(crate) fn response(
	results: &[Value],
	center: [f64; 3],
	searched_radius_ly: Option<f64>,
	search_complete: bool,
	limitations: &[&str],
) -> Value {
	json!({
		"results": results,
		"world": "live",
		"coverage": "partial",
		"center_ly": center,
		"searched_radius_ly": searched_radius_ly,
		"search_complete": search_complete,
		"limitations": limitations,
	})
}
