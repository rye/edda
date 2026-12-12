use crate::{
	CountedInput, InterruptibleInput, Progress, ResourceGuard, budget, check_import_interrupt,
	checkpoint::Cadence,
	chunks::{Batch, Chunks},
	decode, is_clean_import_stop, parser, reporting,
	scope::Scope,
	storage::atomic,
	timed_checkpoint,
};
use anyhow::{Context, Result};
use edda_galaxy::write_timing::{Observer, Phase, measure, observe_blocking};
use sqlx::{Connection, PgConnection};
use std::{
	cell::Cell,
	fs::File,
	io::BufReader,
	path::Path,
	sync::atomic::AtomicBool,
	thread,
	time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::mpsc, time::timeout};

const QUEUED_CHUNKS: usize = 2;
const GROUP_CHUNKS: usize = 4;
const GROUP_TIME: Duration = Duration::from_secs(1);
const CHECKPOINT_CHUNKS: u64 = 16;
const GROUP_RETRIES: u32 = 3;

pub struct Import<'a> {
	pub source: &'a Path,
	pub encoding: &'a str,
	pub bound: usize,
	pub scope: &'a Scope,
	pub stop: &'a AtomicBool,
	pub artifact: &'a str,
	pub checkpoint: &'a Path,
	pub guard: &'a ResourceGuard,
}

impl Import<'_> {
	pub fn run(
		&self,
		handle: &Handle,
		progress: Progress,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
		reporting: &mut reporting::Import,
		observer: Observer,
	) -> Result<()> {
		thread::scope(|scope| {
			let (send, mut recv) = mpsc::channel(QUEUED_CHUNKS);
			let initial = progress.clone();
			let parser =
				scope.spawn(move || observe_blocking(observer, || self.parse(initial, send)));
			let mut checkpoint = Checkpoint::new(progress);
			let written =
				handle.block_on(self.write(&mut recv, db, budget, reporting, &mut checkpoint));
			// Disconnect before joining: the parser may be waiting on a full channel.
			drop(recv);
			let parsed = parser
				.join()
				.map_err(|_| anyhow::anyhow!("Spansh parser panicked"));
			let result = written.and_then(|()| parsed?).and_then(|bytes| {
				check_import_interrupt(self.stop)?;
				checkpoint.progress.complete = true;
				checkpoint.input_bytes = Some(bytes);
				Ok(())
			});
			let stopped = result.as_ref().is_err_and(is_clean_import_stop);
			// On every exit, only the latest successfully committed prefix can be
			// published. A parser error leaves an unfinished chunk for replay.
			let publication =
				handle.block_on(checkpoint.publish(self.checkpoint, reporting, stopped));
			match result {
				Ok(()) => publication,
				Err(error) => publication
					.with_context(|| format!("persist committed Spansh progress after {error:#}"))
					.and(Err(error)),
			}
		})
	}

	fn parse(&self, progress: Progress, send: mpsc::Sender<Batch>) -> Result<u64> {
		let bytes = Cell::new(0);
		let source = BufReader::new(CountedInput {
			file: File::open(self.source)?,
			bytes: &bytes,
		});
		let input = decode(source, self.encoding)?;
		let mut reader = BufReader::new(InterruptibleInput {
			input,
			stop: self.stop,
		});
		let initial_ordinal = progress.ordinal;
		let mut chunks = Chunks::new(progress);
		let mut emit = |batch| send.blocking_send(batch).context("Spansh writer stopped");
		let scanned = parser::array(&mut reader, self.bound, |n, v| {
			check_import_interrupt(self.stop)?;
			anyhow::ensure!(!send.is_closed(), "Spansh writer stopped");
			chunks.accept(
				n,
				self.scope.decide(&v["coords"]),
				v,
				bytes.get(),
				&mut emit,
			)
		})?;
		check_import_interrupt(self.stop)?;
		if scanned > initial_ordinal {
			chunks.flush(&mut emit)?;
		}
		Ok(bytes.get())
	}

	async fn write(
		&self,
		recv: &mut mpsc::Receiver<Batch>,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
		reporting: &mut reporting::Import,
		checkpoint: &mut Checkpoint,
	) -> Result<()> {
		loop {
			check_import_interrupt(self.stop)?;
			if checkpoint.cadence.due() {
				checkpoint
					.publish(self.checkpoint, reporting, false)
					.await?;
			}
			let first = match checkpoint.cadence.remaining() {
				Some(remaining) => match timeout(remaining, recv.recv()).await {
					Ok(batch) => batch,
					Err(_) => continue,
				},
				None => recv.recv().await,
			};
			let Some(first) = first else { return Ok(()) };
			check_import_interrupt(self.stop)?;
			if first.values.is_empty() {
				checkpoint.committed(first, reporting);
				continue;
			}
			self.admit(db, budget).await?;
			check_import_interrupt(self.stop)?;
			let (batches, skipped, result) = self.group(first, recv, db, budget).await?;
			for batch in batches {
				checkpoint.committed(batch, reporting);
			}
			checkpoint.progress.skipped_future_patches += skipped;
			result?;
		}
	}

	async fn admit(&self, db: &mut PgConnection, budget: &mut budget::Monitor) -> Result<()> {
		self.guard.check()?;
		budget.check(db).await
	}

	async fn group(
		&self,
		first: Batch,
		recv: &mut mpsc::Receiver<Batch>,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
	) -> Result<(Vec<Batch>, u64, Result<()>)> {
		let mut batches = vec![first];
		let mut tx = db.begin().await?;
		let started = Instant::now();
		let mut stopped = Ok(());
		let mut skipped = 0;
		let written = async {
			loop {
				skipped += ingest(&mut tx, batches.last().unwrap(), self.artifact).await?;
				stopped = check_import_interrupt(self.stop);
				if stopped.is_err()
					|| batches.len() == GROUP_CHUNKS
					|| started.elapsed() >= GROUP_TIME
				{
					break;
				}
				let remaining = GROUP_TIME.saturating_sub(started.elapsed());
				let Ok(Some(next)) = timeout(remaining, recv.recv()).await else {
					break;
				};
				stopped = check_import_interrupt(self.stop);
				if stopped.is_ok() && !next.values.is_empty() {
					stopped = self.admit(&mut tx, budget).await;
				}
				if let Err(error) = &stopped {
					// A failed budget query can abort the PostgreSQL transaction.
					if error.downcast_ref::<sqlx::Error>().is_some() {
						batches.push(next);
						return std::mem::replace(&mut stopped, Ok(()));
					}
					break;
				}
				batches.push(next);
			}
			Ok(())
		}
		.await;
		let attempt = match written {
			Ok(()) => measure(Phase::Commit, tx.commit(), |_| 0)
				.await
				.map_err(Into::into),
			Err(error) => {
				tx.rollback()
					.await
					.context("roll back Spansh transaction group")?;
				Err(error)
			}
		};
		if let Err(error) = attempt {
			skipped = self.retry_group(db, budget, &batches, error).await?;
		}
		Ok((batches, skipped, stopped))
	}

	// Each chunk takes the same transaction-scoped advisory lock, serializing
	// baseline writers for the whole group. Entity locks are sorted within a
	// chunk, but across chunks the group can acquire a lower key after a higher
	// one. EDDN doesn't take the advisory lock and may deadlock with a group.
	// PostgreSQL aborts the transaction in that case. Replay its exact input,
	// in source order, with fresh locks and no progress from the failed attempt.
	async fn retry_group(
		&self,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
		batches: &[Batch],
		mut error: anyhow::Error,
	) -> Result<u64> {
		for attempt in 0..GROUP_RETRIES {
			if !retryable(&error) {
				break;
			}
			tokio::time::sleep(Duration::from_millis(25 << attempt)).await;
			check_import_interrupt(self.stop)?;
			let mut tx = db.begin().await?;
			let mut skipped = 0;
			let result = async {
				for batch in batches {
					if !batch.values.is_empty() {
						check_import_interrupt(self.stop)?;
						self.admit(&mut tx, budget).await?;
						skipped += ingest(&mut tx, batch, self.artifact).await?;
					}
				}
				Ok(())
			}
			.await;
			error = match result {
				Ok(()) => match measure(Phase::Commit, tx.commit(), |_| 0).await {
					Ok(()) => return Ok(skipped),
					Err(error) => error.into(),
				},
				Err(error) => {
					tx.rollback()
						.await
						.context("roll back Spansh transaction group")?;
					error
				}
			};
		}
		Err(error)
	}
}

