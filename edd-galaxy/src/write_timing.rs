//! Optional per-task write observer. Callers own collection and publication.
use std::{
	cell::RefCell,
	time::{Duration, Instant},
};

/// Gets every measured phase, and nothing at a [`tick`].
pub type Observer = Box<dyn FnMut(Option<Timing>) + Send>;

/// One run of a phase.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
	pub phase: Phase,
	pub elapsed: Duration,
	/// Zero if it failed.
	pub rows: u64,
	pub has_failed: bool,
}

tokio::task_local! {
	static OBSERVER: RefCell<Observer>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
	Decode,
	Apply,
	Commit,
	Checkpoint,
}

impl Phase {
	pub const ALL: [Self; 4] = [Self::Decode, Self::Apply, Self::Commit, Self::Checkpoint];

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

pub async fn observe<F: Future>(observer: Observer, future: F) -> F::Output {
	OBSERVER.scope(RefCell::new(observer), future).await
}

/// The blocking import parser drives the database futures on this same thread.
pub fn observe_blocking<T>(observer: Observer, work: impl FnOnce() -> T) -> T {
	OBSERVER.sync_scope(RefCell::new(observer), work)
}

pub fn tick() {
	let _ = OBSERVER.try_with(|observer| observer.borrow_mut()(None));
}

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
