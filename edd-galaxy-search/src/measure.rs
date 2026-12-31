//! Counts what a search did in the database, and says why it stopped.
//!
//! A caller runs a search inside [`Meter::scope`] and reads [`Meter::work`] when it
//! ends, also when it was dropped halfway. Without a meter nothing is measured.
//! Nothing here reads the database or changes what a search does, and the work holds no
//! value of a request.
//!
//! The searches near a point are measured. Not every other function of this crate is.
//! For example, [`read_batch`](crate::read_batch) counts nothing.
//!
//! Two more things are here, which most callers do not need:
//!
//! - [`Shape`] says what kind of request it was, without its names and numbers.
//! - An [`Outline`] keeps enough of an answer to compare it with a second answer to the
//!   same request, for example to find out whether more time gives a better one. It has
//!   to be asked for with [`Meter::with_outline`], and it knows the place of the request.
//!   [`can_compare`], [`outlined`], [`Difference`] and [`Origin`] belong to it.
use crate::{
	CarrierMaterialFound, Found, HotspotAnswer, MarketFound, Materials, Near, Opportunities,
	SearchError, StationFound,
};
use serde::Serialize;
use serde_json::Value;
use sqlx::error::DatabaseError;
use std::{
	borrow::Cow,
	collections::BTreeSet,
	sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
	time::{Duration, Instant},
};

mod outline;
mod shape;
pub use outline::{Both, Difference, Outline, Winner};
pub(crate) use shape::category;
pub use shape::{Shape, can_compare};

tokio::task_local! {
	static METER: Meter;
}

/// Who waits for the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Origin {
	/// Somebody asked for it.
	Foreground,
	/// A comparison that nobody waits for.
	Background,
}

/// Why a search ended, or why it could not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
	/// It had the nearest rows asked for before it reached the radius.
	EnoughRows,
	/// The walk reached the radius.
	RadiusCovered,
	/// One statement answered for the whole radius.
	WholeRadius,
	/// The time was up between two statements.
	BudgetExhausted,
	/// The server ended a statement at its time limit.
	StatementTimeout,
	/// Somebody canceled a statement.
	StatementCanceled,
	/// The server ended a statement and did not say why in words known here.
	StatementEnded,
	/// The caller's own limit for the whole request passed.
	RequestDeadline,
	/// No connection became free, or could be opened, in time.
	PoolTimeout,
	/// The request makes no sense, or names something unknown.
	Refused,
	/// Something else that the request needs could not be read.
	Unavailable,
	/// The database failed in another way.
	UnexpectedError,
	/// The caller went away first.
	Abandoned,
}

impl Stop {
	/// Why the server ended a statement. The code is the same for each cause, and
	/// only the text tells them apart.
	fn canceled(error: &dyn DatabaseError) -> Option<Self> {
		(error.code().as_deref() == Some("57014")).then(|| {
			let text = error.message();
			if text.contains("statement timeout") {
				Self::StatementTimeout
			} else if text.contains("user request") {
				Self::StatementCanceled
			} else {
				Self::StatementEnded
			}
		})
	}
}

/// A way to look for rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
	/// The systems whose names start with the text.
	Names,
	/// The whole radius with one statement, before a walk.
	WholeFirst,
	/// Shells of map cells from the inside out.
	Walk,
	/// The few stations that can match, after a walk ran out of time.
	Few,
	/// The whole radius with one statement, after a walk ran out of time.
	WholeAfterWalk,
}

