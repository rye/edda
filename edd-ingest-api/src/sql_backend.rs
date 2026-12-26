//! Optional bounded SQL metadata authority. No migration, role creation, network
//! collector/controller work or raw-content SQL storage occurs in handlers.
use super::{Store, now, valid_event_type};
use crate::database::{CommanderDatabase, Connection, FenceRow, InterestRow, ScopedPool};
use crate::failure::{Failure, FailureKind, fail, unavailable};
use crate::interest_view::InterestProjection;
use anyhow::{Context, Result, ensure};
use edd_commander::{Projection, StoredRecord};

use edd_commander::{
	ApiAuthority, CheckpointBounds, OnlineArchive, RuntimeContext, TickOutput, lookup_receipts,
	read_runtime_context, receipt_status, record_metadata,
};
use edd_domain::{CoarseInterest, CommanderId};
use edd_events::{Hub, StateSnapshot};
use edd_journal_protocol::{BatchReceipt, JournalBatch, RecordRejection, SCHEMA_VERSION};
use edd_pg_session::CauseLog;
use edd_runtime::{CommanderCapability, verify_commander_service};
use serde_json::{Value, json};
use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
struct Job {
	batch: JournalBatch,
	permit: Arc<crate::work::UploadPermit>,
	reply: oneshot::Sender<Result<BatchReceipt>>,
}
pub(super) struct Backend {
	pub(super) generation_id: uuid::Uuid,
	pub(super) journal_indexes: Arc<std::sync::Mutex<crate::journal_indexes::Indexes>>,
	jobs: mpsc::Sender<Job>,
	reader: ScopedPool,
	interest: ScopedPool,
	bounds: CheckpointBounds,
	commander: CommanderId,
	stream: String,
	available: Arc<AtomicBool>,
	reader_slots: Arc<tokio::sync::Semaphore>,
	interest_slots: Arc<tokio::sync::Semaphore>,
}
pub(super) struct JournalIndexFence {
	pub generation_id: uuid::Uuid,
	pub processed_through: u64,
	pub received_through: u64,
	pub transport_gap: bool,
}

pub(super) fn interest_from_row(
	row: Option<InterestRow>,
	commander: &CommanderId,
) -> std::result::Result<CoarseInterest, Failure> {
	let row =
		row.ok_or_else(|| fail(FailureKind::Unavailable, "commander_interest_unavailable"))?;
	let decode = || -> Result<CoarseInterest> {
		ensure!(
			row.commander_id == commander.as_str(),
			"fixed interest commander changed"
		);
		InterestProjection {
			source_generation: row.source_generation,
			source_revision: row.source_revision.parse()?,
			confirmed_position: row
				.confirmed_position
				.map(|position| {
					position
						.try_into()
						.map_err(|_wrong_length| anyhow::anyhow!("interest position shape differs"))
				})
				.transpose()?,
			observed_at: row.observed_at,
			received_at_unix: row.received_at_unix.map(|n| n.parse()).transpose()?,
			transport_gap: row.transport_gap,
		}
		.into_interest(commander.clone())
	};
	decode().map_err(|error| unavailable("commander_interest_invalid", error))
}

impl TryFrom<FenceRow> for JournalIndexFence {
	type Error = anyhow::Error;

	fn try_from(row: FenceRow) -> Result<Self> {
		Ok(Self {
			generation_id: row.generation_id.parse()?,
			processed_through: row.processed_through.parse()?,
			received_through: row.received_through.parse()?,
			transport_gap: row.transport_gap,
		})
	}
}

