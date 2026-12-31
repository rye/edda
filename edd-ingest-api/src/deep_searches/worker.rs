//! Runs the searches, one after the other.
use super::{
	DeepSearches,
	book::{End, Paused, Reason, Run, Step},
};
use crate::{
	database::{Connection, Snapshot},
	failure::{FailureKind, fail, warn},
	galaxy::{self, Error, error},
};
use axum::{Json, http::StatusCode};
use edd_accounts::{Operation, Resource};
use edd_galaxy_search::Checkpoint;
use std::time::{Duration, Instant};
use tokio::{sync::watch, time::timeout};

/// How often old searches are looked for when nothing happens.
const IDLE: Duration = Duration::from_secs(60);
/// How often a search that is about to start looks whether others need the database.
const CHECK: Duration = Duration::from_millis(100);
/// How long the database may take to say who may do what, or to open a connection.
const ANSWER: Duration = Duration::from_secs(3);
/// What a part of a search may take beyond its time.
const GRACE: Duration = Duration::from_secs(5);
/// Less is not worth a part.
const LEAST: Duration = Duration::from_millis(100);

pub(super) async fn run(deep: DeepSearches, mut shutdown: watch::Receiver<bool>) {
	loop {
		let next = deep.with(|book| {
			book.prune();
			book.take()
		});
		let Ok(Some(run)) = next.await else {
			tokio::select! {
				biased;
				() = stopped(&mut shutdown) => return,
				() = deep.0.added.notified() => {}
				() = tokio::time::sleep(IDLE) => {}
			}
			continue;
		};
		// A search that is dropped closes its connection at once, and the server then ends
		// its statement.
		let (worked, end) = tokio::select! {
			biased;
			() = stopped(&mut shutdown) => {
				let end = End::Stopped(Reason::Restarted);
				let _reported = deep.with(move |book| book.finish(&run, None, &end)).await;
				return;
			}
			// The book knows already.
			() = run.stop.notified() => continue,
			ended = search(&deep, &run) => ended,
		};
		let _reported = deep
			.with(move |book| book.finish(&run, Some(worked), &end))
			.await;
	}
}

async fn stopped(shutdown: &mut watch::Receiver<bool>) {
	// Whoever could say so is gone, or said so.
	let _ended = shutdown.wait_for(|stop| *stop).await;
}

async fn search(deep: &DeepSearches, run: &Run) -> (Duration, End) {
	let mut worked = Duration::ZERO;
	let end = match work(deep, run, &mut worked).await {
		Ok(()) => End::Complete,
		Err(end) => end,
	};
	(worked, end)
}

fn failed((_status, Json(problem)): Error) -> End {
	End::Failed(problem)
}

fn unavailable(cause: &anyhow::Error) -> End {
	failed(galaxy::query_failure(cause))
}

