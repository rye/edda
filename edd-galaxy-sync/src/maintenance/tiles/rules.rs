//! What to do next with the map's tiles. Nothing here reads or writes anything.
use crate::explorer_tiles::{
	Phase,
	service::{Checkpoint, Estimate, Numbers, Standing, Unfinished},
};
use chrono::{DateTime, TimeDelta, Utc};
use edd_galaxy::explorer::{FORMAT, v3::UnscannedCheck};
use serde::{Deserialize, Serialize};

/// How often a build may fail or take the service down with it before it is given up.
pub(super) const ATTEMPTS: i16 = 3;
/// How long a sample of the systems says enough about time and space.
const ESTIMATE_DAYS: i64 = 7;
/// Before a cleanup that was given up is tried again without a request.
const RETRY_HOURS: i64 = 6;
/// A new map may lack this part of the live one's systems or tiles before that is a problem.
const FEWER_SYSTEMS: f64 = 0.01;
const FEWER_TILES: f64 = 0.05;
/// How much the part of the rows that is not on the map may grow.
const MORE_LEFT_OUT: f64 = 0.01;

/// What an administrator asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Asked {
	Measure,
	Build,
	/// Also withdraws a command that has not begun.
	Stop,
	Discard,
	Publish,
	RollBack,
	/// An old map that nobody sees.
	Remove,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Command {
	pub(crate) asked: Asked,
	pub(crate) generation: Option<i64>,
	pub(crate) check: Option<UnscannedCheck>,
	pub(crate) at: DateTime<Utc>,
}

/// Why a command was refused or a build ended. The page has the words. The service's log
/// has the whole error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
	/// The map is not what the administrator saw.
	Changed,
	/// This service can't build, since it does not know the disk of the database.
	NoVolume,
	NoSpace,
	/// Another build runs, started on the command line.
	OtherBuild,
	/// The unfinished build has its files in another directory.
	Elsewhere,
	/// An earlier version left the build, or its files are damaged.
	Unusable,
	/// It would replace the map with one in an older format.
	OlderFormat,
	/// The build only has to be published or discarded.
	Staged,
	/// Going back needs a kept map and no unfinished build.
	NothingToGoBackTo,
	Unfinished,
	Interrupted,
	MeasureFailed,
	BuildFailed,
	PublishFailed,
	/// The new map is live, but old ones or the files of the build are still there.
	PruneFailed,
	DiscardFailed,
	RollBackFailed,
	RemoveFailed,
}

/// What the service remembers over a restart.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Kept {
	/// Of the last command that was dealt with.
	pub(crate) answered_at: Option<DateTime<Utc>>,
	pub(crate) refusal: Option<Reason>,
	pub(crate) is_wanted: bool,
	/// None for a new build that has not begun.
	pub(crate) wanted_generation: Option<i64>,
	pub(crate) is_automatic: bool,
	pub(crate) check: Option<UnscannedCheck>,
	pub(crate) is_running: bool,
	pub(crate) attempts: i16,
	pub(crate) tried_at: Option<DateTime<Utc>>,
	pub(crate) failure: Option<Reason>,
	pub(crate) retry_at: Option<DateTime<Utc>>,
	pub(crate) estimate: Option<Measured>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Measured {
	pub(crate) at: DateTime<Utc>,
	pub(crate) check: UnscannedCheck,
	#[serde(flatten)]
	pub(crate) estimate: Estimate,
}

/// A generation that readers see.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Live {
	pub(super) generation: i64,
	pub(super) format: i16,
	pub(super) started_at: DateTime<Utc>,
	pub(super) check: Option<UnscannedCheck>,
	pub(super) numbers: Numbers,
}

/// How things are at the moment of a decision, with no job of the service running.
#[derive(Clone, Debug, Default)]
pub(super) struct Seen {
	pub(super) live: Option<Live>,
	/// The live generation and the one before it, if the first can be withdrawn.
	pub(super) back: Option<(i64, i64)>,
	/// All generations in the database.
	pub(super) standings: Vec<Standing>,
	/// The unfinished ones.
	pub(super) unfinished: Vec<i64>,
	/// What the service's own directory has.
	pub(super) checkpoint: Option<Checkpoint>,
	/// Someone else holds the lock of the builder.
	pub(super) other_build: bool,
	pub(super) has_volume: bool,
	/// Whether the last sample fits on the disk.
	pub(super) has_room: bool,
}

