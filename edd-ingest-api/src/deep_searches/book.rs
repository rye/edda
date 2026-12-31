//! Which searches are kept, which one is next, and what became of each.
//!
//! Everything here is quick except for writing the files, so callers use it away from the
//! async threads ([`super::DeepSearches::with`]).
use super::{Limits, files::Files};
use crate::failure::warn;
use anyhow::Result;
use chrono::{DateTime, Utc};
use edd_galaxy_search::{Checkpoint, DataVersion, SearchKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	collections::{HashMap, VecDeque},
	fmt::Write,
	path::PathBuf,
	sync::Arc,
	time::{Duration, Instant},
};
use tokio::sync::Notify;
use uuid::Uuid;

/// The layout of a file. Files with another one are left alone.
const FORMAT: u32 = 1;
/// Searches that wait for their turn, of everybody together.
pub(super) const MOST_WAITING: usize = 5;
/// Searches that are kept, whatever became of them.
pub(super) const MOST_PER_ACCOUNT: usize = 20;
const MOST: usize = 40;
/// Bytes of results, of one search and of all.
pub(super) const MOST_BYTES: usize = 2 * 1024 * 1024;
const MOST_BYTES_OF_ALL: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
	Queued,
	Running,
	/// The results are the best of the whole radius.
	Complete,
	/// The results, if there are any, are those of the radius that was searched.
	Stopped,
}

/// Why a search stopped before its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
	/// Its owner stopped it.
	Canceled,
	/// It had all the time that one search may take.
	TimeLimit,
	/// The next shell takes longer than one part may.
	NoProgress,
	/// There is no room for the results of the next shell.
	TooLarge,
	/// The API ended meanwhile.
	Restarted,
	/// It was to go on, but the galaxy is no longer the same.
	DataChanged,
	/// Its owner may no longer do this.
	NotAllowed,
	/// Somebody waited for a table that it was reading.
	GaveWay,
	/// See the problem.
	Failed,
}

/// What a file has.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Kept {
	format: u32,
	pub(super) id: String,
	/// Nobody else sees it, administrators included.
	pub(super) account: Uuid,
	/// Whose journal its rows are described with.
	pub(super) commander: Option<String>,
	pub(super) kind: SearchKind,
	/// The request with its center and every default written out.
	pub(super) request: Value,
	/// How its center was found.
	pub(super) center_context: Value,
	/// What the page needs to show it again. The API doesn't read this.
	pub(super) view: Value,
	pub(super) state: State,
	pub(super) reason: Option<Reason>,
	/// The answer that a request would have got in place of this failure.
	pub(super) problem: Option<Value>,
	pub(super) created_at: DateTime<Utc>,
	pub(super) started_at: Option<DateTime<Utc>>,
	pub(super) finished_at: Option<DateTime<Utc>>,
	/// The moment that all results are from.
	pub(super) data_at: Option<DateTime<Utc>>,
	/// Of all runs together.
	pub(super) worked_ms: u64,
	pub(super) searched_radius_ly: f64,
	/// As a request would have got it.
	pub(super) answer: Option<Value>,
}

impl std::fmt::Debug for Kept {
	/// Without what was asked and found, which is private.
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Kept")
			.field("state", &self.state)
			.field("reason", &self.reason)
			.finish_non_exhaustive()
	}
}

impl Kept {
	pub(super) fn is_from(&self, id: &str) -> bool {
		self.format == FORMAT && self.id == id && is_id(id)
	}

	fn is_active(&self) -> bool {
		matches!(self.state, State::Queued | State::Running)
	}

	fn is_same(&self, new: &New) -> bool {
		self.account == new.account
			&& self.commander == new.commander
			&& self.kind == new.kind
			&& self.request == new.request
	}

	fn rows(&self) -> usize {
		let rows = self.answer.as_ref().and_then(|one| one["rows"].as_array());
		rows.map_or(0, Vec::len)
	}

	fn expires_at(&self, limits: &Limits) -> DateTime<Utc> {
		self.finished_at.unwrap_or(self.created_at) + limits.keep
	}
}