/// What was done for one request so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
	/// Time spent waiting for a connection, or nothing if none was asked for.
	/// Opening and checking a new connection counts too.
	pub pool_wait: Option<Duration>,
	/// Time spent on statements, as seen from here: it includes the network and
	/// reading the rows.
	pub statement_time: Duration,
	/// Statements that look something up. Those that only begin, set up or end a
	/// transaction are not counted.
	pub statements: u32,
	/// Shells of map cells begun.
	pub shells: u32,
	/// Searches run for the request. Some requests search again around each row.
	pub searches: u32,
	/// Those of them that did not look everywhere they had to.
	pub incomplete_searches: u32,
	/// The ways in which rows were looked for so far.
	pub strategies: BTreeSet<Strategy>,
	/// How much the answer has. `None` until [`answered`] was called.
	pub answer: Option<Extent>,
	last: Option<Stop>,
	complete: Option<Stop>,
	incomplete: Option<Stop>,
	failed: Option<Stop>,
}

/// How much an answer has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
	/// Rows, those of all lists together.
	pub rows: usize,
	/// The part of the radius that it covers, from 0 to 1.
	pub radius_share: f64,
}

impl Work {
	/// Whether every search for the request looked everywhere it had to.
	#[must_use]
	pub fn is_complete(&self) -> bool {
		self.incomplete_searches == 0
	}

	/// Why the search ended: the first one, or the first that is not complete.
	#[must_use]
	pub fn stop(&self) -> Option<Stop> {
		if self.is_complete() {
			self.complete
		} else {
			self.incomplete
		}
	}

	/// Why there is no answer, if that is known.
	#[must_use]
	pub fn failure(&self) -> Option<Stop> {
		self.failed
	}
}

/// Collects the work of one request.
///
/// A clone counts for the same request as the original.
///
/// ```no_run
/// use edd_galaxy_search::{Near, SearchError, SystemSearch, find_systems, measure};
/// use std::time::Duration;
///
/// # async fn search(db: &mut sqlx::PgConnection) -> Result<(), SearchError> {
/// let meter = measure::Meter::default();
/// let near = Near::new([0.0; 3], 100.0, 20)?;
/// let found = meter
///     .scope(async {
///         let filter = SystemSearch::default();
///         let found = find_systems(db, &filter, &near, Duration::from_secs(4)).await?;
///         measure::answered(&found, near.radius_ly());
///         Ok::<_, SearchError>(found)
///     })
///     .await?;
/// println!("{} rows after {} statements", found.rows.len(), meter.work().statements);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Default)]
pub struct Meter {
	work: Arc<Mutex<Work>>,
	/// Only for a request that may be compared with another answer.
	outline: Option<Arc<OnceLock<Outline>>>,
}

impl Meter {
	/// A meter that also keeps an outline of the answer that is passed to [`outlined`].
	#[must_use]
	pub fn with_outline() -> Self {
		Self {
			outline: Some(Arc::default()),
			..Self::default()
		}
	}

	/// Whether the meter was made to keep an outline of the answer.
	#[must_use]
	pub fn keeps_outline(&self) -> bool {
		self.outline.is_some()
	}

	/// The outline of the answer, if there is an answer and it was kept.
	#[must_use]
	pub fn outline(&self) -> Option<&Outline> {
		self.outline.as_ref()?.get()
	}

	/// Runs a future whose searches count for this meter.
	pub async fn scope<F: Future>(&self, future: F) -> F::Output {
		METER.scope(self.clone(), future).await
	}

	/// What was done so far. It can be read while the searches still run.
	#[must_use]
	pub fn work(&self) -> Work {
		self.lock().clone()
	}

	fn lock(&self) -> MutexGuard<'_, Work> {
		self.work.lock().unwrap_or_else(PoisonError::into_inner)
	}
}

/// Changes the work of the meter that is in use, if one is.
fn note(change: impl FnOnce(&mut Work)) {
	let _none = METER.try_with(|meter| change(&mut meter.lock()));
}

/// Adds the time until it is dropped, so what is dropped halfway counts too.
#[must_use = "it measures until it is dropped"]
#[derive(Debug)]
pub struct Timed {
	meter: Option<Meter>,
	start: Instant,
	add: fn(&mut Work, Duration),
}

impl Timed {
	fn new(add: fn(&mut Work, Duration)) -> Self {
		Self {
			meter: METER.try_with(Clone::clone).ok(),
			start: Instant::now(),
			add,
		}
	}
}

