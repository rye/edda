//! The EDDN worker: projects the messages of the spool and acknowledges them.
use crate::{
	budget, checkpoint, eddn_outcomes, eddn_status,
	guard::ResourceGuard,
	patience::{self, Patience},
	projection::{self, Projected, Projection},
	replay, scope,
};
use anyhow::{Context, Result, ensure};
use edd_eddn::{
	outcomes::Ledger,
	retention, spool,
	storage::{self, atomic, lock},
};
use edd_galaxy::{storage_limit::StorageLimit, write_timing::tick};
use std::{fs, path::Path, time::Duration};

/// Another holder of a lock is not a storage failure that passes.
fn held(error: anyhow::Error) -> anyhow::Error {
	if storage::contended(&error) {
		anyhow::anyhow!("the lock is held by another process: {error:#}")
	} else {
		error
	}
}

/// Move the ACK back so projection resumes at `sequence`.
fn rewind(root: &Path, queue: &spool::Reader, sequence: u64) -> Result<u64> {
	ensure!(sequence > 0, "replay starts at sequence 1");
	// Deletion trusts the ACK, so it must not run while the ACK moves back.
	let _exclusive = retention::exclude(root).map_err(held)?;
	let ack = storage::ack(root)?;
	ensure!(
		sequence <= ack.saturating_add(1),
		"replay starts at or before sequence {}: the messages from there on are not projected yet",
		ack.saturating_add(1)
	);
	ensure!(
		queue.contains(sequence)?,
		"replay start unavailable (possibly cleaned)"
	);
	let ack = sequence - 1;
	atomic(&root.join("ack.json"), &ack)?;
	Ok(ack)
}

/// Moves the ACK back to `through` if it is ahead, so that the messages in
/// between are projected again. Returns how many at the start are deleted.
fn resume_after(root: &Path, queue: &spool::Reader, through: u64) -> Result<u64> {
	let ack = storage::ack(root)?;
	if ack <= through {
		return Ok(0);
	}
	match queue.next_retained(through + 1..=ack)? {
		Some(next) => {
			rewind(root, queue, next)?;
			Ok(next - through - 1)
		}
		None => Ok(ack - through),
	}
}

pub(crate) const PAGE_BYTES: usize = 8 * 1024 * 1024;

const READING: &str = "reading the spool";

const BUDGET: &str = "checking the storage budget";

/// The pause before a look for new messages.
const IDLE: Duration = Duration::from_secs(1);

/// How one worker run starts, saves its progress and ends.
pub(crate) struct Options {
	/// End once everything captured so far is merged.
	pub(crate) once: bool,
	/// Go back to this message first.
	pub(crate) replay_from: Option<u64>,
	pub(crate) checkpoints: checkpoint::Policy,
	/// Delete handled messages meanwhile.
	pub(crate) retention: Option<retention::Policy>,
	pub(crate) patience: Patience,
}

/// A worker that holds the lock on the spool.
struct Worker<'a> {
	guard: &'a ResourceGuard,
	limit: StorageLimit,
	queue: patience::Queue,
	patience: Patience,
	projection: Projection,
	budget: budget::Monitor,
	quarantine: edd_eddn::Quarantine,
	/// Every message up to here is merged, although a crash can repeat those
	/// after the last checkpoint.
	merged: u64,
	checkpoint: checkpoint::Worker,
	status: eddn_status::Publisher,
	outcomes: eddn_outcomes::Outcomes,
	retention: Option<retention::Running>,
	_lock: fs::File,
}

#[derive(PartialEq, Eq)]
enum Merge {
	Complete,
	Interrupted,
}

impl<'a> Worker<'a> {
	async fn start(
		connections: &edd_eddn::Connections,
		url: Option<&str>,
		options: Options,
		guard: &'a ResourceGuard,
	) -> Result<Self> {
		let Options {
			replay_from,
			checkpoints,
			retention,
			mut patience,
			..
		} = options;
		let root = connections.root();
		let queue = patience::Queue::new(connections, patience.gate.clone());
		let (limit, scope, held_lock) = patience
			.run("starting on the spool", async || {
				ensure!(
					spool::exists(root)?,
					"there is no EDDN spool in {}; run `eddington galaxy init` for this root first",
					root.display()
				);
				let limit = StorageLimit::load(root)?;
				guard.check(&limit)?;
				let scope = scope::Scope::load(root)?;
				let locked = lock(root, "worker.lock").map_err(held)?;
				queue.read(|_| Ok(()))?;
				Ok((limit, scope, locked))
			})
			.await?;
		let intake = scope.intake();
		let mut projection = Projection::open(url).await?;
		let position = projection.position().await?;
		let mut budget = patience
			.run(BUDGET, async || budget::Monitor::load(root))
			.await?;
		patience
			.run(BUDGET, async || budget.check(projection.connection()).await)
			.await?;
		let (merged, checkpoint) = patience
			.run("reading the ACK", async || {
				let ack = starting_ack(root, &queue, position, replay_from)?;
				let checkpoint = checkpoint::Worker::open(root, intake.clone(), ack, checkpoints)?;
				Ok((ack, checkpoint))
			})
			.await?;
		let quota = retention.map(|policy| policy.quota_bytes);
		// The worker lock is held and the ACK is where projection starts.
		let retention = retention
			.map(|policy| retention::Retention::sharing(connections, policy).spawn())
			.transpose()?;
		Ok(Self {
			guard,
			limit,
			queue,
			projection,
			budget,
			quarantine: edd_eddn::Quarantine::sharing(connections),
			merged,
			checkpoint: checkpoint
				.with_gate(patience.gate.clone())
				.closing(connections),
			patience,
			status: eddn_status::Publisher::new(root, intake),
			outcomes: eddn_outcomes::Outcomes::new(root, quota),
			retention,
			_lock: held_lock,
		})
	}

