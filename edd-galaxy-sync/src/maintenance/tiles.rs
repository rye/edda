//! Builds, publishes and discards the map's tiles for administrators, who ask through the
//! dashboard. The builder is the one of the command line, with the same checkpoint.
//!
//! This is optional, as manual requests for dumps are. Nothing that goes wrong here ends
//! maintenance, and the merge of live messages goes on beside a build.
mod rules;

use super::turns::{Turn, Turns};
use crate::{
	database::{self, Cause, Connection, Fence, Fenced, tile_job, tiles as generations},
	explorer_tiles::{
		Phase, Stop,
		service::{self, Checkpoint, Checkpoints, Estimate, Numbers, Place, Room},
	},
	guard::ResourceGuard,
	import_hold, memory, work_lock,
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use edd_galaxy::storage_limit::ResourceStop;
pub(crate) use rules::{Command, Kept};
use rules::{Job, Live, Measured, Next, Reason, Seen, problems};
use serde_json::{Value, json};
use std::{
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};
use tokio::{
	runtime::Handle,
	sync::{oneshot, watch},
	task::JoinHandle,
	time::Instant,
};

const POLL: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// One look at the database, and a change of it.
const STEP: Duration = Duration::from_secs(20);
/// Before another try after a failure, or at a table that is absent or not granted.
const RECHECK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// How long a stopping service waits for the next checkpoint. The lease lasts longer.
/// A build that takes more time ends with the process, and goes on from the last one.
const LAST_CHECKPOINT: Duration = Duration::from_secs(30);
/// How old the numbers about free space and memory on the page may be.
const CAPACITY: Duration = Duration::from_secs(60);

pub(super) struct Tiles {
	stop: watch::Sender<bool>,
	task: JoinHandle<()>,
}

impl Tiles {
	/// On a thread of its own, since it reads files.
	pub(super) fn start(
		root: &Path,
		url: Option<&str>,
		guard: &ResourceGuard,
		fence: &Fence,
		turns: &Turns,
	) -> Self {
		let (stop, stopping) = watch::channel(false);
		let worker = Worker {
			url: url.map(str::to_owned),
			root: root.to_owned(),
			place: guard.database_volume.clone().map(|volume| Place {
				url: url.map(str::to_owned),
				root: root.to_owned(),
				volume,
				reserve: guard.reserve,
			}),
			fence: fence.clone(),
			turns: turns.clone(),
			db: None,
			kept: None,
			saved: None,
			back: None,
			checkpoints: Checkpoints::default(),
			capacity: None,
			running: None,
			retry_at: None,
			is_failing: false,
		};
		let handle = Handle::current();
		let task = tokio::task::spawn_blocking(move || handle.block_on(worker.run(stopping)));
		Self { stop, task }
	}

	/// Waits for the next checkpoint of a build, but not long.
	pub(super) async fn stop(self) {
		self.stop.send_replace(true);
		if let Err(error) = self.task.await {
			eprintln!("warning: the work on the map tiles ended unexpectedly: {error}");
		}
	}
}

struct Worker {
	url: Option<String>,
	root: PathBuf,
	/// None if the disk of the database is not known.
	place: Option<Place>,
	fence: Fence,
	turns: Turns,
	db: Option<Connection>,
	/// Read once. After that this is the only writer.
	kept: Option<Kept>,
	saved: Option<(Kept, Value)>,
	back: Option<Back>,
	checkpoints: Checkpoints,
	capacity: Option<Capacity>,
	running: Option<Running>,
	retry_at: Option<Instant>,
	is_failing: bool,
}

/// The answer about going back, which takes a look into the coverage snapshots.
struct Back {
	of: (Vec<i64>, Vec<i64>),
	at: Instant,
	pair: Option<(i64, i64)>,
}

/// What the page says about the server. Looked at now and then, and rounded, so that an idle
/// service doesn't write a new status at every step.
struct Capacity {
	looked_at: Instant,
	estimated_at: Option<DateTime<Utc>>,
	room: Option<Room>,
	memory: Option<u64>,
}

fn rounded(bytes: u64) -> u64 {
	const STEP: u64 = 256 << 20;
	bytes / STEP * STEP
}

struct Running {
	job: Job,
	stop: Arc<AtomicBool>,
	done: oneshot::Receiver<Result<Done>>,
	pace: Pace,
}

enum Done {
	/// None if it was stopped.
	Measured(Option<Estimate>),
	/// False if it was stopped.
	Ended(bool),
}

/// How fast a phase goes, since this run of the build began with it.
#[derive(Default)]
struct Pace(Option<(Phase, f64, Instant)>);

impl Pace {
	/// The seconds that are left of the phase, once there is something to go by.
	fn seconds_left(&mut self, phase: Phase, part: Option<f64>, now: Instant) -> Option<u64> {
		let part = part?;
		let (_, from, since) = match self.0 {
			Some(start) if start.0 == phase => start,
			_ => *self.0.insert((phase, part, now)),
		};
		let passed = now.duration_since(since);
		if passed < Duration::from_secs(60) || part <= from {
			return None;
		}
		let left = passed.as_secs_f64() / (part - from) * (1. - part);
		Duration::try_from_secs_f64(left)
			.ok()
			.map(|left| left.as_secs())
	}
}

/// Why something waits.
fn blocked(root: &Path) -> Option<&'static str> {
	// A hold that can't be read holds, as it does for imports.
	if !matches!(import_hold::current(root, Utc::now()), Ok(None)) {
		return Some("hold");
	}
	// Whoever holds the turn may ask, since the service itself takes these only then.
	work_lock::is_any_held(root).then_some("import")
}