/// A search that is to be kept.
#[derive(Clone)]
pub(super) struct New {
	pub(super) account: Uuid,
	pub(super) commander: Option<String>,
	pub(super) kind: SearchKind,
	pub(super) request: Value,
	pub(super) center_context: Value,
	pub(super) view: Value,
}

/// Where a search can go on, as long as the data stay the same. It is only in memory:
/// after a restart the data would hardly ever be the same.
#[derive(Clone)]
pub(super) struct Paused {
	pub(super) from: Checkpoint,
	pub(super) version: DataVersion,
}

struct Job {
	kept: Kept,
	paused: Option<Paused>,
	/// Until when it can go on, once it has stopped.
	until: Option<Instant>,
	/// Of the results.
	bytes: usize,
}

impl Job {
	fn can_resume(&self, limits: &Limits) -> bool {
		self.kept.state == State::Stopped
			&& self.paused.is_some()
			&& self.until.is_some_and(|until| Instant::now() < until)
			&& Duration::from_millis(self.kept.worked_ms) < limits.work
	}
}

/// One turn of a search, for the worker.
#[derive(Clone)]
pub(super) struct Run {
	number: u64,
	id: String,
	pub(super) account: Uuid,
	pub(super) commander: Option<String>,
	pub(super) kind: SearchKind,
	pub(super) request: Value,
	pub(super) center_context: Value,
	pub(super) paused: Option<Paused>,
	/// What is left of the time that it may take.
	pub(super) time: Duration,
	pub(super) stop: Arc<Notify>,
}

struct Running {
	number: u64,
	id: String,
	stop: Arc<Notify>,
	/// What it had taken before this turn.
	worked_ms: u64,
	/// Since when it works on something that is not counted yet.
	since: Option<Instant>,
}

/// How far a run has come.
pub(super) struct Step {
	pub(super) answer: Value,
	pub(super) worked: Duration,
	pub(super) paused: Option<Paused>,
}

/// How a run ends.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum End {
	Complete,
	Stopped(Reason),
	/// With the answer that a request would have got.
	Failed(Value),
}

/// Why something that the owner asked for is not done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
	/// There is none, or it is somebody else's. The answer doesn't say which.
	NotFound,
	QueueFull,
	/// The owner has to delete a search first.
	StorageFull,
	CannotResume,
	Unavailable,
}

pub(super) struct Book {
	limits: Limits,
	files: Files,
	jobs: HashMap<String, Job>,
	/// The next one first.
	waiting: VecDeque<String>,
	running: Option<Running>,
	runs: u64,
}

impl Book {
	/// Goes on from the files of an earlier process. A search that waited still waits. One
	/// that had begun has lost its place, and keeps the results that it had.
	pub(super) fn open(directory: PathBuf, limits: Limits) -> Result<Self> {
		let (files, mut all, unreadable) = Files::open(directory)?;
		if unreadable > 0 {
			eprintln!(
				"warning: deep searches left out, because their files can't be read: {unreadable}"
			);
		}
		all.sort_by_key(|kept| kept.created_at);
		let mut book = Self {
			limits,
			files,
			jobs: HashMap::new(),
			waiting: VecDeque::new(),
			running: None,
			runs: 0,
		};
		for mut kept in all {
			let id = kept.id.clone();
			let is_untouched = kept.state == State::Queued && kept.worked_ms == 0;
			if is_untouched {
				book.waiting.push_back(id.clone());
			} else if kept.is_active() {
				kept.state = State::Stopped;
				kept.reason = Some(Reason::Restarted);
				kept.finished_at = Some(Utc::now());
				book.files.save(&kept)?;
			}
			let job = Job {
				bytes: length(kept.answer.as_ref()),
				kept,
				paused: None,
				until: None,
			};
			book.jobs.insert(id, job);
		}
		book.prune();
		Ok(book)
	}

	/// Forgets what is too old.
	pub(super) fn prune(&mut self) {
		let now = Utc::now();
		let mut expired = Vec::new();
		for (id, job) in &mut self.jobs {
			if job.kept.state != State::Running && job.kept.expires_at(&self.limits) <= now {
				expired.push(id.clone());
			}
			if job.until.is_some_and(|until| until <= Instant::now()) {
				job.paused = None;
				job.until = None;
			}
		}
		for id in expired {
			self.forget(&id);
		}
	}

