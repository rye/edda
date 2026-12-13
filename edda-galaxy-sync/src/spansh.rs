use crate::{
	CountedInput, InterruptibleInput, Progress, ResourceGuard, budget, check_import_interrupt,
	checkpoint::Cadence,
	chunks::{Batch, Chunks},
	db_retry, decode,
	download::Artifact,
	is_clean_import_stop, parser, reporting,
	scope::Scope,
	shard_queue::ShardCheckpoint,
	spansh_chain,
	storage::atomic,
	timed_checkpoint,
};
use anyhow::{Context, Result};
use edda_galaxy::PreparedSpanshChunk;
use edda_galaxy::write_timing::{Observer, Phase, measure, observe_blocking, record_elapsed};
use serde_json::Value;
use sqlx::{Connection, PgConnection, PgPool};
use std::{
	cell::Cell,
	io::BufReader,
	path::Path,
	sync::{Arc, Mutex, atomic::AtomicBool},
	thread,
	time::{Duration, Instant},
};
use tokio::{
	runtime::Handle,
	sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
	task::JoinHandle,
	time::timeout,
};

const GROUP_CHUNKS: usize = 4;
// Bound how long a writer wait can outlive SIGINT or SIGTERM.
const STOP_POLL: Duration = Duration::from_millis(100);
const MAX_PREPARE_MS: u32 = 300_000;

#[derive(Clone, Copy)]
pub struct Preparation {
	workers: u32,
	queue: u32,
	statement_timeout: Duration,
	deadline: Duration,
}

impl Default for Preparation {
	fn default() -> Self {
		Self {
			workers: 4,
			queue: 4,
			statement_timeout: Duration::from_secs(30),
			deadline: Duration::from_secs(30),
		}
	}
}

impl Preparation {
	pub fn from_env() -> Result<Self> {
		fn millis(duration: Duration) -> u32 {
			u32::try_from(duration.as_millis()).expect("default preparation limit fits in u32")
		}
		fn setting(key: &str, default: u32, max: u32) -> Result<u32> {
			match std::env::var(key) {
				Ok(value) => {
					let value = value
						.parse::<u32>()
						.with_context(|| format!("invalid {key}"))?;
					anyhow::ensure!((1..=max).contains(&value), "{key} must be in 1..={max}");
					Ok(value)
				}
				Err(std::env::VarError::NotPresent) => Ok(default),
				Err(error) => Err(error).with_context(|| format!("invalid {key}")),
			}
		}

		let defaults = Self::default();
		Ok(Self {
			workers: setting("EDDA_SPANSH_PREPARE_WORKERS", defaults.workers, 16)?,
			queue: setting("EDDA_SPANSH_PREPARE_QUEUE", defaults.queue, 32)?,
			statement_timeout: Duration::from_millis(u64::from(setting(
				"EDDA_SPANSH_PREPARE_STATEMENT_TIMEOUT_MS",
				millis(defaults.statement_timeout),
				MAX_PREPARE_MS,
			)?)),
			deadline: Duration::from_millis(u64::from(setting(
				"EDDA_SPANSH_PREPARE_DEADLINE_MS",
				millis(defaults.deadline),
				MAX_PREPARE_MS,
			)?)),
		})
	}

	async fn statement_timeout(
		self,
		db: &mut PgConnection,
		local: bool,
	) -> Result<(), sqlx::Error> {
		sqlx::query("SELECT set_config('statement_timeout', $1, $2)")
			.bind(format!("{}ms", self.statement_timeout.as_millis()))
			.bind(local)
			.execute(db)
			.await?;
		Ok(())
	}
}

pub fn prefetch_pool(options: sqlx::postgres::PgConnectOptions, settings: Preparation) -> PgPool {
	sqlx::postgres::PgPoolOptions::new()
		.max_connections(settings.workers)
		.acquire_timeout(settings.deadline)
		.after_connect(move |db, _| {
			Box::pin(async move {
				sqlx::query("SET default_transaction_read_only = on")
					.execute(&mut *db)
					.await?;
				settings.statement_timeout(db, false).await
			})
		})
		.connect_lazy_with(options)
}