impl Backend {
	pub(super) async fn journal_index_fence(
		self: &Arc<Self>,
	) -> std::result::Result<JournalIndexFence, Failure> {
		let permit = self
			.reader_slots
			.clone()
			.try_acquire_owned()
			.map_err(|_busy| fail(FailureKind::Unavailable, "commander_reader_busy"))?;
		let backend = self.clone();
		let work = tokio::spawn(async move {
			let _permit = permit;
			let mut db = backend
				.reader
				.acquire()
				.await
				.map_err(|error| unavailable("commander_reader_busy", error))?;
			let row = CommanderDatabase::fence(&mut db)
				.await
				.map_err(|error| unavailable("journal_index_fence_unavailable", error))?;
			JournalIndexFence::try_from(row)
				.map_err(|error| unavailable("journal_index_fence_invalid", error))
		});
		tokio::time::timeout(Duration::from_secs(2), work)
			.await
			.map_err(|_elapsed| fail(FailureKind::Unavailable, "journal_index_fence_timeout"))?
			.map_err(|error| unavailable("journal_index_fence_unavailable", error))?
	}
	pub(super) async fn start(
		path: &Path,
		data_dir: PathBuf,
		commander: CommanderId,
		collector: &str,
		shutdown: watch::Receiver<bool>,
	) -> Result<(Arc<Self>, Hub)> {
		let CommanderDatabase {
			authority,
			writer,
			reader,
			interest,
		} = CommanderDatabase::open(path).await?;
		let generation_id = authority.generation_id;
		let mut db = writer.acquire().await?;
		let status = verify_commander_service(&mut db, CommanderCapability::Ingest).await?;
		ensure!(
			status["commander_id"] == commander.as_str(),
			"configured HTTP commander differs from immutable SQL profile"
		);
		let bounds: CheckpointBounds = serde_json::from_value(status["checkpoint_bounds"].clone())?;
		bounds.validate()?;
		let profile = CommanderDatabase::ingest_profile(&mut db).await?;
		ensure!(
			profile["collector_id"] == collector,
			"configured collector differs from SQL profile"
		);
		let stream = profile["stream_id"]
			.as_str()
			.context("immutable stream missing")?
			.to_owned();
		drop(db);
		let (jobs, receiver) = mpsc::channel(2);
		let (started, ready) = oneshot::channel();
		let available = Arc::new(AtomicBool::new(false));
		let journal_indexes = Arc::new(std::sync::Mutex::new(
			crate::journal_indexes::Indexes::default(),
		));
		let worker_indexes = journal_indexes.clone();
		let flag = available.clone();
		let handle = tokio::runtime::Handle::current();
		tokio::task::spawn_blocking(move || {
			handle.block_on(worker(
				writer,
				data_dir,
				authority,
				receiver,
				shutdown,
				WorkerViews {
					available: flag,
					journal_indexes: worker_indexes,
				},
				started,
			));
		});
		let hub = tokio::time::timeout(Duration::from_secs(10), ready)
			.await
			.context("SQL commander writer startup timed out")??
			.context("SQL commander writer startup refused")?;
		Ok((
			Arc::new(Self {
				generation_id,
				journal_indexes,
				jobs,
				reader,
				interest,
				bounds,
				commander,
				stream,
				available,
				reader_slots: Arc::new(tokio::sync::Semaphore::new(2)),
				interest_slots: Arc::new(tokio::sync::Semaphore::new(1)),
			}),
			hub,
		))
	}
	pub(super) async fn ingest(
		&self,
		batch: JournalBatch,
		permit: Arc<crate::work::UploadPermit>,
	) -> std::result::Result<BatchReceipt, Failure> {
		if batch.stream_id != self.stream {
			return Err(fail(FailureKind::Conflict, "stream_conflict"));
		}
		let (reply, result) = oneshot::channel();
		self.jobs
			.try_send(Job {
				batch,
				permit,
				reply,
			})
			.map_err(|error| not_queued(&error))?;
		// Dropping this receiver never cancels the queued persistence job or
		// releases its upload permit. It finishes/reconciles before new work.
		result
			.await
			.map_err(|error| unavailable("commander_writer_unavailable", error))?
			.map_err(|error| unavailable("commander_receipt_unavailable", error))
	}
	pub(super) async fn context(self: &Arc<Self>) -> std::result::Result<RuntimeContext, Failure> {
		let permit = self
			.reader_slots
			.clone()
			.try_acquire_owned()
			.map_err(|_busy| fail(FailureKind::Unavailable, "commander_reader_busy"))?;
		let backend = self.clone();
		let work = tokio::spawn(async move {
			let _permit = permit;
			backend.context_query().await
		});
		tokio::time::timeout(Duration::from_secs(2), work)
			.await
			.map_err(|_elapsed| fail(FailureKind::Unavailable, "commander_reader_timeout"))?
			.map_err(|error| unavailable("commander_reader_unavailable", error))?
	}
	async fn context_query(&self) -> std::result::Result<RuntimeContext, Failure> {
		let mut db = self
			.reader
			.acquire()
			.await
			.map_err(|error| unavailable("commander_reader_busy", error))?;
		read_runtime_context(&mut db, &self.bounds)
			.await
			.map_err(|error| unavailable("commander_checkpoint_unavailable", error))?
			.ok_or_else(|| fail(FailureKind::Unavailable, "commander_checkpoint_missing"))
	}
	pub(super) async fn interest(self: &Arc<Self>) -> std::result::Result<CoarseInterest, Failure> {
		let permit = self
			.interest_slots
			.clone()
			.try_acquire_owned()
			.map_err(|_busy| fail(FailureKind::Unavailable, "commander_interest_busy"))?;
		let backend = self.clone();
		let work = tokio::spawn(async move {
			let _permit = permit;
			backend.interest_query().await
		});
		tokio::time::timeout(Duration::from_secs(2), work)
			.await
			.map_err(|_elapsed| fail(FailureKind::Unavailable, "commander_interest_timeout"))?
			.map_err(|error| unavailable("commander_interest_unavailable", error))?
	}
	async fn interest_query(&self) -> std::result::Result<CoarseInterest, Failure> {
		let mut db = self
			.interest
			.acquire()
			.await
			.map_err(|error| unavailable("commander_interest_busy", error))?;
		let row = CommanderDatabase::interest(&mut db)
			.await
			.map_err(|error| unavailable("commander_interest_unavailable", error))?;
		interest_from_row(row, &self.commander)
	}
	pub(super) fn ready(&self) -> bool {
		self.available.load(Ordering::Acquire)
	}
}
struct Availability(Arc<AtomicBool>);
impl Drop for Availability {
	fn drop(&mut self) {
		self.0.store(false, Ordering::Release);
	}
}
struct WorkerViews {
	available: Arc<AtomicBool>,
	journal_indexes: Arc<std::sync::Mutex<crate::journal_indexes::Indexes>>,
}
/// The writer runs every second, so it prints only a change.
fn log_writer(log: &CauseLog, result: &Result<bool>) {
	match result {
		Ok(_) => {
			if log.succeeded() {
				eprintln!("commander_writer unavailable=false");
			}
		}
		Err(error) => {
			if let Some(cause) = log.failed(error) {
				eprintln!(
					"commander_writer unavailable=true; retained input/intent requires recovery: {cause}"
				);
			}
		}
	}
}
fn not_queued<T>(error: &mpsc::error::TrySendError<T>) -> Failure {
	match error {
		mpsc::error::TrySendError::Full(_) => fail(FailureKind::Busy, "commander_writer_busy"),
		// The writer has stopped, so a retry can't succeed.
		mpsc::error::TrySendError::Closed(_) => {
			fail(FailureKind::Unavailable, "commander_writer_unavailable")
		}
	}
}
async fn worker(
	pool: ScopedPool,
	path: PathBuf,
	authority: ApiAuthority,
	mut jobs: mpsc::Receiver<Job>,
	mut shutdown: watch::Receiver<bool>,
	views: WorkerViews,
	started: oneshot::Sender<Result<Hub>>,
) {
	let WorkerViews {
		available,
		journal_indexes,
	} = views;
	let _guard = Availability(available.clone());
	let initialize = async {
		let mut db = pool.acquire().await?;
		let archive = OnlineArchive::open(&mut db, &path, &authority).await?;
		archive.recover(&mut db).await?;
		let cutoff = receipt_status(&mut db).await?.highest_sequence;
		let hub = Hub::new(cutoff);
		let context = read_runtime_context(&mut db, &archive.profile().checkpoint)
			.await?
			.context("active checkpoint missing")?;
		reconcile_journal_indexes(
			&archive,
			&mut db,
			&journal_indexes,
			context.projection.processed_through,
		)
		.await?;
		snapshot(&hub, &context.projection, context.transport_gap);
		let state = (context.projection.processed_through, context.transport_gap);
		Ok::<_, anyhow::Error>((archive, hub, cutoff, state))
	}
	.await;
	let (archive, hub, cutoff, mut snapshot_state) = match initialize {
		Ok(value) => value,
		Err(error) => {
			let _ = started.send(Err(error));
			return;
		}
	};
	available.store(true, Ordering::Release);
	let _ = started.send(Ok(hub.clone()));
	let mut delay = Duration::ZERO;
	let log = CauseLog::default();
	loop {
		if *shutdown.borrow() {
			break;
		}
		let job = tokio::select! {biased;changed=shutdown.changed()=>{if changed.is_err()||*shutdown.borrow(){break}continue},job=jobs.recv()=>{let Some(job)=job else{break};Some(job)},()=tokio::time::sleep(delay)=>None};
		let result = async {
			let mut db = pool.acquire().await?;
			archive.recover(&mut db).await?;
			if let Some(job) = job {
				let response = receive(&archive, &mut db, job.batch).await;
				let success = response.is_ok();
				let _ = job.reply.send(response);
				drop(job.permit);
				ensure!(
					success,
					"receipt refused; retained uncertainty will reconcile"
				);
			}
			let tick = archive.tick_with_records(&mut db).await?;
			publish(&hub, cutoff, tick);
			let context = read_runtime_context(&mut db, &archive.profile().checkpoint)
				.await?
				.context("active checkpoint missing")?;
			reconcile_journal_indexes(
				&archive,
				&mut db,
				&journal_indexes,
				context.projection.processed_through,
			)
			.await?;
			let state = (context.projection.processed_through, context.transport_gap);
			if state != snapshot_state {
				snapshot(&hub, &context.projection, context.transport_gap);
				snapshot_state = state;
			}
			Ok::<_, anyhow::Error>(context.projection.processed_through < context.received_through)
		}
		.await;
		available.store(result.is_ok(), Ordering::Release);
		log_writer(&log, &result);
		delay = if matches!(result, Ok(true)) {
			Duration::from_millis(1)
		} else {
			Duration::from_secs(1)
		};
		if result.is_err() {
			hub.snapshot(StateSnapshot {
				topic: "exploration".into(),
				sequence: snapshot_state.0,
				system_address: None,
				payload: json!({"opportunities":[],"truncated":false,"incomplete":true}),
			});
			snapshot_state.1 = true;
		}
	}
}
async fn receive(
	archive: &OnlineArchive,
	db: &mut Connection,
	batch: JournalBatch,
) -> Result<BatchReceipt> {
	ensure!(
		batch.stream_id == archive.profile().stream_id,
		"stream_conflict"
	);
	let mut receipt = BatchReceipt {
		schema_version: SCHEMA_VERSION,
		batch_id: batch.batch_id,
		accepted: vec![],
		duplicates: vec![],
		rejected: vec![],
		received_through: 0,
		processed_through: 0,
	};
	let valid = batch
		.records
		.iter()
		.filter(|r| Store::validate_record(r).is_none())
		.collect::<Vec<_>>();
	let prior = if valid.is_empty() {
		vec![]
	} else {
		lookup_receipts(db, &valid.iter().map(|r| r.sequence).collect::<Vec<_>>()).await?
	};
	let prior = prior
		.into_iter()
		.map(|r| Ok((r.sequence.parse::<u64>()?, r)))
		.collect::<Result<HashMap<_, _>>>()?;
	let events: Value = if valid.is_empty() {
		json!({})
	} else {
		let ids: Vec<_> = valid.iter().map(|r| &r.event_id).collect();
		CommanderDatabase::event_sequences(db, &ids).await?
	};
	let through = receipt_status(db).await?.receipt_through;
	let mut pending: Vec<StoredRecord> = vec![];
	let mut sequences = HashMap::<u64, usize>::new();
	let mut event_ids = HashMap::new();
	let received = now();
	for record in batch.records {
		let reason = if let Some(reason) = Store::validate_record(&record) {
			Some(reason)
		} else if let Some(old) = prior.get(&record.sequence) {
			if old.event_id == record.event_id {
				let stored = StoredRecord {
					record: record.clone(),
					received_at_unix: old.received_at_unix.parse()?,
				};
				if serde_json::to_value(record_metadata(&stored, old.record_index)?)?
					== serde_json::to_value(old)?
				{
					receipt.duplicates.push(record.event_id);
					continue;
				}
				Some("sequence_content_conflict")
			} else {
				Some("sequence_conflict")
			}
		} else if let Some(index) = sequences.get(&record.sequence) {
			if pending[*index].record == record {
				receipt.duplicates.push(record.event_id);
				continue;
			}
			Some("sequence_conflict")
		} else if events.get(&record.event_id).is_some() || event_ids.contains_key(&record.event_id)
		{
			Some("event_sequence_conflict")
		} else if record.sequence > through.saturating_add(100_000) {
			Some("sequence_gap_too_large")
		} else {
			None
		};
		if let Some(reason) = reason {
			receipt.rejected.push(RecordRejection {
				event_id: record.event_id,
				reason: reason.into(),
			});
			continue;
		}
		sequences.insert(record.sequence, pending.len());
		event_ids.insert(record.event_id.clone(), record.sequence);
		receipt.accepted.push(record.event_id.clone());
		pending.push(StoredRecord {
			record,
			received_at_unix: received,
		});
	}
	if !pending.is_empty() {
		archive.append(db, &pending).await?;
	}
	let status = receipt_status(db).await?;
	receipt.received_through = status.receipt_through;
	receipt.processed_through = status.processed_through;
	Ok(receipt)
}
async fn reconcile_journal_indexes(
	archive: &OnlineArchive,
	db: &mut Connection,
	cache: &std::sync::Mutex<crate::journal_indexes::Indexes>,
	target: u64,
) -> Result<()> {
	loop {
		let after = cache
			.lock()
			.map_err(|_poisoned| anyhow::anyhow!("journal index unavailable"))?
			.through();
		ensure!(
			after <= target,
			"journal index scope changed; rebuild required"
		);
		if after == target {
			return Ok(());
		}
		let (processed, records) = archive.read_processed_records(db, after).await?;
		ensure!(
			processed == target,
			"journal checkpoint changed during rebuild"
		);
		let mut index = cache
			.lock()
			.map_err(|_poisoned| anyhow::anyhow!("journal index unavailable"))?;
		for stored in records {
			let parsed = serde_json::from_str(&stored.record.raw_line).ok();
			index.apply(parsed.as_ref(), &stored)?;
		}
	}
}