impl Seen {
	/// The unfinished build, by the number that the page shows.
	pub(super) fn unfinished_generation(&self) -> Option<i64> {
		self.checkpoint
			.as_ref()
			.map(|checkpoint| checkpoint.generation)
			.filter(|&generation| generation > 0)
			.or_else(|| self.unfinished.last().copied())
			.or_else(|| self.checkpoint.as_ref().map(|_| 0))
	}

	/// How far the unfinished build is. The service can end after the publication, but before
	/// the checkpoint says so.
	pub(super) fn phase(&self) -> Option<Phase> {
		let checkpoint = self.checkpoint.as_ref()?;
		let phase = checkpoint.build.as_ref()?.phase;
		Some(if phase == Phase::Publish && self.is_live(checkpoint) {
			Phase::Prune
		} else {
			phase
		})
	}

	fn is_live(&self, checkpoint: &Checkpoint) -> bool {
		self.live
			.is_some_and(|live| live.generation == checkpoint.generation)
	}

	/// The unfinished build, if this service can go on with it, or why not.
	pub(super) fn continued(&self) -> Result<Option<&Unfinished>, Reason> {
		let Some(checkpoint) = &self.checkpoint else {
			return if self.unfinished.is_empty() {
				Ok(None)
			} else {
				Err(Reason::Elsewhere)
			};
		};
		let build = checkpoint.build.as_ref().ok_or(Reason::Unusable)?;
		// Format 1 would publish itself, without the check.
		let oldest = self
			.live
			.map_or(FORMAT + 1, |live| live.format.max(FORMAT + 1));
		if build.format < oldest {
			return Err(Reason::OlderFormat);
		}
		// Once it is published, only the cleanup is left, unless it was withdrawn since.
		let fits = if self.phase() == Some(Phase::Prune) {
			self.is_live(checkpoint)
		} else {
			self.unfinished == [checkpoint.generation]
		};
		if !fits {
			return Err(Reason::Unusable);
		}
		Ok(Some(build))
	}

	fn standing(&self, generation: i64) -> Option<&Standing> {
		self.standings
			.iter()
			.find(|found| found.generation == generation)
	}

	fn staged(&self) -> Option<(i64, &Unfinished)> {
		let build = self.continued().ok().flatten()?;
		let checkpoint = self.checkpoint.as_ref()?;
		build.is_staged().then_some((checkpoint.generation, build))
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Job {
	Measure(UnscannedCheck),
	Build(UnscannedCheck),
	Publish {
		generation: i64,
		format: i16,
		check: UnscannedCheck,
	},
	Discard,
	Remove(i64),
}

/// For the log. The check says how systems without a scan are found.
impl std::fmt::Display for Job {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Measure(check) => {
				write!(f, "the estimate (unscanned check: {})", check.as_str())
			}
			Self::Build(check) => write!(f, "the build (unscanned check: {})", check.as_str()),
			Self::Publish {
				generation,
				format,
				check,
			} => write!(
				f,
				"the publication of generation {generation} (format {format}, unscanned check: {})",
				check.as_str()
			),
			Self::Discard => f.write_str("the removal of the unfinished build"),
			Self::Remove(generation) => write!(f, "the removal of generation {generation}"),
		}
	}
}

impl Job {
	/// Whether `command` asked for this. A build has answered its command when it begins.
	fn is_for(self, command: &Command) -> bool {
		match self {
			Self::Measure(check) => {
				command.asked == Asked::Measure
					&& command.check.unwrap_or(UnscannedCheck::Bodies) == check
			}
			Self::Build(_) => false,
			Self::Publish { .. } => command.asked == Asked::Publish,
			Self::Discard => command.asked == Asked::Discard,
			Self::Remove(_) => command.asked == Asked::Remove,
		}
	}