struct ReadyBatch {
	batch: Batch,
	prepared: Option<PreparedSpanshChunk>,
}

type PrepareResult = (Duration, Result<PreparedSpanshChunk>);
type PrepareJob = JoinHandle<PrepareResult>;
type PrepareRequest = (Arc<[Value]>, oneshot::Sender<PrepareResult>);

struct PreparingBatch {
	// Keep the input outside the job so a failed worker cannot lose a batch.
	batch: Batch,
	job: Option<PrepareJob>,
}

struct OrderedPreparation {
	queue: mpsc::Receiver<PreparingBatch>,
	head: Option<PreparingBatch>,
	warned: bool,
	// Dropping the writer's end cancels readers whose results nobody can use.
	_readers: watch::Sender<()>,
}

struct PreparationWait(Instant);

impl Drop for PreparationWait {
	fn drop(&mut self) {
		record_elapsed(Phase::PrepareWait, self.0.elapsed(), 0, false);
	}
}

impl OrderedPreparation {
	async fn recv(&mut self) -> Option<ReadyBatch> {
		if self.head.is_none() {
			self.head = self.queue.recv().await;
		}
		let head = self.head.as_mut()?;
		let prepared = if let Some(job) = &mut head.job {
			// Deadlines can cancel recv. Preserve the head and count only
			// time actively waiting for this job, including canceled waits.
			let (elapsed, result) = {
				let _wait = PreparationWait(Instant::now());
				match job.await {
					Ok(result) => result,
					Err(error) => (Duration::ZERO, Err(error.into())),
				}
			};
			let rows = head.batch.values.len() as u64;
			match result {
				Ok(prepared) => {
					record_elapsed(Phase::Prepare, elapsed, rows, false);
					self.warned = false;
					Some(prepared)
				}
				Err(error) => {
					record_elapsed(Phase::Prepare, elapsed, 0, true);
					if !self.warned {
						eprintln!(
							"warning: Spansh preparation failed, retrying on the writer connection: {error:#}"
						);
						self.warned = true;
					}
					None
				}
			}
		} else {
			None
		};
		Some(ReadyBatch {
			batch: self.head.take().expect("ordered preparation head").batch,
			prepared,
		})
	}
}

#[derive(Default)]
struct PrepareCooldown {
	until: Option<Instant>,
	delay: Duration,
}

impl PrepareCooldown {
	fn record(&mut self, started: Instant, now: Instant, success: bool) {
		// A job already in flight cannot reset or extend a newer cooldown.
		if self.until.is_some_and(|until| started < until) {
			return;
		}
		if success {
			*self = Self::default();
		} else {
			self.delay = (self.delay * 2).clamp(Duration::from_secs(30), Duration::from_secs(60));
			self.until = Some(now + self.delay);
		}
	}
}

#[derive(Clone)]
struct Readers {
	pool: PgPool,
	deadline: Duration,
	artifact: Arc<str>,
	cooldown: Arc<Mutex<PrepareCooldown>>,
	observer: Arc<Mutex<Observer>>,
	writer: watch::Receiver<()>,
}

