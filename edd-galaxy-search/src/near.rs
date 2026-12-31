//! Walking outward from a point.
use crate::{
	Found, Refused,
	measure::{self, Stop, Strategy},
	resume,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection, Postgres, QueryBuilder, Row, postgres::PgRow};
use std::{
	pin::Pin,
	time::{Duration, Instant},
};

/// Minimum time left to start a shell query.
pub(crate) const MIN_SHELL_TIME: Duration = Duration::from_millis(50);

/// Edge of a map cell in light-years, as in `galaxy.cell`.
pub(crate) const CELL: f64 = 32.0;
/// About how many cells one statement may read.
const MOST_CELLS: f64 = 20_000.0;

/// Where to search, and how many rows to answer with.
///
/// [`Around::near`](crate::Around::near) makes one from a request. A value that was made
/// with [`Near::new`] is within the bounds that the searches accept.
///
/// ```
/// use edd_galaxy_search::Near;
/// let nearby = Near::new([0.0; 3], 100.0, 20)?;
/// assert_eq!(nearby.limit(), 20);
/// assert!(Near::new([0.0; 3], 100.0, 101).is_err());
/// # Ok::<(), anyhow::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Near {
	// Searches in this crate also fill these in directly, for example with a radius
	// from a filter, so what takes a `Near` still has to call `check`.
	/// Light-years from Sol.
	pub(crate) center: [f64; 3],
	pub(crate) radius_ly: f64,
	pub(crate) limit: usize,
}

/// What a statement about one shell needs to know.
pub(crate) struct Shell {
	/// The map cells to read, or the stations if they are known already. With
	/// neither only the distance counts.
	cells: Vec<i32>,
	stations: Option<Vec<i64>>,
	pub center: [f64; 3],
	/// Only what is farther away than this.
	pub inner: f64,
	/// Nothing that is farther away than this.
	pub outer: f64,
}

impl Near {
	/// An area around a point, checked.
	///
	/// `center` is in light-years from Sol as `[x, y, z]`.
	///
	/// # Errors
	/// Returns [`Refused`] if a coordinate is not a number or is outside of -100,000 to
	/// 100,000, if the radius is not 0 to 100,000 light-years, or if the
	/// limit is not 1 to 100.
	pub fn new(center: [f64; 3], radius_ly: f64, limit: usize) -> Result<Self, Refused> {
		let near = Self {
			center,
			radius_ly,
			limit,
		};
		near.check()?;
		Ok(near)
	}

	/// The position to search around, in light-years from Sol as `[x, y, z]`.
	#[must_use]
	pub const fn center(&self) -> [f64; 3] {
		self.center
	}

	/// How far to look, in light-years.
	#[must_use]
	pub const fn radius_ly(&self) -> f64 {
		self.radius_ly
	}

	/// The most rows in the answer.
	#[must_use]
	pub const fn limit(&self) -> usize {
		self.limit
	}

	/// The limit as SQL takes it.
	pub(crate) fn sql_limit(&self) -> Result<i64> {
		Ok(i64::try_from(self.limit)?)
	}

	/// The same area with another radius in light-years.
	///
	/// # Errors
	/// Returns [`Refused`] if the radius is outside the bounds of [`Near::new`].
	pub fn with_radius(self, radius_ly: f64) -> Result<Self, Refused> {
		Self::new(self.center, radius_ly, self.limit)
	}

	/// The same area with another limit.
	///
	/// # Errors
	/// Returns [`Refused`] if the limit is outside the bounds of [`Near::new`].
	pub fn with_limit(self, limit: usize) -> Result<Self, Refused> {
		Self::new(self.center, self.radius_ly, limit)
	}

	pub(crate) fn check(&self) -> std::result::Result<(), Refused> {
		if !self
			.center
			.iter()
			.all(|at| at.is_finite() && at.abs() <= 100_000.0)
		{
			return Err(Refused("the center is not in the galaxy".into()));
		}
		if !(0.0..=100_000.0).contains(&self.radius_ly) {
			return Err(Refused("the radius must be 0 to 100000 light-years".into()));
		}
		if !(1..=100).contains(&self.limit) {
			return Err(Refused("the limit must be 1 to 100".into()));
		}
		Ok(())
	}
}

impl<'de> Deserialize<'de> for Near {
	fn deserialize<D: serde::Deserializer<'de>>(
		deserializer: D,
	) -> std::result::Result<Self, D::Error> {
		#[derive(Deserialize)]
		struct Bounds {
			center: [f64; 3],
			radius_ly: f64,
			limit: usize,
		}
		let bounds = Bounds::deserialize(deserializer)?;
		Self::new(bounds.center, bounds.radius_ly, bounds.limit).map_err(serde::de::Error::custom)
	}
}