	/// Whether it stops for a pass over the dumps, or for a new command. The others take
	/// minutes, and stopping them would only repeat work.
	pub(super) fn gives_way(self) -> bool {
		matches!(self, Self::Measure(_) | Self::Build(_))
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Next {
	Nothing,
	Run(Job),
	RollBack { from: i64, to: i64 },
}

/// What speaks against publishing a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Problem {
	Empty,
	NothingToCompare,
	/// Nobody has looked at a map of this format yet.
	NewFormat,
	FewerSystems,
	FewerTiles,
	MoreLeftOut,
	/// No system lacks a scan, or all do. Then the search for scans went wrong.
	NoneUnscanned,
	AllUnscanned,
}

pub(super) fn problems(live: Option<&Live>, build: &Unfinished) -> Vec<Problem> {
	#[expect(clippy::cast_precision_loss, reason = "shares of large counts")]
	fn is_fewer(new: u64, old: u64, allowed: f64) -> bool {
		(new as f64) < old as f64 * (1. - allowed)
	}
	#[expect(clippy::cast_precision_loss, reason = "shares of large counts")]
	fn left_out(numbers: &Numbers) -> f64 {
		let all = numbers.systems + numbers.left_out;
		numbers.left_out as f64 / all.max(1) as f64
	}
	let new = &build.numbers;
	let mut problems = Vec::new();
	if new.systems == 0 {
		problems.push(Problem::Empty);
	} else if new.unscanned == Some(0) {
		problems.push(Problem::NoneUnscanned);
	} else if new.unscanned == Some(new.systems) {
		problems.push(Problem::AllUnscanned);
	}
	let Some(live) = live else {
		problems.push(Problem::NothingToCompare);
		return problems;
	};
	let old = &live.numbers;
	if build.format != live.format {
		problems.push(Problem::NewFormat);
	}
	if is_fewer(new.systems, old.systems, FEWER_SYSTEMS) {
		problems.push(Problem::FewerSystems);
	}
	if is_fewer(new.tiles, old.tiles, FEWER_TILES) {
		problems.push(Problem::FewerTiles);
	}
	if left_out(new) > left_out(old) + MORE_LEFT_OUT {
		problems.push(Problem::MoreLeftOut);
	}
	problems
}

impl Kept {
	/// Whether `command` still has to be dealt with.
	pub(super) fn is_pending(&self, command: &Command) -> bool {
		self.answered_at
			.is_none_or(|answered| answered < command.at)
	}

	/// Whether `command` waits for the end of `job`, which runs. The one that asked for an
	/// estimate is only answered with its result, so it must not stop it.
	pub(super) fn has_other_plans(&self, job: Job, command: &Command) -> bool {
		self.is_pending(command) && !job.is_for(command)
	}

	fn answer(&mut self, command: &Command, refusal: Option<Reason>) {
		self.answered_at = Some(command.at);
		self.refusal = refusal;
	}

	fn give_up(&mut self, reason: Reason, now: DateTime<Utc>) {
		self.is_wanted = false;
		self.failure = Some(reason);
		self.retry_at = Some(now + TimeDelta::hours(RETRY_HOURS));
	}

	/// After a start of the service. It was not told what became of a job that ran.
	pub(super) fn recover(&mut self, command: Option<&Command>, now: DateTime<Utc>) {
		if std::mem::take(&mut self.is_running) {
			self.fail(None, command, Reason::Interrupted, false, now);
		}
	}

	/// A job failed, which is not known after a restart. `is_final` if another try can't help.
	pub(super) fn fail(
		&mut self,
		job: Option<Job>,
		command: Option<&Command>,
		reason: Reason,
		is_final: bool,
		now: DateTime<Utc>,
	) {
		// Another command may wait for the end of the job that failed.
		let is_for = |command: &Command| job.map_or(!self.is_wanted, |job| job.is_for(command));
		let command = command.filter(|command| self.is_pending(command) && is_for(command));
		if reason == Reason::PruneFailed
			&& let Some(command) = command
		{
			// The publication itself is done.
			self.answer(command, None);
		}
		self.attempts += 1;
		if !is_final && self.attempts < ATTEMPTS {
			return;
		}
		self.attempts = 0;
		match command {
			Some(command) if reason != Reason::PruneFailed => self.answer(command, Some(reason)),
			_ => self.give_up(reason, now),
		}
	}

	/// A job ended or stopped as it should. `seen` is how things are after it.
	pub(super) fn finish(
		&mut self,
		job: Job,
		is_complete: bool,
		command: Option<&Command>,
		seen: &Seen,
		now: DateTime<Utc>,
	) {
		self.attempts = 0;
		if is_complete
			&& let Some(command) = command
			&& self.is_pending(command)
			&& job.is_for(command)
		{
			self.answer(command, None);
		}
		match job {
			Job::Build(_) => {
				if let Some(generation) = seen.unfinished_generation() {
					self.wanted_generation = Some(generation);
				}
			}
			Job::Publish { .. } | Job::Discard if is_complete => {
				self.is_wanted = false;
				self.wanted_generation = None;
				self.failure = None;
				self.retry_at = None;
				if job == Job::Discard {
					self.tried_at = Some(now);
				}
			}
			Job::Measure(_) | Job::Publish { .. } | Job::Discard | Job::Remove(_) => {}
		}
	}