fn snapshot(hub: &Hub, projection: &Projection, incomplete: bool) {
	hub.snapshot(crate::event_presentation::snapshot(
		projection,
		Some(incomplete),
	));
}
fn publish(hub: &Hub, cutoff: u64, tick: TickOutput) {
	let mut projection = tick.before;
	for stored in tick.records {
		let value = serde_json::from_str::<Value>(&stored.record.raw_line).ok();
		projection.advance(value.as_ref(), &stored);
		let Some(value) = value else {
			continue;
		};
		let Some(kind) = value.get("event").and_then(Value::as_str) else {
			continue;
		};
		if stored.record.sequence <= cutoff || !valid_event_type(kind) {
			continue;
		}
		hub.publish_record(crate::event_presentation::events(
			&projection,
			&stored,
			&value,
			kind,
		));
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_stopped_writer_is_unavailable_and_not_busy() {
		let (jobs, queue) = mpsc::channel(1);
		jobs.try_send(()).unwrap();
		let full = not_queued(&jobs.try_send(()).unwrap_err());
		assert!(matches!(full.kind, FailureKind::Busy));
		assert_eq!(full.code, "commander_writer_busy");
		drop(queue);
		let stopped = not_queued(&jobs.try_send(()).unwrap_err());
		assert!(matches!(stopped.kind, FailureKind::Unavailable));
		assert_eq!(stopped.code, "commander_writer_unavailable");
	}
}