impl Shell {
	pub(crate) fn new(center: [f64; 3], inner: f64, outer: f64) -> Self {
		let cell = |at: f64| (at / CELL).floor();
		let range = |axis: usize| {
			let (from, to) = (cell(center[axis] - outer), cell(center[axis] + outer));
			std::iter::successors(Some(from), |at| Some(at + 1.0)).take_while(move |&at| at <= to)
		};
		// Distances from the center to the nearest and the farthest point of a cell.
		let span = |axis: usize, at: f64| {
			let (from, to) = (at * CELL - center[axis], (at + 1.0) * CELL - center[axis]);
			let near = if from > 0.0 { from } else { (-to).max(0.0) };
			(near * near, from.abs().max(to.abs()).powi(2))
		};
		let mut cells = Vec::new();
		for x in range(0) {
			let (near_x, far_x) = span(0, x);
			for z in range(2) {
				let (near_z, far_z) = span(2, z);
				if near_x + near_z > outer * outer {
					continue;
				}
				for y in range(1) {
					let (near_y, far_y) = span(1, y);
					if near_x + near_y + near_z <= outer * outer
						&& far_x + far_y + far_z >= inner * inner
					{
						cells.push(number(x, y, z));
					}
				}
			}
		}
		cells.sort_unstable();
		// Far apart cells of the whole galaxy can share a number.
		cells.dedup();
		Self {
			cells,
			stations: None,
			center,
			inner,
			outer,
		}
	}

	/// The whole radius, for a statement that finds its rows by something else than
	/// their place.
	pub(crate) fn whole(near: &Near) -> Self {
		Self {
			cells: Vec::new(),
			stations: None,
			center: near.center,
			inner: 0.0,
			outer: near.radius_ly,
		}
	}

	/// Some of the cells of the shell, and everything in them from its inner edge out
	/// to this distance. Nothing if it has none of them.
	pub(crate) fn in_cells(&self, outer: f64, wanted: impl Fn(&i32) -> bool) -> Option<Self> {
		let cells: Vec<_> = self.cells.iter().copied().filter(wanted).collect();
		(!cells.is_empty()).then_some(Self {
			cells,
			stations: None,
			outer,
			..*self
		})
	}

	pub(crate) fn cells(&self) -> &[i32] {
		&self.cells
	}

	/// The cells of everything that is not farther than this from some place in the
	/// shell.
	pub(crate) fn cells_around(&self, distance: f64) -> Vec<i32> {
		let inner = (self.inner - distance).max(0.0);
		Self::new(self.center, inner, self.outer + distance).cells
	}

	/// Adds the conditions for the position in a table with `x`, `y` and `z`.
	pub(crate) fn bound(&self, query: &mut QueryBuilder<Postgres>, table: &str) {
		if let Some(stations) = &self.stations {
			query.push(format!("{table}.id = ANY("));
			query.push_bind(stations.clone()).push(") AND ");
		} else if !self.cells.is_empty() {
			query.push(format!(
				"galaxy.cell({table}.x, {table}.y, {table}.z) = ANY("
			));
			query.push_bind(self.cells.clone()).push(") AND ");
		}
		self.distance(query, table);
		query.push(" <= ").push_bind(self.outer);
		if self.inner > 0.0 {
			query.push(" AND ");
			self.distance(query, table);
			query.push(" > ").push_bind(self.inner);
		}
	}

	/// Adds the distance in light-years of a row in such a table.
	pub(crate) fn distance(&self, query: &mut QueryBuilder<Postgres>, table: &str) {
		query.push("sqrt(");
		for (axis, at) in ["x", "y", "z"].into_iter().zip(self.center) {
			if axis != "x" {
				query.push(" + ");
			}
			query.push(format!("({table}.{axis} - "));
			query.push_bind(at);
			query.push("::float8) ^ 2");
		}
		query.push(")");
	}
}

/// `galaxy.cell` for a point.
pub(crate) fn cell_at(at: [f64; 3]) -> i32 {
	let [x, y, z] = at.map(|at| (at / CELL).floor());
	number(x, y, z)
}

/// `galaxy.cell` for a cell instead of a point in it.
#[expect(
	clippy::cast_possible_truncation,
	reason = "the center is checked to be in the galaxy, and the function in SQL wraps too"
)]
pub(crate) fn number(x: f64, y: f64, z: f64) -> i32 {
	((x as i32 & 4095) << 20) | ((z as i32 & 4095) << 8) | ((y as i32 + 128) & 255)
}