impl Drop for Timed {
	fn drop(&mut self) {
		if let Some(meter) = &self.meter {
			(self.add)(&mut meter.lock(), self.start.elapsed());
		}
	}
}

/// Pool wait of the current request, if it has been measured.
pub(crate) fn current_pool_wait() -> Option<Duration> {
	METER
		.try_with(|meter| meter.lock().pool_wait)
		.ok()
		.flatten()
}

/// Measures waiting for a connection.
pub fn pool_wait() -> Timed {
	Timed::new(|work, time| *work.pool_wait.get_or_insert_default() += time)
}

/// Counts a statement and measures it.
pub(crate) fn statement() -> Timed {
	note(|work| work.statements = work.statements.saturating_add(1));
	Timed::new(|work, time| work.statement_time += time)
}

pub(crate) fn shell() {
	note(|work| work.shells = work.shells.saturating_add(1));
}

pub(crate) fn strategy(strategy: Strategy) {
	note(|work| {
		work.strategies.insert(strategy);
	});
}

/// Says why a part of a search ended. The last part decides for the search.
pub(crate) fn stopped(stop: Stop) {
	note(|work| work.last = Some(stop));
}

/// Says that the server ended a statement of a search.
pub(crate) fn canceled(error: &sqlx::Error) {
	if let Some(stop) = error.as_database_error().and_then(Stop::canceled) {
		stopped(stop);
	}
}

/// Ends one search.
pub(crate) fn finished(is_complete: bool) {
	note(|work| {
		work.searches = work.searches.saturating_add(1);
		let last = work.last.take();
		if is_complete {
			work.complete = work.complete.or(last);
		} else {
			work.incomplete_searches = work.incomplete_searches.saturating_add(1);
			work.incomplete = work.incomplete.or(last);
		}
	});
}

/// Says that there was no time for a part of the answer.
pub(crate) fn skipped() {
	stopped(Stop::BudgetExhausted);
	finished(false);
}

/// Says that the caller's own limit for the whole request passed.
pub fn deadline() {
	note(|work| work.failed = Some(Stop::RequestDeadline));
}

/// Says why a request has no answer.
pub fn failed(error: &SearchError) {
	let SearchError::Execution(cause) = error else {
		return;
	};
	let stop = match cause
		.chain()
		.find_map(|cause| cause.downcast_ref::<sqlx::Error>())
	{
		Some(sqlx::Error::PoolTimedOut) => Stop::PoolTimeout,
		Some(error) => error
			.as_database_error()
			.and_then(Stop::canceled)
			.unwrap_or(Stop::UnexpectedError),
		None => Stop::UnexpectedError,
	};
	note(|work| work.failed = Some(stop));
}

/// Says what the answer to a search within `radius_ly` has.
pub fn answered(answer: &impl Answer, radius_ly: f64) {
	let reach = answer.reach();
	let extent = Extent {
		rows: reach.rows,
		radius_share: share(reach.searched_radius_ly, radius_ly),
	};
	note(|work| work.answer = Some(extent));
}

fn share(searched: f64, radius_ly: f64) -> f64 {
	if radius_ly > 0.0 {
		(searched / radius_ly).clamp(0.0, 1.0)
	} else {
		1.0
	}
}

/// Keeps an outline of an answer, if the meter is from [`Meter::with_outline`].
///
/// Only the first answer is kept.
///
/// # Errors
/// Returns an error if a row cannot be written as JSON.
pub fn outlined(answer: &impl Answer, near: &Near) -> serde_json::Result<()> {
	METER
		.try_with(|meter| {
			if let Some(kept) = &meter.outline
				&& kept.get().is_none()
			{
				let _already_kept = kept.set(Outline::new(answer, near)?);
			}
			Ok(())
		})
		.unwrap_or(Ok(()))
}