/// Works until the search is complete. Between two parts nobody waits for anything, so the
/// snapshot is only open while it is used.
async fn work(deep: &DeepSearches, run: &Run, worked: &mut Duration) -> Result<(), End> {
	let limits = deep.0.limits;
	wait_for_quiet(deep).await;
	is_allowed(deep, run).await?;
	let mut db = connect(deep).await?;
	let mut snapshot = match timeout(ANSWER, Snapshot::take(&mut db)).await {
		Ok(snapshot) => snapshot.map_err(|cause| unavailable(&cause))?,
		Err(_elapsed) => return Err(too_slow()),
	};
	let mut from = None;
	if let Some(paused) = &run.paused {
		if paused.version != *snapshot.version() {
			return Err(End::Stopped(Reason::DataChanged));
		}
		from = Some(paused.from.clone());
	}
	let (this, at) = (run.clone(), snapshot.at());
	record(deep.with(move |book| book.began(&this, at)).await)?;
	let entry = run
		.commander
		.as_deref()
		.map(|id| deep.0.sources.commanders.choose(Some(id)));
	let body = run.request.to_string();
	let mut longest = limits.part;
	loop {
		let left = run.time.saturating_sub(*worked);
		if left < LEAST {
			return Err(End::Stopped(Reason::TimeLimit));
		}
		let time = longest.min(left);
		let commander = match &entry {
			Some(Ok(entry)) => entry.app(),
			Some(Err(refused)) => Err(*refused),
			None => Err(fail(FailureKind::Forbidden, "no_commander_to_ask")),
		};
		let start = Instant::now();
		let part = galaxy::part(
			snapshot.session(),
			commander,
			run.kind,
			body.as_bytes(),
			from.clone(),
			time,
		);
		let part = timeout(time + GRACE, part).await;
		*worked += start.elapsed();
		let (answer, next) = part.map_err(|_elapsed| too_slow())?;
		let mut answer = answer.map_err(failed)?;
		answer["center_context"] = run.center_context.clone();
		let is_complete = answer["search_complete"] == true;
		let radius = |at: &Option<Checkpoint>| at.as_ref().map(Checkpoint::searched_radius_ly);
		let is_farther = radius(&next) > radius(&from);
		if next.is_some() {
			from = next;
		}
		let paused = from.as_ref().map(|from| Paused {
			from: from.clone(),
			version: snapshot.version().clone(),
		});
		let step = Step {
			answer,
			worked: *worked,
			paused,
		};
		let this = run.clone();
		record(deep.with(move |book| book.progress(&this, step)).await)?.map_err(End::Stopped)?;
		if is_complete {
			// The results are there, whatever becomes of the connection.
			let _ended = timeout(ANSWER, snapshot.end()).await;
			return Ok(());
		}
		if !is_farther && time == longest {
			if longest >= limits.most_part {
				return Err(End::Stopped(Reason::NoProgress));
			}
			longest = (longest * 2).min(limits.most_part);
		}
		is_allowed(deep, run).await?;
		match timeout(ANSWER, snapshot.is_in_the_way()).await {
			Ok(Ok(false)) => {}
			Ok(Ok(true)) => return Err(End::Stopped(Reason::GaveWay)),
			Ok(Err(cause)) => return Err(unavailable(&cause)),
			Err(_elapsed) => return Err(too_slow()),
		}
	}
}

fn too_slow() -> End {
	failed(error(
		StatusCode::SERVICE_UNAVAILABLE,
		"galaxy_query_timeout",
	))
}

/// The book is only unavailable if a use of it has panicked.
fn record<T>(done: Result<T, super::Refusal>) -> Result<T, End> {
	done.map_err(|refusal| failed(refusal.into()))
}

/// Whoever asked for the search has to be allowed to still. If the accounts can't say so,
/// the search ends.
async fn is_allowed(deep: &DeepSearches, run: &Run) -> Result<(), End> {
	let accounts = &deep.0.sources.accounts;
	let may = accounts.may(run.account, Operation::Change, Resource::DeepSearches);
	match timeout(ANSWER, may).await {
		Ok(Ok(true)) => Ok(()),
		Ok(Ok(false)) => Err(End::Stopped(Reason::NotAllowed)),
		Ok(Err(_)) | Err(_) => Err(failed(error(
			StatusCode::SERVICE_UNAVAILABLE,
			"accounts_unavailable",
		))),
	}
}

/// Waits for a moment when nobody searches, but not for long: the search has its own
/// connection, and one processor at most.
async fn wait_for_quiet(deep: &DeepSearches) {
	let start = Instant::now();
	while deep.0.sources.foreground.in_use() > 0 && start.elapsed() < deep.0.limits.quiet {
		tokio::time::sleep(CHECK).await;
	}
}

async fn connect(deep: &DeepSearches) -> Result<Connection, End> {
	match timeout(ANSWER * 2, deep.0.sources.reader.connect()).await {
		Ok(Ok(Some(db))) => Ok(db),
		Ok(Ok(None)) => Err(failed(error(
			StatusCode::SERVICE_UNAVAILABLE,
			"typed_galaxy_unavailable",
		))),
		Ok(Err(cause)) => Err(unavailable(&cause)),
		Err(_elapsed) => {
			warn(
				"cannot connect to the galaxy database for a deep search",
				anyhow::anyhow!("the galaxy database didn't answer"),
			);
			Err(too_slow())
		}
	}
}