async fn prepare_queue(
	mut parsed: mpsc::Receiver<Batch>,
	ordered: mpsc::Sender<PreparingBatch>,
	pool: PgPool,
	artifact: &str,
	settings: Preparation,
	(observer, writer): (Observer, watch::Receiver<()>),
) {
	let workers = Arc::new(Semaphore::new(settings.workers as usize));
	let cooldown = Arc::new(Mutex::new(PrepareCooldown::default()));
	let readers = Readers {
		pool,
		deadline: settings.deadline,
		artifact: artifact.into(),
		cooldown: Arc::clone(&cooldown),
		observer: Arc::new(Mutex::new(observer)),
		writer,
	};
	while let Ok(slot) = ordered.reserve().await {
		let batch = tokio::select! {
			() = ordered.closed() => break,
			batch = parsed.recv() => batch,
		};
		let Some(batch) = batch else { break };
		if batch.values.is_empty() {
			slot.send(PreparingBatch { batch, job: None });
			continue;
		}
		let permit = tokio::select! {
			() = ordered.closed() => break,
			permit = Arc::clone(&workers).acquire_owned() => permit.expect("open preparation pool"),
		};
		if ordered.is_closed() {
			break;
		}
		if cooldown
			.lock()
			.unwrap()
			.until
			.is_some_and(|until| Instant::now() < until)
		{
			slot.send(PreparingBatch { batch, job: None });
			continue;
		}
		// Share payload reads among batches already available without waiting
		// for the parser or borrowing capacity from the ordered queue.
		let mut group = vec![(slot, batch)];
		while group.len() < GROUP_CHUNKS {
			let Ok(slot) = ordered.try_reserve() else {
				break;
			};
			let Ok(batch) = parsed.try_recv() else { break };
			group.push((slot, batch));
		}
		let mut requests = Vec::new();
		for (slot, batch) in group {
			let job = if batch.values.is_empty() {
				None
			} else {
				let (send, receive) = oneshot::channel();
				requests.push((Arc::clone(&batch.values), send));
				Some(tokio::spawn(async move {
					receive
						.await
						.unwrap_or_else(|error| (Duration::ZERO, Err(error.into())))
				}))
			};
			slot.send(PreparingBatch { batch, job });
		}
		spawn_preparation(requests, readers.clone(), permit);
	}
	drop(ordered);
	drop(parsed);
	// Let outstanding readers finish or observe the writer's exit before
	// returning to the caller. They can only read the database.
	let _drained = workers.acquire_many(settings.workers).await;
}

fn spawn_preparation(
	requests: Vec<PrepareRequest>,
	readers: Readers,
	permit: OwnedSemaphorePermit,
) {
	let handle = Handle::current();
	tokio::task::spawn_blocking(move || {
		let _permit = permit;
		let start = Instant::now();
		let deadline = readers.deadline;
		let cooldown = Arc::clone(&readers.cooldown);
		let observer = Arc::clone(&readers.observer);
		let (systems, replies): (Vec<_>, Vec<_>) = requests.into_iter().unzip();
		let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
			observe_blocking(
				Box::new(move |sample| observer.lock().unwrap()(sample)),
				|| handle.block_on(read_preparation_group(readers, systems)),
			)
		}))
		.unwrap_or_else(|_| Err(anyhow::anyhow!("Spansh preparation worker panicked")));
		let elapsed = start.elapsed();
		let result = result.and_then(|prepared| {
			// A decode or encode can finish without yielding to the timer.
			anyhow::ensure!(elapsed < deadline, "Spansh preparation reader deadline");
			Ok(prepared)
		});
		cooldown
			.lock()
			.unwrap()
			.record(start, Instant::now(), result.is_ok());
		match result {
			Ok(prepared) => {
				for (reply, chunk) in replies.into_iter().zip(prepared) {
					let _ = reply.send((elapsed, Ok(chunk)));
				}
			}
			Err(error) => {
				for reply in replies {
					let _ = reply.send((elapsed, Err(anyhow::anyhow!("{error:#}"))));
				}
			}
		}
	});
}

async fn read_preparation_group(
	mut readers: Readers,
	systems: Vec<Arc<[Value]>>,
) -> Result<Vec<PreparedSpanshChunk>> {
	let mut connection = None;
	let result = {
		let read = timeout(readers.deadline, async {
			let db = connection.insert(readers.pool.acquire().await?);
			edda_galaxy::prepare_spansh_group(db, systems, &readers.artifact).await
		});
		tokio::select! {
			result = read => result.context("Spansh preparation reader deadline"),
			// The writer stopped; its sender is never used otherwise.
			_ = readers.writer.changed() => Err(anyhow::anyhow!("Spansh writer stopped")),
		}
	};
	match result {
		Ok(result) => result,
		Err(error) => {
			// The abandoned statement may still be running on this connection.
			if let Some(mut db) = connection {
				db.close_on_drop();
			}
			Err(error)
		}
	}
}

