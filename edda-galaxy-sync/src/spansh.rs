use crate::{
	CountedInput, InterruptibleInput, Progress, ResourceGuard, budget, check_import_interrupt,
	checkpoint::Cadence,
	chunks::{Batch, Chunks},
	db_retry, decode, is_clean_import_stop, parser, reporting,
	scope::Scope,
	storage::atomic,
	timed_checkpoint,
};
use anyhow::{Context, Result};
use edda_galaxy::write_timing::{Observer, Phase, measure, observe_blocking, record_elapsed};
use sqlx::{Connection, PgConnection};
use std::{
	cell::Cell,
	io::BufReader,
	path::Path,
	sync::atomic::AtomicBool,
	thread,
	time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::mpsc, time::timeout};

const QUEUED_CHUNKS: usize = 2;
const GROUP_CHUNKS: usize = 4;
#[derive(Clone, Copy)]
pub struct Timing {
	group: Duration,
	checkpoint: Duration,
}

impl Default for Timing {
	fn default() -> Self {
		Self {
			group: Duration::from_secs(1),
			checkpoint: crate::checkpoint::INTERVAL,
		}
	}
}

pub struct Import<'a> {
	pub source: &'a crate::download::VerifiedArtifact,
	pub encoding: &'a str,
	pub bound: usize,
	pub timing: Timing,
	pub scope: &'a Scope,
	pub stop: &'a AtomicBool,
	pub artifact: &'a str,
	pub checkpoint: &'a Path,
	pub guard: &'a ResourceGuard,
	pub limit: &'a crate::storage_limit::StorageLimit,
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
			let mut checkpoint = Checkpoint::new(progress, self.timing.checkpoint);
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
		let mut artifact_reader = self.source.reader()?;
		let source = BufReader::new(CountedInput {
			reader: &mut artifact_reader,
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
		let scanned = parser::array(&mut reader, self.bound, initial_ordinal, |n, v| {
			check_import_interrupt(self.stop)?;
			anyhow::ensure!(!send.is_closed(), "Spansh writer stopped");
			chunks.accept(n, self.scope.spansh_decision(&v), v, bytes.get(), &mut emit)
		})?;
		check_import_interrupt(self.stop)?;
		drop(reader);
		artifact_reader.finish()?;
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
		let mut pending = None;
		loop {
			check_import_interrupt(self.stop)?;
			if checkpoint.cadence.due() {
				checkpoint
					.publish(self.checkpoint, reporting, false)
					.await?;
			}
			let first = if let Some(batch) = pending.take() {
				Some(batch)
			} else if let Some(remaining) = checkpoint.cadence.remaining() {
				match timeout(remaining, recv.recv()).await {
					Ok(batch) => batch,
					Err(_) => continue,
				}
			} else {
				recv.recv().await
			};
			let Some(first) = first else { return Ok(()) };
			check_import_interrupt(self.stop)?;
			if first.values.is_empty() {
				checkpoint.committed(first);
				continue;
			}
			self.admit(db, budget).await?;
			check_import_interrupt(self.stop)?;
			let (batches, skipped, result) =
				self.group(first, recv, &mut pending, db, budget).await?;
			for batch in batches {
				reporting.spansh(&batch.values);
				checkpoint.committed(batch);
			}
			checkpoint.progress.skipped_future_patches += skipped;
			result?;
		}
	}

	async fn admit(&self, db: &mut PgConnection, budget: &mut budget::Monitor) -> Result<()> {
		self.guard.check(self.limit)?;
		budget.check(db).await
	}

	async fn group(
		&self,
		first: Batch,
		recv: &mut mpsc::Receiver<Batch>,
		pending: &mut Option<Batch>,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
	) -> Result<(Vec<Batch>, u64, Result<()>)> {
		let mut batches = vec![first];
		let mut tx = db.begin().await?;
		let started = Instant::now();
		let mut stopped = Ok(());
		let mut timings = ChunkTimings::default();
		let written = async {
			let mut skipped = 0;
			loop {
				skipped += timings
					.ingest(&mut tx, batches.last().unwrap(), self.artifact)
					.await?;
				if batches.len() == GROUP_CHUNKS || started.elapsed() >= self.timing.group {
					break;
				}
				match self.can_extend(budget) {
					Ok(false) => break,
					Ok(true) => {}
					Err(error) => {
						stopped = Err(error);
						break;
					}
				}
				let remaining = self.timing.group.saturating_sub(started.elapsed());
				let Ok(Some(next)) = timeout(remaining, recv.recv()).await else {
					break;
				};
				match self.can_extend(budget) {
					Ok(true) if started.elapsed() < self.timing.group => batches.push(next),
					Ok(_) => {
						*pending = Some(next);
						break;
					}
					Err(error) => {
						stopped = Err(error);
						break;
					}
				}
			}
			Ok(skipped)
		}
		.await;
		let attempt = timings.finish(tx, written).await?;
		let skipped = match attempt {
			Ok(skipped) => skipped,
			Err(error) => self.retry_group(db, budget, &batches, error).await?,
		};
		Ok((batches, skipped, stopped))
	}

	fn can_extend(&self, budget: &budget::Monitor) -> Result<bool> {
		check_import_interrupt(self.stop)?;
		self.guard.check(self.limit)?;
		Ok(!budget.sample_due()?)
	}

	// The baseline advisory lock serializes baseline writers. An EDDN writer
	// can still acquire entity locks between chunks. Either transaction can
	// lose a deadlock, so both paths retry from the beginning of the transaction.
	async fn retry_group(
		&self,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
		batches: &[Batch],
		mut error: anyhow::Error,
	) -> Result<u64> {
		let mut retries = 0;
		while let Some(delay) = db_retry::backoff(&error, retries) {
			tokio::time::sleep(delay).await;
			check_import_interrupt(self.stop)?;
			self.admit(db, budget).await?;
			check_import_interrupt(self.stop)?;
			let mut tx = db.begin().await?;
			let mut timings = ChunkTimings::default();
			let result = async {
				let mut skipped = 0;
				for batch in batches {
					if !batch.values.is_empty() {
						check_import_interrupt(self.stop)?;
						self.guard.check(self.limit)?;
						skipped += timings.ingest(&mut tx, batch, self.artifact).await?;
					}
				}
				Ok(skipped)
			}
			.await;
			match timings.finish(tx, result).await? {
				Ok(skipped) => return Ok(skipped),
				Err(failure) => error = failure,
			}
			retries += 1;
		}
		Err(error)
	}
}