fn no_space(error: &anyhow::Error) -> bool {
	error.is::<ResourceStop>() || Cause::of(error) == Some(Cause::OutOfResources)
}

impl Worker {
	async fn run(mut self, mut stopping: watch::Receiver<bool>) {
		loop {
			let step = tokio::time::timeout(STEP, self.step()).await;
			match step.unwrap_or_else(|elapsed| Err(elapsed.into())) {
				Ok(true) => self.is_failing = false,
				Ok(false) => {
					// Not installed or not granted. An administrator can do that meanwhile.
					self.db = None;
					self.retry_at = Some(Instant::now() + RECHECK);
				}
				// Another process has the lease, and maintenance is about to end.
				Err(error) if error.is::<Fenced>() => break,
				Err(error) => {
					self.db = None;
					if !std::mem::replace(&mut self.is_failing, true) {
						eprintln!(
							"warning: the state of the map tiles cannot be read or written; trying again: {error:#}"
						);
					}
				}
			}
			tokio::select! {
				biased;
				_ = stopping.wait_for(|stopping| *stopping) => break,
				() = self.rest() => {}
			}
		}
		if self.running.is_some() {
			self.wind_down().await;
		}
	}

	/// Until the next step. A pass over the dumps stops a build meanwhile.
	async fn rest(&mut self) {
		let pause = tokio::time::sleep(POLL);
		tokio::pin!(pause);
		let Some(running) = &mut self.running else {
			return pause.await;
		};
		loop {
			tokio::select! {
				biased;
				result = &mut running.done => {
					// Put back for the step, which settles it.
					let (send, done) = oneshot::channel();
					let result = result.unwrap_or_else(|_| {
						Err(anyhow::anyhow!("the work on the map tiles ended without a result"))
					});
					let _ = send.send(result);
					running.done = done;
					return;
				}
				() = &mut pause => return,
				() = self.turns.pass_is_due(), if running.job.gives_way()
					&& !running.stop.load(Ordering::Relaxed) =>
				{
					running.stop.store(true, Ordering::Relaxed);
				}
			}
		}
	}