/// Await `work` until it finishes or the import is interrupted.
async fn unless_stopped<T>(stop: &AtomicBool, work: impl Future<Output = T>) -> Result<T> {
	tokio::pin!(work);
	loop {
		check_import_interrupt(stop)?;
		if let Ok(value) = timeout(STOP_POLL, &mut work).await {
			return Ok(value);
		}
	}
}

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
	pub preparation: Preparation,
	pub scope: &'a Scope,
	pub stop: &'a AtomicBool,
	pub artifact: &'a str,
	pub coverage_artifact: Option<(&'a Artifact, spansh_chain::MonthMode)>,
	pub checkpoint: CheckpointTarget<'a>,
	pub guard: &'a ResourceGuard,
	pub limit: &'a crate::storage_limit::StorageLimit,
}

#[derive(Clone, Copy)]
pub enum CheckpointTarget<'a> {
	File(&'a Path),
	Shard(&'a ShardCheckpoint<'a>),
}

impl Import<'_> {
	pub fn run(
		&self,
		handle: &Handle,
		progress: Progress,
		connections: (&mut PgConnection, PgPool),
		budget: &mut budget::Monitor,
		reporting: &mut reporting::Import,
		observer: Observer,
	) -> Result<()> {
		thread::scope(|scope| {
			let (send, parsed_batches) = mpsc::channel(self.preparation.queue as usize);
			let (ordered, queue) = mpsc::channel(self.preparation.queue as usize);
			let (db, pool) = connections;
			let initial = progress.clone();
			let (observer, worker_observer) = crate::write_timing::share(observer);
			let (readers, writer) = watch::channel(());
			let parser =
				scope.spawn(move || observe_blocking(observer, || self.parse(initial, &send)));
			let mut checkpoint = Checkpoint::new(progress, self.timing.checkpoint);
			let ((), written) = handle.block_on(async {
				tokio::join!(
					prepare_queue(
						parsed_batches,
						ordered,
						pool,
						self.artifact,
						self.preparation,
						(worker_observer, writer),
					),
					async {
						let mut recv = OrderedPreparation {
							queue,
							head: None,
							warned: false,
							_readers: readers,
						};
						self.write(&mut recv, db, budget, reporting, &mut checkpoint)
							.await
					}
				)
			});
			let parsed = parser
				.join()
				.map_err(|_| anyhow::anyhow!("Spansh parser panicked"));
			let result = written.and_then(|()| parsed?).and_then(|bytes| {
				check_import_interrupt(self.stop)?;
				let mut complete = checkpoint.progress.clone();
				complete.complete = true;
				if let Some((artifact, month_mode)) = self.coverage_artifact {
					// The writer committed every chunk and the parser reached EOF.
					spansh_chain::record(&self.guard.root, artifact, &complete, month_mode)?;
				}
				checkpoint.progress = complete;
				checkpoint.input_bytes = Some(bytes);
				if let CheckpointTarget::Shard(shard) = self.checkpoint {
					shard.check_space()?;
					handle.block_on(shard.finish(db, &checkpoint.progress))?;
				}
				Ok(())
			});
			if result.is_err() {
				checkpoint.progress.complete = false;
			}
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

	fn parse(&self, progress: Progress, send: &mpsc::Sender<Batch>) -> Result<u64> {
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
		if let Some((artifact, _)) = self.coverage_artifact {
			chunks.measure(artifact);
		}
		let mut emit = |batch| send.blocking_send(batch).context("Spansh writer stopped");
		let scanned = parser::array(&mut reader, self.bound, initial_ordinal, |n, v| {
			check_import_interrupt(self.stop)?;
			anyhow::ensure!(!send.is_closed(), "Spansh writer stopped");
			chunks.accept(n, self.scope.spansh_decision(&v), v, bytes.get(), &mut emit)
		})?;
		if let CheckpointTarget::Shard(shard) = self.checkpoint {
			shard.check_count(scanned)?;
		}
		check_import_interrupt(self.stop)?;
		drop(reader);
		artifact_reader.finish(self.stop)?;
		if scanned > initial_ordinal {
			chunks.flush(&mut emit)?;
		}
		Ok(bytes.get())
	}

	async fn write(
		&self,
		recv: &mut OrderedPreparation,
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
				match timeout(remaining, unless_stopped(self.stop, recv.recv())).await {
					Ok(batch) => batch?,
					Err(_) => continue,
				}
			} else {
				unless_stopped(self.stop, recv.recv()).await?
			};
			let Some(first) = first else { return Ok(()) };
			check_import_interrupt(self.stop)?;
			if first.batch.values.is_empty() {
				if matches!(self.checkpoint, CheckpointTarget::Shard(_)) {
					self.admit(db, budget).await?;
					self.save_group(
						db,
						&first,
						&checkpoint.progress,
						&RejectionCounts::default(),
					)
					.await?;
				}
				checkpoint.committed(first.batch);
				continue;
			}
			self.admit(db, budget).await?;
			check_import_interrupt(self.stop)?;
			let (batches, counts, result) = self
				.group(
					first,
					recv,
					&mut pending,
					(db, budget),
					&checkpoint.progress,
				)
				.await?;
			for batch in batches {
				reporting.spansh(&batch.batch.values);
				checkpoint.committed(batch.batch);
			}
			counts.add_to(&mut checkpoint.progress);
			result?;
		}
	}

	async fn admit(&self, db: &mut PgConnection, budget: &mut budget::Monitor) -> Result<()> {
		self.check_space()?;
		budget.check(db).await
	}

	fn check_space(&self) -> Result<()> {
		self.guard.check(self.limit)?;
		if let CheckpointTarget::Shard(shard) = self.checkpoint {
			shard.check_space()?;
		}
		Ok(())
	}

	async fn save_group(
		&self,
		db: &mut PgConnection,
		last: &ReadyBatch,
		previous: &Progress,
		counts: &RejectionCounts,
	) -> Result<()> {
		if let CheckpointTarget::Shard(shard) = self.checkpoint {
			let mut progress = last.batch.progress.clone();
			progress.skipped_future_patches = previous.skipped_future_patches;
			progress.dropped_older_fields = previous.dropped_older_fields;
			counts.add_to(&mut progress);
			shard.save(db, &progress, false).await?;
		}
		if self.guard.fence.is_some() {
			sqlx::query("UPDATE edda_galaxy.maintenance_status SET ordinal = $1 WHERE singleton")
				.bind(i64::try_from(last.batch.progress.ordinal)?)
				.execute(db)
				.await?;
		}
		Ok(())
	}

	async fn group(
		&self,
		mut first: ReadyBatch,
		recv: &mut OrderedPreparation,
		pending: &mut Option<ReadyBatch>,
		(db, budget): (&mut PgConnection, &mut budget::Monitor),
		previous: &Progress,
	) -> Result<(Vec<ReadyBatch>, RejectionCounts, Result<()>)> {
		if first.prepared.is_none() {
			let started = Instant::now();
			let read = timeout(self.preparation.deadline, async {
				let mut read = db.begin().await?;
				self.preparation.statement_timeout(&mut read, true).await?;
				let prepared = edda_galaxy::prepare_spansh_chunk(
					&mut read,
					Arc::clone(&first.batch.values),
					self.artifact.to_owned(),
				)
				.await?;
				read.commit().await?;
				Ok::<_, anyhow::Error>(prepared)
			});
			// Stop without waiting for the read. The import then ends, and
			// the statement timeout bounds the abandoned read on the server.
			let result = unless_stopped(self.stop, read)
				.await?
				.context("Spansh fallback reader deadline")
				.and_then(std::convert::identity);
			record_elapsed(
				Phase::PrepareFallback,
				started.elapsed(),
				1,
				result.is_err(),
			);
			check_import_interrupt(self.stop)?;
			first.prepared = Some(result?);
		}
		let mut batches = vec![first];
		let mut tx = db.begin().await?;
		let started = Instant::now();
		let mut stopped = Ok(());
		let mut timings = ChunkTimings::default();
		let written = async {
			if let Some(fence) = &self.guard.fence {
				fence.check(&mut tx).await?;
			}
			let mut counts = RejectionCounts::default();
			loop {
				timings
					.ingest(&mut tx, batches.last().unwrap(), &mut counts)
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
					Ok(true)
						if started.elapsed() < self.timing.group
							&& (next.prepared.is_some() || next.batch.values.is_empty()) =>
					{
						batches.push(next);
					}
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
			self.save_group(&mut tx, batches.last().unwrap(), previous, &counts)
				.await?;
			Ok(counts)
		}
		.await;
		let attempt = timings.finish(tx, written).await?;
		let counts = match attempt {
			Ok(counts) => counts,
			Err(error) => {
				self.retry_group(db, budget, &batches, previous, error)
					.await?
			}
		};
		Ok((batches, counts, stopped))
	}

	fn can_extend(&self, budget: &budget::Monitor) -> Result<bool> {
		check_import_interrupt(self.stop)?;
		self.check_space()?;
		Ok(!budget.sample_due()?)
	}

	// The baseline advisory lock serializes baseline writers. An EDDN writer
	// can still acquire entity locks between chunks. Either transaction can
	// lose a deadlock, so both paths retry from the beginning of the transaction.
	async fn retry_group(
		&self,
		db: &mut PgConnection,
		budget: &mut budget::Monitor,
		batches: &[ReadyBatch],
		previous: &Progress,
		mut error: anyhow::Error,
	) -> Result<RejectionCounts> {
		let mut retries = 0;
		while let Some(delay) = db_retry::backoff(&error, retries) {
			tokio::time::sleep(delay).await;
			check_import_interrupt(self.stop)?;
			self.admit(db, budget).await?;
			check_import_interrupt(self.stop)?;
			let mut tx = db.begin().await?;
			let mut timings = ChunkTimings::default();
			let result = async {
				if let Some(fence) = &self.guard.fence {
					fence.check(&mut tx).await?;
				}
				let mut counts = RejectionCounts::default();
				for batch in batches {
					if !batch.batch.values.is_empty() {
						check_import_interrupt(self.stop)?;
						self.check_space()?;
						timings.ingest(&mut tx, batch, &mut counts).await?;
					}
				}
				self.save_group(&mut tx, batches.last().unwrap(), previous, &counts)
					.await?;
				Ok(counts)
			}
			.await;
			match timings.finish(tx, result).await? {
				Ok(counts) => return Ok(counts),
				Err(failure) => error = failure,
			}
			retries += 1;
		}
		Err(error)
	}
}

#[derive(Default)]
struct RejectionCounts {
	future: u64,
	older: u64,
}

impl RejectionCounts {
	fn add_to(&self, progress: &mut Progress) {
		progress.skipped_future_patches += self.future;
		progress.dropped_older_fields += self.older;
	}
}

/// Count attempts for latency and errors, but assign rows only after outer commit.
#[derive(Default)]
struct ChunkTimings(Vec<(Duration, u64, bool)>);

impl ChunkTimings {
	async fn ingest(
		&mut self,
		db: &mut PgConnection,
		batch: &ReadyBatch,
		counts: &mut RejectionCounts,
	) -> Result<()> {
		if batch.batch.values.is_empty() {
			return Ok(());
		}
		let start = Instant::now();
		let prepared = batch
			.prepared
			.as_ref()
			.context("Spansh batch reached writer without preparation")?;
		let report = edda_galaxy::ingest_prepared_spansh_chunk(db, prepared).await;
		self.0.push((
			start.elapsed(),
			batch.batch.values.len() as u64,
			report.is_err(),
		));
		let report = report?;
		counts.future += report.skipped_future_patches;
		counts.older += report.dropped_older_fields;
		Ok(())
	}

	async fn finish(
		self,
		tx: sqlx::Transaction<'_, sqlx::Postgres>,
		written: Result<RejectionCounts>,
	) -> Result<Result<RejectionCounts>> {
		let result = match written {
			Ok(counts) => measure(Phase::Commit, tx.commit(), |()| 0)
				.await
				.map(|()| counts)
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
			batch.progress.dropped_older_fields = self.progress.dropped_older_fields;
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
		target: CheckpointTarget<'_>,
		reporting: &mut reporting::Import,
		stopped: bool,
	) -> Result<()> {
		match target {
			CheckpointTarget::File(path) => self.persist(path)?,
			CheckpointTarget::Shard(_) => self.cadence.published(),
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