/// Which rows are the best.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Best {
	/// The nearest, so the walk ends when there are enough.
	Nearest,
	/// Those with the highest `rank`, so the walk has to see the whole radius.
	Ranked,
}

/// Runs a statement for one shell after the other. Its rows need a column `row`
/// with the answer, `distance` in light-years, and for [`Best::Ranked`] `rank`.
///
/// The future is boxed, because the compiler can't tell of one that contains the
/// closures of its callers that it can move between threads.
///
/// # Errors
/// Returns an error if a statement fails for another reason than the time.
pub(crate) fn walk<'a>(
	db: &'a mut PgConnection,
	near: &'a Near,
	best: Best,
	time: Duration,
	statement: impl Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync + 'a,
) -> Pin<Box<dyn Future<Output = Result<Found>> + Send + 'a>> {
	Box::pin(async move {
		walk_with_execution(
			db,
			near,
			best,
			time,
			&mut resume::Execution::ordinary(),
			statement,
		)
		.await
	})
}

/// Walk with caller-owned continuation state.
pub(crate) fn walk_with_execution<'a>(
	db: &'a mut PgConnection,
	near: &'a Near,
	best: Best,
	time: Duration,
	execution: &'a mut resume::Execution,
	statement: impl Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync + 'a,
) -> Pin<Box<dyn Future<Output = Result<Found>> + Send + 'a>> {
	Box::pin(async move {
		near.check()?;
		let found = walk_unchecked(db, near, best, time, execution, &statement).await?;
		measure::finished(found.search_complete);
		Ok(found)
	})
}

/// Stations that a search reads one by one instead of walking.
pub(crate) const FEW: i64 = 1_000;

/// From this radius in light-years a statement that reads the best first is tried
/// before the walk. Nearer, too few of the best are within the radius, and farther
/// a walk reads too many stations, of which there are a thousand within 16
/// light-years of Sol.
const WIDE: f64 = 10.0;

/// How to search the whole radius at once, without walking.
pub(crate) enum Otherwise {
	/// Selects the IDs of the stations that can match. If there are only a few,
	/// the answer comes from them.
	Few(QueryBuilder<Postgres>),
	/// Gives the answer without the map. If the rows are ranked, it reads the best
	/// first, so a wide radius ends early.
	Whole(QueryBuilder<Postgres>),
}

impl Otherwise {
	fn after_walk(&self) -> Strategy {
		match self {
			Self::Few(_) => Strategy::Few,
			Self::Whole(_) => Strategy::WholeAfterWalk,
		}
	}

	/// The rows of the whole radius, or nothing if this is not the way.
	async fn rows(
		self,
		db: &mut PgConnection,
		near: &Near,
		time: Duration,
		statement: &(dyn Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync),
	) -> Result<Option<Vec<PgRow>>> {
		let mut few = match self {
			Self::Whole(whole) => return run(db, whole, time).await,
			Self::Few(few) => few,
		};
		let start = Instant::now();
		few.push(" LIMIT ").push_bind(FEW + 1);
		let Some(ids) = run(db, few, time).await? else {
			return Ok(None);
		};
		if ids.len() > usize::try_from(FEW)? {
			return Ok(None);
		}
		let ids = ids.iter().map(|row| row.try_get(0));
		let mut all = Shell::whole(near);
		all.stations = Some(ids.collect::<Result<_, _>>()?);
		run(db, statement(&all), time.saturating_sub(start.elapsed())).await
	}
}

/// [`walk`] for stations, with another way to a complete answer. Each way gets
/// half of the time, and what the first leaves goes to the second.
#[cfg(test)]
pub(crate) fn walk_or<'a>(
	db: &'a mut PgConnection,
	near: &'a Near,
	best: Best,
	time: Duration,
	otherwise: Option<Otherwise>,
	statement: impl Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync + 'a,
) -> Pin<Box<dyn Future<Output = Result<Found>> + Send + 'a>> {
	Box::pin(async move {
		walk_or_with_execution(
			db,
			near,
			best,
			time,
			&mut resume::Execution::ordinary(),
			otherwise,
			statement,
		)
		.await
	})
}