async fn ingest(db: &mut PgConnection, batch: &Batch, artifact: &str) -> Result<u64> {
	if batch.values.is_empty() {
		return Ok(0);
	}
	let report = measure(
		Phase::ChunkWrite,
		edda_galaxy::ingest_spansh_chunk(db, &batch.values, artifact),
		|_| batch.values.len() as u64,
	)
	.await?;
	Ok(report.skipped_future_patches)
}

fn retryable(error: &anyhow::Error) -> bool {
	matches!(
		error
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("40P01" | "40001")
	)
}

struct Checkpoint {
	progress: Progress,
	input_bytes: Option<u64>,
	durable_ordinal: u64,
	cadence: Cadence,
}

impl Checkpoint {
	fn new(progress: Progress) -> Self {
		Self {
			durable_ordinal: progress.ordinal,
			progress,
			input_bytes: None,
			cadence: Cadence::with_limit(CHECKPOINT_CHUNKS),
		}
	}

	fn committed(&mut self, mut batch: Batch, reporting: &mut reporting::Import) {
		if batch.progress.ordinal > self.progress.ordinal {
			reporting.spansh(&batch.values);
			batch.progress.skipped_future_patches = self.progress.skipped_future_patches;
			self.progress = batch.progress;
			self.input_bytes = Some(batch.input_bytes);
			self.cadence.completed();
		}
	}

	async fn publish(
		&mut self,
		path: &Path,
		reporting: &mut reporting::Import,
		stopped: bool,
	) -> Result<()> {
		if self.progress.complete || self.progress.ordinal > self.durable_ordinal {
			timed_checkpoint(|| atomic(path, &self.progress))?;
			self.durable_ordinal = self.progress.ordinal;
			self.cadence.published();
		}
		reporting
			.publish(&self.progress, self.input_bytes, stopped)
			.await;
		Ok(())
	}
}

#[cfg(test)]
#[path = "spansh_tests.rs"]
mod tests;