	/// The search stays if its file can't be removed.
	fn forget(&mut self, id: &str) -> bool {
		if let Err(cause) = self.files.remove(id) {
			warn("cannot delete the file of a deep search", cause);
			return false;
		}
		self.waiting.retain(|waiting| waiting != id);
		self.jobs.remove(id);
		true
	}

	fn own(&self, account: Uuid, id: &str) -> Result<&Job, Refusal> {
		let job = self.jobs.get(id);
		job.filter(|job| job.kept.account == account)
			.ok_or(Refusal::NotFound)
	}

	/// Whether this account can have one more, before any work is done for it.
	pub(super) fn has_room(&mut self, account: Uuid) -> Result<(), Refusal> {
		self.prune();
		let own = self.jobs.values().filter(|job| job.kept.account == account);
		if own.count() >= MOST_PER_ACCOUNT || self.jobs.len() >= MOST {
			return Err(Refusal::StorageFull);
		}
		self.has_place()
	}

	fn has_place(&self) -> Result<(), Refusal> {
		if self.waiting.len() >= MOST_WAITING {
			return Err(Refusal::QueueFull);
		}
		Ok(())
	}

	/// The active search that asks the same for the same account.
	fn same(&self, new: &New) -> Option<String> {
		let mut all = self.jobs.values().map(|job| &job.kept);
		all.find(|kept| kept.is_active() && kept.is_same(new))
			.map(|kept| kept.id.clone())
	}

	/// Keeps a search and puts it in the queue. Answers its ID, and whether it is new: a
	/// second click gets the search of the first one.
	pub(super) fn add(&mut self, new: New) -> Result<(String, bool), Refusal> {
		if let Some(id) = self.same(&new) {
			return Ok((id, false));
		}
		self.has_room(new.account)?;
		let id = new_id().ok_or(Refusal::Unavailable)?;
		let kept = Kept {
			format: FORMAT,
			id: id.clone(),
			account: new.account,
			commander: new.commander,
			kind: new.kind,
			request: new.request,
			center_context: new.center_context,
			view: new.view,
			state: State::Queued,
			reason: None,
			problem: None,
			created_at: Utc::now(),
			started_at: None,
			finished_at: None,
			data_at: None,
			worked_ms: 0,
			searched_radius_ly: 0.0,
			answer: None,
		};
		if let Err(cause) = self.files.save(&kept) {
			warn("cannot save a new deep search, so it was refused", cause);
			return Err(Refusal::Unavailable);
		}
		let job = Job {
			kept,
			paused: None,
			until: None,
			bytes: 0,
		};
		self.jobs.insert(id.clone(), job);
		self.waiting.push_back(id.clone());
		Ok((id, true))
	}

	/// The same search again, with the data of today. The earlier results stay.
	pub(super) fn rerun(&mut self, account: Uuid, id: &str) -> Result<(String, bool), Refusal> {
		let kept = &self.own(account, id)?.kept;
		let new = New {
			account,
			commander: kept.commander.clone(),
			kind: kept.kind,
			request: kept.request.clone(),
			center_context: kept.center_context.clone(),
			view: kept.view.clone(),
		};
		self.add(new)
	}

	/// Has a stopped search go on from its last whole shell, if the data are still the
	/// same when its turn comes.
	pub(super) fn resume(&mut self, account: Uuid, id: &str) -> Result<(), Refusal> {
		let job = self.own(account, id)?;
		if job.kept.is_active() {
			return Ok(());
		}
		if !job.can_resume(&self.limits) {
			return Err(Refusal::CannotResume);
		}
		self.has_place()?;
		if let Some(job) = self.jobs.get_mut(id) {
			job.kept.state = State::Queued;
			job.kept.reason = None;
			job.kept.problem = None;
			job.kept.finished_at = None;
			job.until = None;
			self.waiting.push_back(id.to_owned());
		}
		self.save(id);
		Ok(())
	}