/// Walk or try another strategy with explicit continuation state.
pub(crate) fn walk_or_with_execution<'a>(
	db: &'a mut PgConnection,
	near: &'a Near,
	best: Best,
	time: Duration,
	execution: &'a mut resume::Execution,
	otherwise: Option<Otherwise>,
	statement: impl Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync + 'a,
) -> Pin<Box<dyn Future<Output = Result<Found>> + Send + 'a>> {
	Box::pin(async move {
		near.check()?;
		let start = Instant::now();
		let left = || time.saturating_sub(start.elapsed());
		let whole = |rows: Vec<PgRow>| -> Result<Found> {
			measure::stopped(Stop::WholeRadius);
			Ok(Found {
				rows: rows
					.iter()
					.map(|row| row.try_get("row"))
					.collect::<Result<_, _>>()?,
				search_complete: true,
				searched_radius_ly: near.radius_ly,
			})
		};
		// One that goes on has tried the other way already.
		let otherwise = otherwise.filter(|_| !execution.is_resumed());
		let found = match otherwise {
			None => walk_unchecked(db, near, best, time, execution, &statement).await?,
			Some(first @ Otherwise::Whole(_)) if best == Best::Ranked && near.radius_ly >= WIDE => {
				measure::strategy(Strategy::WholeFirst);
				match first.rows(db, near, time / 2, &statement).await? {
					Some(rows) => whole(rows)?,
					None => walk_unchecked(db, near, best, left(), execution, &statement).await?,
				}
			}
			Some(second) => {
				let found = walk_unchecked(db, near, best, time / 2, execution, &statement).await?;
				if found.search_complete {
					found
				} else {
					measure::strategy(second.after_walk());
					match second.rows(db, near, left(), &statement).await? {
						Some(rows) => whole(rows)?,
						None => found,
					}
				}
			}
		};
		if found.search_complete {
			execution.completed();
		}
		measure::finished(found.search_complete);
		Ok(found)
	})
}

/// What was found in a shell.
pub(crate) struct Part {
	/// Rows with what decides their places.
	pub rows: Vec<resume::Ranked>,
	/// Everything up to here was looked at. It is less than the end of the shell if
	/// the time was up before.
	pub reached: f64,
}

/// A part of a shell, or nothing if the time was up before any of it was done.
pub(crate) type Read<'a> = Pin<Box<dyn Future<Output = Result<Option<Part>>> + Send + 'a>>;

/// Reads one shell of a walk after the other.
pub(crate) trait Reader: Send {
	/// About how many cells a shell may have.
	fn most_cells(&self) -> f64 {
		MOST_CELLS
	}

	fn read<'a>(
		&'a mut self,
		db: &'a mut PgConnection,
		shell: &'a Shell,
		time: Duration,
	) -> Read<'a>;
}

/// Reads a shell with one statement.
struct Statement<'s> {
	best: Best,
	statement: &'s (dyn Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync),
}

impl Reader for Statement<'_> {
	fn read<'a>(
		&'a mut self,
		db: &'a mut PgConnection,
		shell: &'a Shell,
		time: Duration,
	) -> Read<'a> {
		Box::pin(async move {
			let Some(found) = run(db, (self.statement)(shell), time).await? else {
				return Ok(None);
			};
			let ranked = found.iter().map(|row| {
				let rank = match self.best {
					Best::Nearest => 0.0,
					Best::Ranked => row.try_get::<f64, _>("rank")?,
				};
				Ok(resume::Ranked {
					rank,
					distance_ly: row.try_get("distance")?,
					row: row.try_get("row")?,
				})
			});
			Ok(Some(Part {
				rows: ranked.collect::<Result<_>>()?,
				reached: shell.outer,
			}))
		})
	}
}

/// Walk already-checked search bounds.
async fn walk_unchecked(
	db: &mut PgConnection,
	near: &Near,
	best: Best,
	time: Duration,
	execution: &mut resume::Execution,
	statement: &(dyn Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync),
) -> Result<Found> {
	walk_shells(
		db,
		near,
		best,
		time,
		execution,
		&mut Statement { best, statement },
	)
	.await
}

/// Trade candidates are internal work, not a public result limit. They cannot
/// be resumed; never put a widened candidate set in a public checkpoint.
pub(crate) async fn walk_candidates(
	db: &mut PgConnection,
	near: &Near,
	candidate_limit: usize,
	time: Duration,
	statement: &(dyn Fn(&Shell) -> QueryBuilder<Postgres> + Send + Sync),
) -> Result<Found> {
	walk_shells_limited(
		db,
		near,
		Best::Nearest,
		time,
		&mut resume::Execution::ordinary(),
		&mut Statement {
			best: Best::Nearest,
			statement,
		},
		candidate_limit,
	)
	.await
}

/// Goes from shell to shell until the best rows are known or the time is up.
pub(crate) async fn walk_shells(
	db: &mut PgConnection,
	near: &Near,
	best: Best,
	time: Duration,
	execution: &mut resume::Execution,
	reader: &mut dyn Reader,
) -> Result<Found> {
	walk_shells_limited(db, near, best, time, execution, reader, near.limit).await
}