	async fn wind_down(&mut self) {
		let Some(running) = &mut self.running else {
			return;
		};
		running.stop.store(true, Ordering::Relaxed);
		let ended = tokio::time::timeout(LAST_CHECKPOINT, &mut running.done).await;
		let Ok(Ok(Ok(_))) = ended else {
			// The next start finds the mark that it was running.
			return;
		};
		let is_build = matches!(running.job, Job::Build(_));
		self.running = None;
		if let Some(kept) = self.kept.as_mut().filter(|_| is_build)
			&& kept.wanted_generation.is_none()
		{
			// It ended before a look at what it had begun.
			let found = service::checkpoint(&service::scratch(&self.root));
			kept.wanted_generation = found.map(|found| found.generation);
		}
		if let (Some(kept), Some((_, status))) = (&mut self.kept, &self.saved) {
			kept.is_running = false;
			kept.attempts = 0;
			let status = status.clone();
			let saved = tokio::time::timeout(Duration::from_secs(5), self.save(status)).await;
			if let Ok(Err(error)) = saved {
				eprintln!(
					"warning: the dashboard may show the map tile build as running, because its stop could not be recorded: {error:#}"
				);
			}
		}
	}

	async fn db(&mut self) -> Result<&mut Connection> {
		Ok(match &mut self.db {
			Some(db) => db,
			empty => {
				let url = self.url.as_deref();
				empty.insert(database::maintenance::connect_for_requests(url).await?)
			}
		})
	}

	/// Returns false if the table is not there or not granted.
	async fn step(&mut self) -> Result<bool> {
		if self.db.is_none() {
			if self.kept.is_none() && self.retry_at.is_some_and(|at| Instant::now() < at) {
				return Ok(true);
			}
			if !tile_job::is_available(self.db().await?).await? {
				return Ok(false);
			}
		}
		let stored = tile_job::read(self.db().await?).await?;
		let command = stored.command.as_ref();
		if self.kept.is_none() {
			let mut kept = stored.kept;
			kept.recover(command, Utc::now());
			self.kept = Some(kept);
		}
		let mut seen = self.look().await?;
		if let Some(done) = self.take_result() {
			self.settle(done, command, &seen);
			// A measurement changes what is known about space.
			seen.has_room = self.has_room()?;
		}
		let kept = self.kept.as_mut().context("kept state")?;
		let every_days = stored.every_days;
		if let Some(running) = &mut self.running {
			let is_asked =
				command.is_some_and(|command| kept.has_other_plans(running.job, command));
			if running.job.gives_way() && (is_asked || blocked(&self.root).is_some()) {
				running.stop.store(true, Ordering::Relaxed);
			}
			if kept.wanted_generation.is_none() && matches!(running.job, Job::Build(_)) {
				kept.wanted_generation = seen.checkpoint.as_ref().map(|found| found.generation);
			}
			let status = self.status(&seen, every_days, None);
			self.save(status).await?;
			return Ok(true);
		}
		let next = kept.next(command, every_days, &seen, Utc::now());
		let mut waiting = None;
		match next {
			Next::Nothing => {
				waiting = (kept.is_wanted && seen.other_build).then_some("other_build");
			}
			Next::RollBack { from, to } => {
				let reason = self.roll_back(from, to).await;
				let kept = self.kept.as_mut().context("kept state")?;
				if let Some(command) = command {
					kept.answer_roll_back(command, reason, Utc::now());
				}
				seen = self.look().await?;
			}
			Next::Run(job) => match self.may_run(&seen) {
				Err(reason) => waiting = Some(reason),
				Ok(turn) => {
					self.kept.as_mut().context("kept state")?.is_running = true;
					let status = self.status(&seen, every_days, None);
					if let Err(error) = self.save(status).await {
						self.kept.as_mut().context("kept state")?.is_running = false;
						return Err(error);
					}
					self.begin(job, turn)?;
				}
			},
		}
		let status = self.status(&seen, every_days, waiting);
		self.save(status).await?;
		Ok(true)
	}

