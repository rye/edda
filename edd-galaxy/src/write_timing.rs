//! Measures how long the steps of a write to the galaxy database take.
//!
//! The code that writes marks its steps with [`measure`] or [`record`]. A caller that
//! wants to know the times runs that code inside [`observe`] or [`observe_blocking`] with
//! an [`Observer`]. Without one, nothing is measured or kept. This module stores nothing:
//! `edd-galaxy-sync` has an observer that sums the times up and saves them.
//!
//! An observer belongs to one task. A task that is spawned inside it is not observed.
//!
//! ```
//! use edd_galaxy::write_timing::{Phase, measure, observe_blocking, record};
//! use std::{sync::mpsc, time::Instant};
//!
//! let (sender, receiver) = mpsc::channel();
//! let observer = Box::new(move |timing| {
//!     if let Some(timing) = timing {
//!         let _ = sender.send(timing);
//!     }
//! });
//! observe_blocking(observer, || {
//!     let start = Instant::now();
//!     let result: Result<u64, std::io::Error> = Ok(3);
//!     record(Phase::Apply, start, &result, |rows| *rows);
//! });
//!
//! let timing = receiver.recv()?;
//! assert_eq!((timing.phase, timing.rows), (Phase::Apply, 3));
//! assert!(!timing.has_failed);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use std::{
	cell::RefCell,
	time::{Duration, Instant},
};

/// Gets a [`Timing`] for each measured step, and `None` at a [`tick`].
///
/// It runs in the middle of the write, so it should be quick. It must not call
/// [`record`], [`measure`] or [`tick`] itself, which would panic.
pub type Observer = Box<dyn FnMut(Option<Timing>) + Send>;

/// How long one step took, and how it ended.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
	/// What kind of step it was.
	pub phase: Phase,
	/// How long it took.
	pub elapsed: Duration,
	/// How many rows it wrote, as its caller counts them. Zero if it failed.
	pub rows: u64,
	/// Whether it ended with an error.
	pub has_failed: bool,
}

tokio::task_local! {
	static OBSERVER: RefCell<Observer>;
}

/// A kind of step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
	/// Reading a message or a record from its text.
	Decode,
	/// Merging what was read into the tables.
	Apply,
	/// Committing the transaction.
	Commit,
	/// Saving how far the work is.
	Checkpoint,
}

impl Phase {
	/// All phases, in the order in which a write goes through them.
	pub const ALL: [Self; 4] = [Self::Decode, Self::Apply, Self::Commit, Self::Checkpoint];

	/// The name in the database and in reports, such as `decode`.
	#[must_use]
	pub const fn name(self) -> &'static str {
		match self {
			Self::Decode => "decode",
			Self::Apply => "apply",
			Self::Commit => "commit",
			Self::Checkpoint => "checkpoint",
		}
	}
}

/// Runs a future and sends the times of its steps to `observer`.
pub async fn observe<F: Future>(observer: Observer, future: F) -> F::Output {
	OBSERVER.scope(RefCell::new(observer), future).await
}

/// Runs a closure and sends the times of its steps to `observer`.
///
/// It is for work that drives its futures on the current thread, so that they are
/// observed too.
pub fn observe_blocking<T>(observer: Observer, work: impl FnOnce() -> T) -> T {
	OBSERVER.sync_scope(RefCell::new(observer), work)
}

/// Tells the observer that the work goes on, although nothing was written.
///
/// A loop that can be idle for long calls this, so that an observer which sums up by time
/// can finish a period. Without an observer it does nothing.
pub fn tick() {
	let _ = OBSERVER.try_with(|observer| observer.borrow_mut()(None));
}

/// Tells the observer about a step that has ended.
///
/// `start` is when the step began, and `rows` counts what it wrote. Without an observer
/// it does nothing.
pub fn record<T, E>(
	phase: Phase,
	start: Instant,
	result: &Result<T, E>,
	rows: impl FnOnce(&T) -> u64,
) {
	let timing = Timing {
		phase,
		elapsed: start.elapsed(),
		rows: result.as_ref().map_or(0, rows),
		has_failed: result.is_err(),
	};
	let _ = OBSERVER.try_with(|observer| observer.borrow_mut()(Some(timing)));
}

/// Awaits a step of a write, and records its time and rows if somebody observes.
///
/// # Errors
/// Propagates the measured operation's error.
pub async fn measure<T, E>(
	phase: Phase,
	future: impl Future<Output = Result<T, E>>,
	rows: impl FnOnce(&T) -> u64,
) -> Result<T, E> {
	if OBSERVER.try_with(|_| ()).is_err() {
		return future.await;
	}
	let start = Instant::now();
	let result = future.await;
	record(phase, start, &result, rows);
	result
}