	/// The last captured message.
	async fn latest(&mut self) -> Result<u64> {
		self.patience
			.run(READING, async || {
				self.guard.check(&self.limit)?;
				self.queue.latest()
			})
			.await
	}

	async fn merge_through(&mut self, through: u64) -> Result<Merge> {
		while self.merged < through {
			self.revive_retention()?;
			tokio::select! {
				biased;
				() = self.patience.interrupted() => return Ok(Merge::Interrupted),
				() = std::future::ready(()) => {}
			}
			let next = self
				.merged
				.checked_add(1)
				.context("queue sequence overflow")?;
			let page = self
				.patience
				.run(READING, async || {
					self.queue.read(|queue| next_page(queue, next, through))
				})
				.await?;
			if page.is_empty() {
				self.skip_deleted(next, through).await?;
				self.save_if_due().await?;
			} else {
				self.merge_page(&page).await?;
				self.save_if_due().await?;
				self.show_status().await;
			}
		}
		Ok(Merge::Complete)
	}

	/// Pass over handled messages that were deleted, from `next` on.
	async fn skip_deleted(&mut self, next: u64, through: u64) -> Result<()> {
		self.merged = self
			.patience
			.run(READING, async || {
				let retained = self
					.queue
					.read(|queue| queue.next_retained(next..=through))?;
				self.checkpoint.skip_deleted(next, retained, through)
			})
			.await?
			.with_context(|| format!("queue sequence gap at {next}"))?;
		self.projection.set_position(self.merged).await
	}

	/// Merges the messages after `merged`. Fewer than all of them can fit.
	///
	/// Commits (asynchronous) and quarantine precede publication, which flushes
	/// WAL synchronously before the ACK rename. A crash replays at most the
	/// unpublished batch through canonical deduplication; raw capture is
	/// unchanged. No ACK can cover an unprocessed, failed or not-yet-durable
	/// record.
	async fn merge_page(&mut self, page: &[spool::Message]) -> Result<()> {
		self.patience
			.run(BUDGET, async || {
				self.guard.check(&self.limit)?;
				self.budget.check(self.projection.connection()).await
			})
			.await?;
		let messages: Vec<_> = page.iter().collect();
		let projected = self
			.projection
			.project(&mut self.quarantine, &messages, &mut self.patience)
			.await?;
		self.merged += projected.len() as u64;
		self.projection.set_position(self.merged).await?;
		for Projected {
			report,
			observed,
			entry,
		} in projected
		{
			self.checkpoint
				.watch_refusals(self.projection.connection(), &mut self.patience, &report)
				.await?;
			self.status.observe(entry.sequence, observed, &report);
			self.checkpoint.completed(entry, report)?;
		}
		Ok(())
	}

	/// Makes the merged messages durable and acknowledges them, if it is time.
	async fn save_if_due(&mut self) -> Result<()> {
		self.checkpoint
			.publish_if_due(self.projection.connection(), &mut self.patience)
			.await
	}

	/// The database status copies the ACK file only after its publication.
	async fn show_status(&mut self) {
		self.status
			.publish(
				self.projection.connection(),
				self.checkpoint.durable(),
				|ack| self.outcomes.sample(&self.queue, ack),
			)
			.await;
	}

	/// Start the retention thread again if it ended.
	fn revive_retention(&mut self) -> Result<()> {
		self.retention
			.as_mut()
			.map_or(Ok(()), retention::Running::revive)
	}