	/// Going back was tried, right after `next` had asked for it. The next automatic build
	/// waits its full time, so that it doesn't soon undo this.
	pub(super) fn answer_roll_back(
		&mut self,
		command: &Command,
		refusal: Option<Reason>,
		now: DateTime<Utc>,
	) {
		self.answer(command, refusal);
		if refusal.is_none() {
			self.tried_at = Some(now);
		}
	}

	/// When the next automatic build may start.
	pub(super) fn next_automatic(
		&self,
		every_days: Option<i16>,
		live: Option<&Live>,
	) -> Option<DateTime<Utc>> {
		let every = TimeDelta::days(every_days?.into());
		let last = self.tried_at.max(live.map(|live| live.started_at));
		Some(last.map_or(DateTime::UNIX_EPOCH, |last| last + every))
	}

	/// Takes in what has changed, and says what to do. Asked again after each step.
	pub(super) fn next(
		&mut self,
		command: Option<&Command>,
		every_days: Option<i16>,
		seen: &Seen,
		now: DateTime<Utc>,
	) -> Next {
		if let Some(command) = command.filter(|command| self.is_pending(command)) {
			match self.obey(command, seen, now) {
				Ok(Next::Nothing) => self.answer(command, None),
				Ok(next) => return next,
				Err(reason) => self.answer(command, Some(reason)),
			}
		}
		if !self.is_wanted && self.is_due(every_days, seen, now) {
			let check = seen.live.and_then(|live| live.check);
			self.want(None, check.unwrap_or(UnscannedCheck::Bodies));
			self.is_automatic = true;
			self.tried_at = Some(now);
		}
		if seen.other_build {
			// Its files and its generation say nothing about the build of the service.
			return Next::Nothing;
		}
		if self.is_wanted {
			return self.go_on(every_days, seen, now).unwrap_or_else(|reason| {
				self.give_up(reason, now);
				Next::Nothing
			});
		}
		// The new map is visible, but the ones that it made obsolete still take space.
		match seen.staged() {
			Some((generation, build))
				if seen.phase() == Some(Phase::Prune)
					&& self.retry_at.is_none_or(|retry_at| retry_at <= now) =>
			{
				Next::Run(publish(generation, build))
			}
			_ => Next::Nothing,
		}
	}

	fn want(&mut self, generation: Option<i64>, check: UnscannedCheck) {
		self.is_wanted = true;
		self.wanted_generation = generation;
		self.is_automatic = false;
		self.check = Some(check);
		self.attempts = 0;
		self.failure = None;
		self.retry_at = None;
	}