/// The lists of an answer, to make an [`Outline`] of them.
///
/// Each has its rows as JSON, and how far from the center everything was looked at.
pub type OutlineLists<'a> = Vec<(Cow<'a, [Value]>, f64)>;

/// How many rows an answer has, and how far the search looked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
	/// Rows, those of all lists together.
	pub rows: usize,
	/// How far from the center everything was looked at, in light-years. With several
	/// lists it is the shortest of their distances.
	pub searched_radius_ly: f64,
}

/// An answer to a search near a point.
pub trait Answer: Serialize {
	/// How many rows the answer has and how far it looked.
	fn reach(&self) -> Reach;

	/// The rows of each list, the best first, to make an [`Outline`] of them.
	///
	/// # Errors
	/// Returns an error if a row cannot be written as JSON.
	fn lists(&self) -> serde_json::Result<OutlineLists<'_>>;
}

impl Answer for Found {
	fn reach(&self) -> Reach {
		Reach {
			rows: self.rows.len(),
			searched_radius_ly: self.searched_radius_ly,
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		Ok(vec![(Cow::Borrowed(&self.rows), self.searched_radius_ly)])
	}
}

/// The rows of a typed answer, as clients get them.
fn encoded<T: Serialize>(rows: &[T]) -> serde_json::Result<Cow<'static, [Value]>> {
	let rows = rows.iter().map(serde_json::to_value);
	Ok(Cow::Owned(rows.collect::<serde_json::Result<_>>()?))
}

impl Answer for CarrierMaterialFound {
	fn reach(&self) -> Reach {
		Reach {
			rows: self.rows.len(),
			searched_radius_ly: self.searched_radius_ly,
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		Ok(vec![(encoded(&self.rows)?, self.searched_radius_ly)])
	}
}

impl Answer for MarketFound {
	fn reach(&self) -> Reach {
		Reach {
			rows: self.rows.len(),
			searched_radius_ly: self.searched_radius_ly,
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		Ok(vec![(encoded(&self.rows)?, self.searched_radius_ly)])
	}
}

impl Answer for StationFound {
	fn reach(&self) -> Reach {
		Reach {
			rows: self.rows.len(),
			searched_radius_ly: self.searched_radius_ly,
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		Ok(vec![(encoded(&self.rows)?, self.searched_radius_ly)])
	}
}

impl Answer for Opportunities {
	fn reach(&self) -> Reach {
		Reach {
			rows: self.rows.len(),
			searched_radius_ly: self.searched_radius_ly,
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		Ok(vec![(Cow::Borrowed(&self.rows), self.searched_radius_ly)])
	}
}

impl Answer for HotspotAnswer {
	fn reach(&self) -> Reach {
		match self {
			Self::Lists(lists) => {
				let (hotspots, markets) = (&lists.hotspots, &lists.markets);
				let nearer = hotspots.searched_radius_ly.min(markets.searched_radius_ly);
				Reach {
					rows: hotspots.rows.len() + markets.rows.len(),
					searched_radius_ly: nearer,
				}
			}
			Self::Rings(rings) => Reach {
				rows: rings.rings.len(),
				searched_radius_ly: rings.searched_radius_ly,
			},
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		match self {
			Self::Lists(lists) => Ok([lists.hotspots.lists()?, lists.markets.lists()?].concat()),
			Self::Rings(rings) => Ok(vec![(
				Cow::Borrowed(&rings.rings),
				rings.searched_radius_ly,
			)]),
		}
	}
}

impl Answer for Materials {
	fn reach(&self) -> Reach {
		match self {
			Self::Bodies(found) => found.reach(),
			Self::Farms(farms) => farms.candidates.reach(),
		}
	}

	fn lists(&self) -> serde_json::Result<OutlineLists<'_>> {
		match self {
			Self::Bodies(found) => found.lists(),
			Self::Farms(farms) => farms.candidates.lists(),
		}
	}
}

#[cfg(all(test, unix))]
mod tests;