	/// Stops a search that has not ended. The worker lets go of the database at once.
	pub(super) fn stop(&mut self, account: Uuid, id: &str) -> Result<(), Refusal> {
		if self.own(account, id)?.kept.is_active() {
			self.close(id, &End::Stopped(Reason::Canceled));
		}
		Ok(())
	}

	pub(super) fn delete(&mut self, account: Uuid, id: &str) -> Result<(), Refusal> {
		self.stop(account, id)?;
		if self.forget(id) {
			Ok(())
		} else {
			Err(Refusal::Unavailable)
		}
	}

	/// The next search, for the only worker.
	pub(super) fn take(&mut self) -> Option<Run> {
		let id = self.waiting.pop_front()?;
		let job = self.jobs.get_mut(&id)?;
		job.kept.state = State::Running;
		job.kept.started_at.get_or_insert_with(Utc::now);
		self.runs += 1;
		let stop = Arc::<Notify>::default();
		let worked = Duration::from_millis(job.kept.worked_ms);
		let run = Run {
			number: self.runs,
			id: id.clone(),
			account: job.kept.account,
			commander: job.kept.commander.clone(),
			kind: job.kept.kind,
			request: job.kept.request.clone(),
			center_context: job.kept.center_context.clone(),
			paused: job.paused.clone(),
			time: self.limits.work.saturating_sub(worked),
			stop: Arc::clone(&stop),
		};
		self.running = Some(Running {
			number: run.number,
			id: id.clone(),
			stop,
			worked_ms: job.kept.worked_ms,
			since: None,
		});
		self.save(&id);
		Some(run)
	}

	/// The search of a run, unless its owner has stopped or deleted it meanwhile.
	fn of(&mut self, run: &Run) -> Option<(&mut Job, u64)> {
		let running = self.running.as_ref()?;
		if running.number != run.number {
			return None;
		}
		let job = self.jobs.get_mut(&run.id)?;
		Some((job, running.worked_ms))
	}

	/// Notes which data a run reads.
	pub(super) fn began(&mut self, run: &Run, data_at: DateTime<Utc>) {
		if let Some((job, _)) = self.of(run) {
			job.kept.data_at = Some(data_at);
			self.count_from(Some(Instant::now()));
		}
	}

	fn count_from(&mut self, since: Option<Instant>) {
		if let Some(running) = &mut self.running {
			running.since = since;
		}
	}

	/// Keeps what a run has found so far. The run ends if there is no room for it.
	pub(super) fn progress(&mut self, run: &Run, step: Step) -> Result<(), Reason> {
		let bytes = length(Some(&step.answer));
		let all: usize = self.jobs.values().map(|job| job.bytes).sum();
		let Some((job, worked_before)) = self.of(run) else {
			return Err(Reason::Canceled);
		};
		job.kept.worked_ms = worked_before + milliseconds(step.worked);
		if bytes > MOST_BYTES || all - job.bytes + bytes > MOST_BYTES_OF_ALL {
			return Err(Reason::TooLarge);
		}
		job.kept.searched_radius_ly = step.answer["searched_radius_ly"].as_f64().unwrap_or(0.0);
		job.kept.answer = Some(step.answer);
		job.bytes = bytes;
		if step.paused.is_some() {
			job.paused = step.paused;
		}
		if self.running.as_ref().is_some_and(|run| run.since.is_some()) {
			self.count_from(Some(Instant::now()));
		}
		self.save(&run.id);
		Ok(())
	}

	/// Ends a run, unless its owner has done so already.
	/// If it was cut off, it doesn't know how long it worked.
	pub(super) fn finish(&mut self, run: &Run, worked: Option<Duration>, end: &End) {
		let Some((job, worked_before)) = self.of(run) else {
			return;
		};
		if let Some(worked) = worked {
			job.kept.worked_ms = worked_before + milliseconds(worked);
			self.count_from(None);
		}
		self.close(&run.id, end);
	}