	fn may_run(&self, seen: &Seen) -> Result<Turn, &'static str> {
		if seen.other_build {
			return Err("other_build");
		}
		let turn = self.turns.try_take();
		if let Some(reason) = turn.as_ref().and_then(|_| blocked(&self.root)) {
			return Err(reason);
		}
		// A hold is the better answer than the pass that waits for its end.
		let turn = turn.ok_or_else(|| {
			if matches!(import_hold::current(&self.root, Utc::now()), Ok(None)) {
				"maintenance"
			} else {
				"hold"
			}
		})?;
		if self.retry_at.is_some_and(|at| Instant::now() < at) {
			return Err("retry");
		}
		Ok(turn)
	}

	fn has_room(&self) -> Result<bool> {
		let estimate = self.kept.as_ref().and_then(|kept| kept.estimate);
		Ok(match (&self.place, estimate) {
			(Some(place), Some(measured)) => place.room(&measured.estimate)?.is_enough(),
			_ => true,
		})
	}

	async fn look(&mut self) -> Result<Seen> {
		let is_building = matches!(
			self.running.as_ref().map(|running| running.job),
			Some(Job::Build(_) | Job::Publish { .. } | Job::Discard | Job::Remove(_))
		);
		// The lock comes first. A build that starts after this is noticed by the builder.
		let other_build = !is_building && generations::is_locked(self.db().await?).await?;
		let visible = generations::visible(self.db().await?).await?;
		let standings = service::standings(self.db().await?).await?;
		let unfinished = generations::unfinished(self.db().await?).await?;
		let of = (
			visible.iter().map(|row| row.0).collect::<Vec<_>>(),
			unfinished.clone(),
		);
		let known = self
			.back
			.as_ref()
			.is_some_and(|back| back.of == of && back.at.elapsed() < Duration::from_secs(60));
		if !known {
			let pair = match generations::can_roll_back(self.db().await?).await {
				// A slow answer must not keep everything else from going on.
				Err(error) if Cause::of(&error) == Some(Cause::Canceled) => None,
				pair => pair?,
			};
			let at = Instant::now();
			self.back = Some(Back { of, at, pair });
		}
		let checkpoint = self.checkpoints.read(&service::scratch(&self.root));
		Ok(Seen {
			live: visible
				.first()
				.map(|(generation, format, started_at, manifest)| Live {
					generation: *generation,
					format: *format,
					started_at: *started_at,
					check: serde_json::from_value(manifest["unscanned_check"].clone()).ok(),
					numbers: Numbers::of_manifest(manifest),
				}),
			back: self.back.as_ref().and_then(|back| back.pair),
			standings,
			unfinished,
			checkpoint,
			other_build,
			has_volume: self.place.is_some(),
			has_room: self.has_room()?,
		})
	}

	fn begin(&mut self, job: Job, turn: Turn) -> Result<()> {
		let place = self.place.clone();
		let (url, root) = (self.url.clone(), self.root.clone());
		let stop = Arc::new(AtomicBool::new(false));
		let (send, done) = oneshot::channel();
		let stopping = Arc::clone(&stop);
		// Compressing and sorting would block the threads of the service. This one ends
		// with the process if the next checkpoint is far.
		std::thread::Builder::new()
			.name("map-tiles".into())
			.spawn(move || {
				let result = tokio::runtime::Builder::new_current_thread()
					.enable_all()
					.build()
					.map_err(anyhow::Error::from)
					.and_then(|runtime| {
						runtime.block_on(work(job, place, url.as_deref(), &root, &stopping))
					});
				drop(turn);
				let _ = send.send(result);
			})?;
		eprintln!("Map tiles: {job} begins");
		self.running = Some(Running {
			job,
			stop,
			done,
			pace: Pace::default(),
		});
		Ok(())
	}

	/// What the job came to, if it has ended.
	fn take_result(&mut self) -> Option<(Job, Result<Done>)> {
		let running = self.running.as_mut()?;
		let result = match running.done.try_recv() {
			Ok(result) => result,
			Err(oneshot::error::TryRecvError::Empty) => return None,
			Err(oneshot::error::TryRecvError::Closed) => Err(anyhow::anyhow!(
				"the work on the map tiles ended without a result"
			)),
		};
		let job = running.job;
		self.running = None;
		Some((job, result))
	}

	fn settle(
		&mut self,
		(job, result): (Job, Result<Done>),
		command: Option<&Command>,
		seen: &Seen,
	) {
		let Some(kept) = &mut self.kept else { return };
		let now = Utc::now();
		kept.is_running = false;
		let is_complete = match result {
			Ok(Done::Measured(estimate)) => {
				if let (Some(estimate), Job::Measure(check)) = (estimate, job) {
					kept.estimate = Some(Measured {
						at: now,
						check,
						estimate,
					});
				}
				estimate.is_some()
			}
			Ok(Done::Ended(is_complete)) => is_complete,
			Err(error) => {
				eprintln!("warning: map tiles: {job} failed: {error:#}");
				self.retry_at = Some(Instant::now() + RECHECK);
				if service::is_other_build(&error) {
					return;
				}
				if matches!(job, Job::Build(_)) && kept.wanted_generation.is_none() {
					kept.wanted_generation = seen.unfinished_generation();
				}
				let is_live = seen.phase() == Some(Phase::Prune);
				let (reason, is_final) = if is_live && matches!(job, Job::Publish { .. }) {
					(Reason::PruneFailed, false)
				} else if no_space(&error) {
					(Reason::NoSpace, true)
				} else if service::is_unusable(&error) {
					(Reason::Unusable, true)
				} else {
					let reason = match job {
						Job::Measure(_) => Reason::MeasureFailed,
						Job::Build(_) => Reason::BuildFailed,
						Job::Publish { .. } => Reason::PublishFailed,
						Job::Discard => Reason::DiscardFailed,
						Job::Remove(_) => Reason::RemoveFailed,
					};
					(reason, false)
				};
				kept.fail(Some(job), command, reason, is_final, now);
				return;
			}
		};
		self.retry_at = None;
		kept.finish(job, is_complete, command, seen, now);
	}

	/// Takes seconds, and is allowed beside everything but a build.
	async fn roll_back(&mut self, from: i64, to: i64) -> Option<Reason> {
		let result = async { generations::rollback(self.db().await?, from, to).await }.await;
		self.back = None;
		let error = result.err()?;
		eprintln!(
			"warning: map tiles: going back from generation {from} to {to} failed: {error:#}"
		);
		// The transaction may be open on it.
		self.db = None;
		Some(
			if matches!(error.downcast_ref(), Some(Stop::OtherBuild(_))) {
				Reason::OtherBuild
			} else {
				Reason::RollBackFailed
			},
		)
	}

	/// Only for the page. The build itself asks again.
	fn look_at_capacity(&mut self) {
		let measured = self.kept.as_ref().and_then(|kept| kept.estimate);
		let estimated_at = measured.map(|measured| measured.at);
		if self.capacity.as_ref().is_some_and(|known| {
			known.estimated_at == estimated_at && known.looked_at.elapsed() < CAPACITY
		}) {
			return;
		}
		let place = self.place.as_ref().zip(measured);
		let room = place.and_then(|(place, measured)| place.room(&measured.estimate).ok());
		self.capacity = Some(Capacity {
			looked_at: Instant::now(),
			estimated_at,
			room: room.map(|room| Room {
				free_bytes: rounded(room.free_bytes),
				..room
			}),
			memory: memory::available().map(rounded),
		});
	}

	/// What the page shows, beside the columns for the service itself.
	fn status(&mut self, seen: &Seen, every_days: Option<i16>, waiting: Option<&str>) -> Value {
		self.look_at_capacity();
		let kept = self.kept.as_ref();
		let capacity = self.capacity.as_ref();
		let next_automatic: Option<DateTime<Utc>> =
			kept.and_then(|kept| kept.next_automatic(every_days, seen.live.as_ref()));
		let activity = match self.running.as_ref().map(|running| running.job) {
			None => "idle",
			Some(Job::Measure(_)) => "measuring",
			Some(Job::Build(_)) => "building",
			Some(Job::Publish { .. }) => "publishing",
			Some(Job::Discard) => "discarding",
			Some(Job::Remove(_)) => "removing",
		};
		let removable: Vec<_> = seen
			.standings
			.iter()
			.filter(|found| found.can_go)
			.map(|found| {
				json!({"generation": found.generation.to_string(),
					"last_of_format": found.last_of_format})
			})
			.collect();
		json!({
			"activity": activity,
			"waiting": waiting,
			"is_stopping": self.running.as_ref()
				.is_some_and(|running| running.stop.load(Ordering::Relaxed)),
			"other_build": seen.other_build,
			"has_volume": seen.has_volume,
			"room": capacity.and_then(|known| known.room),
			"available_memory_bytes": capacity.and_then(|known| known.memory),
			"next_automatic_at": next_automatic,
			"back_to": seen.back.map(|(_, to)| to.to_string()),
			"removable": removable,
			"build": self.unfinished(seen),
		})
	}

	fn unfinished(&mut self, seen: &Seen) -> Option<Value> {
		let generation = seen.unfinished_generation()?;
		let mut shown = json!({
			"generation": generation.to_string(),
			// While another build runs, the files need not belong to it.
			"trouble": seen.continued().err().filter(|_| !seen.other_build),
		});
		let of_checkpoint = |checkpoint: &Checkpoint| checkpoint.generation == generation;
		let checkpoint = seen
			.checkpoint
			.as_ref()
			.filter(|found| of_checkpoint(found));
		if let Some(build) = checkpoint.and_then(|checkpoint| checkpoint.build.as_ref()) {
			let left = self.running.as_mut().and_then(|running| {
				running
					.pace
					.seconds_left(build.phase, build.part, Instant::now())
			});
			shown["format"] = build.format.into();
			shown["unscanned_check"] = json!(build.check);
			shown["step"] = json!(seen.phase());
			shown["part"] = json!(build.part);
			shown["seconds_left"] = json!(left);
			shown["rows"] = build.rows.into();
			shown["is_staged"] = (seen.phase() == Some(Phase::Publish)).into();
			if build.is_staged() {
				shown["numbers"] = json!(build.numbers);
				shown["problems"] = json!(problems(seen.live.as_ref(), build));
			}
		}
		Some(shown)
	}

	async fn save(&mut self, status: Value) -> Result<()> {
		let kept = self.kept.clone().context("kept state")?;
		let shown = (kept, status);
		if self.saved.as_ref() == Some(&shown) {
			return Ok(());
		}
		let fence = self.fence.clone();
		tile_job::save(self.db().await?, &fence, &shown.0, &shown.1).await?;
		self.saved = Some(shown);
		Ok(())
	}
}

async fn work(
	job: Job,
	place: Option<Place>,
	url: Option<&str>,
	root: &Path,
	stop: &AtomicBool,
) -> Result<Done> {
	let need = || {
		place
			.as_ref()
			.context("the disk of the database is not known")
	};
	Ok(match job {
		Job::Measure(check) => Done::Measured(service::estimate(url, root, check, stop).await?),
		Job::Build(check) => {
			need()?.build(check, stop).await?;
			Done::Ended(true)
		}
		Job::Publish {
			generation,
			format,
			check,
		} => Done::Ended(need()?.publish(generation, format, check, stop).await?),
		Job::Discard => Done::Ended(service::discard(url, root, stop).await?),
		Job::Remove(generation) => Done::Ended(service::remove(url, generation, stop).await?),
	})
}

#[cfg(test)]
mod tests;