	/// `Nothing` if the command is dealt with, and otherwise what it takes.
	fn obey(&mut self, command: &Command, seen: &Seen, now: DateTime<Utc>) -> Result<Next, Reason> {
		let is_unfinished = command.generation == seen.unfinished_generation();
		match command.asked {
			Asked::Stop => {
				if self.is_wanted {
					self.is_wanted = false;
					self.tried_at = Some(now);
				}
			}
			Asked::Measure => {
				let check = command.check.unwrap_or(UnscannedCheck::Bodies);
				return Ok(Next::Run(Job::Measure(check)));
			}
			Asked::Build => {
				if !seen.has_volume {
					return Err(Reason::NoVolume);
				}
				if seen.other_build {
					return Err(Reason::OtherBuild);
				}
				match seen.continued()? {
					Some(build) if build.is_staged() => return Err(Reason::Staged),
					Some(build) => {
						let check = build.check.unwrap_or(UnscannedCheck::Bodies);
						self.want(seen.unfinished_generation(), check);
					}
					None => {
						self.want(None, command.check.unwrap_or(UnscannedCheck::Bodies));
						self.tried_at = Some(now);
					}
				}
			}
			Asked::Discard => {
				if !is_unfinished {
					let generation = command.generation.ok_or(Reason::Changed)?;
					if seen.standing(generation).is_some() || seen.unfinished_generation().is_some()
					{
						return Err(Reason::Changed);
					}
					// The service ended just after it.
					self.is_wanted = false;
					self.tried_at = Some(now);
					return Ok(Next::Nothing);
				}
				if seen.other_build {
					return Err(Reason::OtherBuild);
				}
				self.is_wanted = false;
				return Ok(Next::Run(Job::Discard));
			}
			Asked::Publish => {
				if !seen.has_volume {
					return Err(Reason::NoVolume);
				}
				if seen.other_build {
					return Err(Reason::OtherBuild);
				}
				return match seen.staged() {
					Some((generation, build)) if is_unfinished => {
						// Also asks for another try of the cleanup after it.
						self.failure = None;
						self.retry_at = None;
						Ok(Next::Run(publish(generation, build)))
					}
					// The service ended just after it.
					_ if seen.live.map(|live| live.generation) == command.generation => {
						Ok(Next::Nothing)
					}
					_ => Err(Reason::Changed),
				};
			}
			Asked::RollBack => {
				let generation = command.generation.ok_or(Reason::Changed)?;
				if seen.live.map(|live| live.generation) != Some(generation) {
					let standing = seen.standing(generation).ok_or(Reason::Changed)?;
					if !standing.is_withdrawn {
						return Err(Reason::Changed);
					}
					// The service ended just after it.
					self.tried_at = Some(now);
					return Ok(Next::Nothing);
				}
				if seen.other_build {
					return Err(Reason::OtherBuild);
				}
				if !seen.unfinished.is_empty() {
					return Err(Reason::Unfinished);
				}
				let (from, to) = seen.back.ok_or(Reason::NothingToGoBackTo)?;
				return Ok(Next::RollBack { from, to });
			}
			Asked::Remove => {
				let generation = command.generation.ok_or(Reason::Changed)?;
				if seen.other_build {
					return Err(Reason::OtherBuild);
				}
				return match seen.standing(generation) {
					Some(found) if found.can_go => Ok(Next::Run(Job::Remove(generation))),
					Some(_) => Err(Reason::Changed),
					// The service ended just after it.
					None => Ok(Next::Nothing),
				};
			}
		}
		Ok(Next::Nothing)
	}

	/// Whether an automatic build starts now. One that was stopped, failed or waits to be
	/// published is in the way of the next, and a discarded one counts as tried.
	fn is_due(&self, every_days: Option<i16>, seen: &Seen, now: DateTime<Utc>) -> bool {
		seen.has_volume
			&& !seen.other_build
			&& seen.checkpoint.is_none()
			&& seen.unfinished.is_empty()
			&& self
				.next_automatic(every_days, seen.live.as_ref())
				.is_some_and(|at| at <= now)
	}

	fn go_on(
		&mut self,
		every_days: Option<i16>,
		seen: &Seen,
		now: DateTime<Utc>,
	) -> Result<Next, Reason> {
		let is_off = self.is_automatic && every_days.is_none();
		if is_off && self.wanted_generation.is_none() {
			// Nothing has begun, so nothing was tried.
			self.is_wanted = false;
			self.tried_at = None;
			return Ok(Next::Nothing);
		}
		if !seen.has_volume {
			return Err(Reason::NoVolume);
		}
		let found = seen.unfinished_generation();
		if self.wanted_generation != found {
			// Someone published or discarded it on the command line, or began another one
			// there. That one is not for this service to publish.
			self.is_wanted = false;
			return Ok(Next::Nothing);
		}
		let Some(build) = seen.continued()? else {
			let check = self.check.unwrap_or(UnscannedCheck::Bodies);
			return if !self.is_measured(check, now) {
				Ok(Next::Run(Job::Measure(check)))
			} else if seen.has_room {
				Ok(Next::Run(Job::Build(check)))
			} else {
				Err(Reason::NoSpace)
			};
		};
		if !build.is_staged() {
			let check = build.check.unwrap_or(UnscannedCheck::Bodies);
			return Ok(Next::Run(Job::Build(check)));
		}
		if self.is_automatic && !is_off && problems(seen.live.as_ref(), build).is_empty() {
			return Ok(Next::Run(publish(found.unwrap_or_default(), build)));
		}
		self.is_wanted = false;
		Ok(Next::Nothing)
	}

	pub(super) fn is_measured(&self, check: UnscannedCheck, now: DateTime<Utc>) -> bool {
		self.estimate.is_some_and(|measured| {
			measured.check == check && now - measured.at < TimeDelta::days(ESTIMATE_DAYS)
		})
	}
}

fn publish(generation: i64, build: &Unfinished) -> Job {
	Job::Publish {
		generation,
		format: build.format,
		check: build.check.unwrap_or(UnscannedCheck::Bodies),
	}
}

#[cfg(test)]
mod tests;