	/// Publish the completed work. An error if the worker ends because only a
	/// restart helps.
	async fn finish(mut self) -> Result<()> {
		self.checkpoint
			.publish(self.projection.connection(), &mut self.patience)
			.await?;
		self.status
			.publish_final(
				self.projection.connection(),
				self.checkpoint.durable(),
				|ack| self.outcomes.sample(&self.queue, ack),
			)
			.await;
		self.patience.check_executable()
	}
}

/// Returns the ACK that projection goes on from. It moves back if it is past
/// `position`, up to which the database has the messages, or to replay from an
/// earlier message.
fn starting_ack(
	root: &Path,
	queue: &patience::Queue,
	position: u64,
	replay_from: Option<u64>,
) -> Result<u64> {
	let ledger = Ledger::open(root)?;
	let ack = storage::ack(root)?;
	queue.read(|queue| ledger.check_queue(queue, ack))?;
	let deleted = queue.read(|queue| resume_after(root, queue, position))?;
	if deleted > 0 {
		eprintln!(
			"warning: the database lacks {deleted} EDDN messages after sequence {position}, and the spool has deleted them. The next Spansh dumps replace part of them, and `eddington galaxy catch-up` can import the EDDN archives of those days"
		);
	}
	match replay_from {
		Some(sequence) => queue.read(|queue| rewind(root, queue, sequence)),
		None => storage::ack(root),
	}
}

/// The messages from `from` on, without a gap between them.
fn next_page(queue: &spool::Reader, from: u64, through: u64) -> Result<Vec<spool::Message>> {
	let mut page = queue.page(from..=through, projection::PAGE, PAGE_BYTES)?;
	let together = page
		.iter()
		.zip(from..)
		.take_while(|(message, sequence)| message.sequence == *sequence)
		.count();
	page.truncate(together);
	for message in &page {
		message.verify()?;
	}
	Ok(page)
}

pub(crate) async fn run(
	root: &Path,
	url: Option<&str>,
	options: Options,
	guard: &ResourceGuard,
) -> Result<()> {
	let connections = edd_eddn::Connections::new(root);
	// A lock this process cannot release would stop capture. Everything that is
	// not acknowledged yet is projected again after a restart.
	tokio::select! {
		biased;
		result = work(&connections, url, options, guard) => result,
		error = connections.watch() => Err(error.context(LockKept)),
	}
}

/// This process keeps a lock on the spool that only its end releases.
#[derive(Debug)]
struct LockKept;

impl std::fmt::Display for LockKept {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("the process has to start again")
	}
}

/// Whether only a new process can go on after an error of [`run`].
pub(crate) fn is_final(error: &anyhow::Error) -> bool {
	error.is::<LockKept>() || error.is::<edd_eddn::retry::ExecutableGone>()
}

async fn work(
	connections: &edd_eddn::Connections,
	url: Option<&str>,
	options: Options,
	guard: &ResourceGuard,
) -> Result<()> {
	let once = options.once;
	let mut worker = Worker::start(connections, url, options, guard).await?;
	let mut retry = replay::Retry::new();
	loop {
		let latest = worker.latest().await?;
		if worker.merge_through(latest).await? == Merge::Interrupted {
			worker.finish().await?;
			ensure!(
				!once,
				"interrupted before all captured messages were merged; run the command again to go on"
			);
			return Ok(());
		}
		tick();
		worker.revive_retention()?;
		if once {
			// A worker that must restart leaves an open run undecided.
			if worker.patience.check_executable().is_ok() {
				worker.checkpoint.settle();
			}
			break;
		}
		worker.save_if_due().await?;
		worker.show_status().await;
		if retry.due() {
			let shutdown = async {
				worker.patience.interrupted().await;
				Ok(())
			};
			if retry.run(connections, url, guard, shutdown).await {
				break;
			}
		}
		tokio::select! {
			() = worker.patience.interrupted() => break,
			() = tokio::time::sleep(IDLE) => {}
		}
	}
	// A finite drain and a graceful interrupt both publish the completed tail.
	worker.finish().await
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::init;
	use serde_json::json;

	#[test]
	fn a_replay_never_moves_the_ack_forward() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		init(root)?;
		let mut queue = spool::Queue::open(root, spool::Limits::quota(u64::MAX))?;
		for _ in 0..5 {
			queue.push_batch(&[spool::Record::encode(
				&json!({}),
				std::time::SystemTime::now(),
			)?])?;
		}
		atomic(&root.join("ack.json"), &2u64)?;
		let reader = spool::Reader::open(root)?;
		for refused in [0, 4, 5, 6] {
			assert!(rewind(root, &reader, refused).is_err(), "{refused}");
			assert_eq!(storage::ack(root)?, 2);
		}
		assert_eq!(rewind(root, &reader, 3)?, 2);
		assert_eq!(rewind(root, &reader, 1)?, 0);
		assert_eq!(storage::ack(root)?, 0);
		Ok(())
	}
}