async fn walk_shells_limited(
	db: &mut PgConnection,
	near: &Near,
	best: Best,
	time: Duration,
	execution: &mut resume::Execution,
	reader: &mut dyn Reader,
	work_limit: usize,
) -> Result<Found> {
	let start = Instant::now();
	// The distances of the shells follow from this alone, so a walk that goes on has
	// the same ones as a walk that was never interrupted.
	let (mut searched, mut rows) = execution
		.begin(near)?
		.map_or_else(Default::default, resume::Checkpoint::into_parts);
	let mut complete = false;
	measure::strategy(Strategy::Walk);
	while !complete {
		let left = time.saturating_sub(start.elapsed());
		if left < MIN_SHELL_TIME {
			measure::stopped(Stop::BudgetExhausted);
			break;
		}
		// A shell has about twice the space of all before it.
		let step = (searched * 0.45).max(CELL / 2.0);
		let most =
			searched.powi(3) + reader.most_cells() * CELL.powi(3) * 0.75 / std::f64::consts::PI;
		let outer = (searched + step).min(most.cbrt()).min(near.radius_ly);
		let shell = Shell::new(near.center, searched, outer);
		measure::shell();
		let operation = execution.observe_shell(shell.cells.len(), left);
		let read = reader.read(db, &shell, left).await;
		if let Some(operation) = operation {
			use crate::governor::Outcome;
			operation.finish(match &read {
				Ok(Some(_)) => Outcome::Complete,
				Ok(None) => Outcome::Partial,
				Err(_) => Outcome::Error,
			});
		}
		let Some(part) = read? else {
			break;
		};
		rows.extend(part.rows);
		rows.sort_by(|a, b| {
			let by_rank = b.rank.total_cmp(&a.rank);
			by_rank.then(a.distance_ly.total_cmp(&b.distance_ly))
		});
		rows.truncate(work_limit);
		searched = part.reached;
		complete =
			searched >= near.radius_ly || (best == Best::Nearest && rows.len() == work_limit);
	}
	if complete {
		measure::stopped(if searched >= near.radius_ly {
			Stop::RadiusCovered
		} else {
			Stop::EnoughRows
		});
	} else {
		execution.stopped(near, searched, &rows);
	}
	Ok(Found {
		rows: rows.into_iter().map(|found| found.row).collect(),
		search_complete: complete,
		searched_radius_ly: searched,
	})
}

/// Runs one statement, or returns nothing if it takes too long.
pub(crate) async fn run(
	db: &mut PgConnection,
	mut query: QueryBuilder<Postgres>,
	time: Duration,
) -> Result<Option<Vec<PgRow>>> {
	let _measured = measure::statement();
	let mut tx = db.begin().await?;
	// The server cannot know how few rows are left after the cells, and must not
	// read a table with hundreds of millions of rows instead of following keys.
	sqlx::query(
		"SELECT set_config('statement_timeout', $1, true), set_config('enable_seqscan', 'off', true),
			set_config('enable_hashjoin', 'off', true), set_config('enable_mergejoin', 'off', true),
			set_config('jit', 'off', true)",
	)
	.bind(time.as_millis().max(1).to_string())
	.execute(&mut *tx)
	.await?;
	// A statement that is kept can get a plan for any values, which could not use
	// an index for the start of a name.
	let result = query.build().persistent(false).fetch_all(&mut *tx).await;
	let timeout = |error: &sqlx::Error| {
		error
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.is_some_and(|code| code == "57014")
	};
	match result {
		Ok(rows) => {
			tx.commit().await?;
			Ok(Some(rows))
		}
		Err(error) if timeout(&error) => {
			measure::canceled(&error);
			tx.rollback().await?;
			Ok(None)
		}
		Err(error) => Err(error.into()),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn shells_have_every_cell_once_or_more() {
		let center = [100.0, -20.0, 5.0];
		let whole = Shell::new(center, 0.0, 200.0);
		let mut parts = Vec::new();
		for (inner, outer) in [(0.0, 16.0), (16.0, 60.0), (60.0, 200.0)] {
			parts.extend(Shell::new(center, inner, outer).cells);
		}
		parts.sort_unstable();
		parts.dedup();
		assert_eq!(parts, whole.cells);
		let outside = Shell::new(center, 150.0, 200.0).cells;
		assert!(outside.len() < whole.cells.len());
		assert!(!outside.contains(&number(3.0, -1.0, 0.0)));
	}
}
