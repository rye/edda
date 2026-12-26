//! The EDDN worker: projects the messages of the spool and acknowledges them.
use crate::{
	budget, checkpoint, database, eddn_outcomes, eddn_status,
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

/// Everything a worker holds once it may project.
struct Started {
	limit: StorageLimit,
	intake: String,
	projection: Projection,
	budget: budget::Monitor,
	ack: u64,
	checkpoint: checkpoint::Worker,
	_lock: fs::File,
}

async fn start_worker(
	url: Option<&str>,
	replay: Option<u64>,
	policy: checkpoint::Policy,
	connections: &edd_eddn::Connections,
	guard: &ResourceGuard,
	queue: &patience::Queue,
	patience: &mut Patience,
) -> Result<Started> {
	let root = connections.root();
	let (limit, scope, held_lock) = patience
		.run("starting on the spool", async || {
			ensure!(spool::exists(root)?, "run init first");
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
	let (ack, checkpoint) = patience
		.run("reading the ACK", async || {
			let ledger = Ledger::open(root)?;
			let ack = storage::ack(root)?;
			queue.read(|queue| ledger.check_queue(queue, ack))?;
			let deleted = queue.read(|queue| resume_after(root, queue, position))?;
			if deleted > 0 {
				eprintln!(
					"EDDN worker: {deleted} messages after {position} are no longer in the spool; fill-gaps or the next dumps have to replace them"
				);
			}
			let mut ack = storage::ack(root)?;
			if let Some(n) = replay {
				ack = queue.read(|queue| rewind(root, queue, n))?;
			}
			let checkpoint = checkpoint::Worker::open(root, intake.clone(), ack, policy)?;
			Ok((ack, checkpoint))
		})
		.await?;
	Ok(Started {
		limit,
		intake,
		projection,
		budget,
		ack,
		checkpoint: checkpoint
			.with_gate(patience.gate.clone())
			.closing(connections),
		_lock: held_lock,
	})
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

/// Start the retention thread again if it ended.
fn revive(retention: &mut Option<retention::Running>) -> Result<()> {
	retention
		.as_mut()
		.map_or(Ok(()), retention::Running::revive)
}

/// Pass over handled messages that were deleted, from `n` on. Returns the last
/// one.
async fn skip_deleted(
	n: u64,
	through: u64,
	queue: &patience::Queue,
	checkpoint: &mut checkpoint::Worker,
	patience: &mut Patience,
) -> Result<u64> {
	patience
		.run(READING, async || {
			let next = queue.read(|queue| queue.next_retained(n..=through))?;
			checkpoint.skip_deleted(n, next, through)
		})
		.await?
		.with_context(|| format!("queue sequence gap at {n}"))
}

#[expect(
	clippy::too_many_arguments,
	reason = "the CLI and the tests choose every part of one worker run"
)]
pub(crate) async fn run(
	root: &Path,
	url: Option<&str>,
	once: bool,
	replay: Option<u64>,
	policy: checkpoint::Policy,
	retention: Option<retention::Policy>,
	guard: &ResourceGuard,
	patience: Patience,
) -> Result<()> {
	let connections = edd_eddn::Connections::new(root);
	let run = project_spool(
		&connections,
		url,
		once,
		replay,
		policy,
		retention,
		guard,
		patience,
	);
	// A lock this process cannot release would stop capture. Everything that is
	// not acknowledged yet is projected again after a restart.
	tokio::select! {
		biased;
		result = run => result,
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

#[expect(
	clippy::too_many_arguments,
	clippy::too_many_lines,
	reason = "one loop keeps projection, durability and the ACK in their required order"
)]
async fn project_spool(
	connections: &edd_eddn::Connections,
	url: Option<&str>,
	once: bool,
	replay: Option<u64>,
	policy: checkpoint::Policy,
	retention: Option<retention::Policy>,
	guard: &ResourceGuard,
	mut patience: Patience,
) -> Result<()> {
	let root = connections.root();
	let queue = patience::Queue::new(connections, patience.gate.clone());
	let Started {
		limit,
		intake,
		mut projection,
		mut budget,
		mut ack,
		mut checkpoint,
		_lock,
	} = start_worker(
		url,
		replay,
		policy,
		connections,
		guard,
		&queue,
		&mut patience,
	)
	.await?;
	let quota = retention.map(|policy| policy.quota_bytes);
	// The worker lock is held and the ACK is where projection starts.
	let mut retention = retention
		.map(|policy| retention::Retention::sharing(connections, policy).spawn())
		.transpose()?;
	let mut quarantine = edd_eddn::Quarantine::sharing(connections);
	let mut status = eddn_status::Publisher::new(root, intake);
	let mut outcomes = eddn_outcomes::Outcomes::new(root, quota);
	let mut retry = replay::Retry::new();
	loop {
		let latest = patience
			.run(READING, async || {
				guard.check(&limit)?;
				queue.latest()
			})
			.await?;
		let through = latest.max(ack);
		while ack < through {
			revive(&mut retention)?;
			tokio::select! {
				biased;
				() = patience.interrupted() => {
					finish(projection.connection(), &mut checkpoint, &mut status, &mut outcomes, &queue, &mut patience).await?;
					ensure!(!once, "finite replay interrupted before its watermark; durable checkpoint retained");
					return Ok(());
				},
				() = std::future::ready(()) => {}
			}
			let n = ack.checked_add(1).context("queue sequence overflow")?;
			let page = patience
				.run(READING, async || {
					queue.read(|queue| next_page(queue, n, through))
				})
				.await?;
			if page.is_empty() {
				ack = skip_deleted(n, through, &queue, &mut checkpoint, &mut patience).await?;
				projection.set_position(ack).await?;
				checkpoint
					.publish_if_due(projection.connection(), &mut patience)
					.await?;
				continue;
			}
			patience
				.run(BUDGET, async || {
					guard.check(&limit)?;
					budget.check(projection.connection()).await
				})
				.await?;
			let messages: Vec<_> = page.iter().collect();
			let projected = projection
				.project(&mut quarantine, &messages, &mut patience)
				.await?;
			ack += projected.len() as u64;
			projection.set_position(ack).await?;
			for Projected {
				report,
				observed,
				entry,
			} in projected
			{
				checkpoint
					.watch_refusals(projection.connection(), &mut patience, &report)
					.await?;
				// Commits (asynchronous) and quarantine precede publication, which
				// flushes WAL synchronously before the ACK rename. A crash replays at
				// most the unpublished batch through canonical deduplication; raw
				// capture is unchanged. No ACK can cover an unprocessed, failed or
				// not-yet-durable record.
				status.observe(entry.sequence, observed, &report);
				checkpoint.completed(entry, report)?;
			}
			checkpoint
				.publish_if_due(projection.connection(), &mut patience)
				.await?;
			// The database status copies the ACK file only after its publication.
			status
				.publish(projection.connection(), checkpoint.durable(), |ack| {
					outcomes.sample(&queue, ack)
				})
				.await;
		}
		tick();
		revive(&mut retention)?;
		if once {
			// A worker that must restart leaves an open run undecided.
			if patience.check_executable().is_ok() {
				checkpoint.settle();
			}
			break;
		}
		checkpoint
			.publish_if_due(projection.connection(), &mut patience)
			.await?;
		status
			.publish(projection.connection(), checkpoint.durable(), |ack| {
				outcomes.sample(&queue, ack)
			})
			.await;
		if retry.due() {
			let shutdown = async {
				patience.interrupted().await;
				Ok(())
			};
			if retry.run(connections, url, guard, shutdown).await {
				break;
			}
		}
		tokio::select! { ()=patience.interrupted()=>break, ()=tokio::time::sleep(Duration::from_secs(1))=>{} }
	}
	// A finite drain and a graceful interrupt both publish the completed tail.
	finish(
		projection.connection(),
		&mut checkpoint,
		&mut status,
		&mut outcomes,
		&queue,
		&mut patience,
	)
	.await
}

/// Publish the completed work. An error if the worker ends because only a
/// restart helps.
async fn finish(
	connection: &mut database::Connection,
	checkpoint: &mut checkpoint::Worker,
	status: &mut eddn_status::Publisher,
	outcomes: &mut eddn_outcomes::Outcomes,
	queue: &patience::Queue,
	patience: &mut Patience,
) -> Result<()> {
	checkpoint.publish(connection, patience).await?;
	status
		.publish_final(connection, checkpoint.durable(), |ack| {
			outcomes.sample(queue, ack)
		})
		.await;
	patience.check_executable()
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
		let mut queue = spool::Queue::open(root, u64::MAX, 0)?;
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