	fn close(&mut self, id: &str, end: &End) {
		self.waiting.retain(|waiting| waiting != id);
		let mut uncounted = Duration::ZERO;
		if let Some(running) = self.running.take_if(|running| running.id == id) {
			running.stop.notify_one();
			uncounted = running.since.map_or(uncounted, |since| since.elapsed());
		}
		let Some(job) = self.jobs.get_mut(id) else {
			return;
		};
		// Otherwise a search could work without end if it is stopped in time, again and again.
		job.kept.worked_ms += milliseconds(uncounted);
		job.kept.finished_at = Some(Utc::now());
		job.kept.state = State::Stopped;
		match end {
			End::Complete => job.kept.state = State::Complete,
			End::Stopped(reason) => job.kept.reason = Some(*reason),
			End::Failed(problem) => {
				job.kept.reason = Some(Reason::Failed);
				job.kept.problem = Some(problem.clone());
			}
		}
		// Going on would not get any further after the other reasons.
		let can_go_on = matches!(
			end,
			End::Failed(_) | End::Stopped(Reason::Canceled | Reason::GaveWay)
		);
		if can_go_on && job.paused.is_some() {
			job.until = Some(Instant::now() + self.limits.pause);
		} else {
			job.paused = None;
			job.until = None;
		}
		self.save(id);
	}

	/// What is in memory counts until the API starts again.
	fn save(&self, id: &str) {
		if let Some(job) = self.jobs.get(id)
			&& let Err(cause) = self.files.save(&job.kept)
		{
			warn(
				"cannot save the state of a deep search, so it may be lost when the API stops",
				cause,
			);
		}
	}

	/// The searches of an account, the newest first, without their results.
	pub(super) fn list(&mut self, account: Uuid) -> Vec<Value> {
		self.prune();
		let mut own: Vec<_> = (self.jobs.values())
			.filter(|job| job.kept.account == account)
			.collect();
		own.sort_by(|a, b| {
			let newest = b.kept.created_at.cmp(&a.kept.created_at);
			newest.then_with(|| a.kept.id.cmp(&b.kept.id))
		});
		own.into_iter().map(|job| self.describe(job)).collect()
	}

	pub(super) fn summary(&self, account: Uuid, id: &str) -> Result<Value, Refusal> {
		self.own(account, id).map(|job| self.describe(job))
	}

	/// One search with its results.
	pub(super) fn read(&mut self, account: Uuid, id: &str) -> Result<Value, Refusal> {
		self.prune();
		let job = self.own(account, id)?;
		let mut found = self.describe(job);
		found["answer"] = json!(job.kept.answer);
		Ok(found)
	}

	fn describe(&self, job: &Job) -> Value {
		let kept = &job.kept;
		let position = self.waiting.iter().position(|id| *id == kept.id);
		json!({
			"id": kept.id,
			"kind": kept.kind,
			"commander": kept.commander,
			"request": kept.request,
			"view": kept.view,
			"state": kept.state,
			"reason": kept.reason,
			"problem": kept.problem,
			"ahead_in_queue": position.map(|at| at + usize::from(self.running.is_some())),
			"created_at": kept.created_at,
			"started_at": kept.started_at,
			"finished_at": kept.finished_at,
			"expires_at": (!kept.is_active()).then(|| kept.expires_at(&self.limits)),
			"data_at": kept.data_at,
			"worked_seconds": kept.worked_ms / 1000,
			"most_seconds": self.limits.work.as_secs(),
			"radius_ly": kept.request["radius_ly"],
			"searched_radius_ly": kept.searched_radius_ly,
			"rows": kept.rows(),
			"can_resume": job.can_resume(&self.limits),
		})
	}
}

/// About how much memory an answer takes, as the length of its JSON.
fn length(answer: Option<&Value>) -> usize {
	answer.map_or(0, |answer| answer.to_string().len())
}

fn milliseconds(time: Duration) -> u64 {
	u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

fn new_id() -> Option<String> {
	let mut bytes = [0_u8; 16];
	if let Err(cause) = getrandom::fill(&mut bytes) {
		warn("cannot get random numbers for a deep search", cause);
		return None;
	}
	Some(bytes.iter().fold(String::new(), |mut text, byte| {
		let _infallible = write!(text, "{byte:02x}");
		text
	}))
}

/// It is part of a file's name.
fn is_id(id: &str) -> bool {
	id.len() == 32 && (id.bytes()).all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests;