/// Count attempts for latency and errors, but assign rows only after outer commit.
#[derive(Default)]
struct ChunkTimings(Vec<(Duration, u64, bool)>);

impl ChunkTimings {
	async fn ingest(
		&mut self,
		db: &mut PgConnection,
		batch: &Batch,
		artifact: &str,
	) -> Result<u64> {
		if batch.values.is_empty() {
			return Ok(0);
		}
		let start = Instant::now();
		let report = edda_galaxy::ingest_spansh_chunk(db, &batch.values, artifact).await;
		self.0
			.push((start.elapsed(), batch.values.len() as u64, report.is_err()));
		Ok(report?.skipped_future_patches)
	}

	async fn finish(
		self,
		tx: sqlx::Transaction<'_, sqlx::Postgres>,
		written: Result<u64>,
	) -> Result<Result<u64>> {
		let result = match written {
			Ok(skipped) => measure(Phase::Commit, tx.commit(), |_| 0)
				.await
				.map(|()| skipped)
				.map_err(Into::into),
			Err(error) => {
				let rollback = tx.rollback().await;
				self.report(false);
				rollback.with_context(|| format!("roll back Spansh group after {error:#}"))?;
				return Ok(Err(error));
			}
		};
		self.report(result.is_ok());
		Ok(result)
	}

	fn report(self, committed: bool) {
		for (elapsed, rows, error) in self.0 {
			record_elapsed(
				Phase::ChunkWrite,
				elapsed,
				if committed { rows } else { 0 },
				error,
			);
		}
	}
}

struct Checkpoint {
	progress: Progress,
	input_bytes: Option<u64>,
	durable_ordinal: u64,
	cadence: Cadence,
}

impl Checkpoint {
	fn new(progress: Progress, interval: Duration) -> Self {
		Self {
			durable_ordinal: progress.ordinal,
			progress,
			input_bytes: None,
			cadence: Cadence::time_only(interval),
		}
	}

	fn committed(&mut self, mut batch: Batch) {
		if batch.progress.ordinal > self.progress.ordinal {
			batch.progress.skipped_future_patches = self.progress.skipped_future_patches;
			self.progress = batch.progress;
			self.input_bytes = Some(batch.input_bytes);
			self.cadence.completed();
		}
	}

	fn persist(&mut self, path: &Path) -> Result<()> {
		if self.progress.complete || self.progress.ordinal > self.durable_ordinal {
			timed_checkpoint(|| atomic(path, &self.progress))?;
			self.durable_ordinal = self.progress.ordinal;
			self.cadence.published();
		}
		Ok(())
	}

	async fn publish(
		&mut self,
		path: &Path,
		reporting: &mut reporting::Import,
		stopped: bool,
	) -> Result<()> {
		self.persist(path)?;
		reporting
			.publish(&self.progress, self.input_bytes, stopped)
			.await;
		Ok(())
	}
}

#[cfg(test)]
#[path = "spansh_tests.rs"]
mod tests;
