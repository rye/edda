//! Optional bounded SQL metadata authority. No migration, role creation, network
//! collector/controller work or raw-content SQL storage occurs in handlers.
use super::{Store, now, valid_event_type};
use crate::database::{CommanderDatabase, Connection, FenceRow, InterestRow, ScopedPool};
use crate::failure::{Failure, FailureKind, fail, unavailable};
use crate::interest_view::InterestProjection;
use crate::read_models::Position;
use anyhow::{Context, Result, ensure};
use edd_commander_state::{Journal, Reading};
use edd_journal_archive::StoredRecord;

use edd_commander::{
	ApiAuthority, OnlineArchive, RuntimeContext, lookup_receipts, read_runtime_context,
	receipt_status, record_metadata,
};
use edd_commander_state::CheckpointBounds;
use edd_controller::{AdmissionError, Controller, Mailbox, Reply};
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
use tokio::sync::{oneshot, watch};
struct Job {
	batch: JournalBatch,
	permit: Arc<crate::work::UploadPermit>,
	reply: Reply<Result<BatchReceipt>>,
}
type SharedJournal = Arc<std::sync::Mutex<Journal>>;
pub(super) struct Backend {
	pub(super) generation_id: uuid::Uuid,
	/// Every committed record, read by this process.
	pub(super) journal: SharedJournal,
	jobs: Controller<Job>,
	reader: ScopedPool,
	interest: ScopedPool,
	bounds: CheckpointBounds,
	commander: CommanderId,
	stream: String,
	available: Arc<AtomicBool>,
	reader_slots: Arc<tokio::sync::Semaphore>,
	interest_slots: Arc<tokio::sync::Semaphore>,
}
/// What the database has committed.
pub(super) struct Committed {
	pub generation_id: uuid::Uuid,
	pub position: Position,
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

impl TryFrom<FenceRow> for Committed {
	type Error = anyhow::Error;

	fn try_from(row: FenceRow) -> Result<Self> {
		Ok(Self {
			generation_id: row.generation_id.parse()?,
			position: Position {
				processed_through: row.processed_through.parse()?,
				received_through: row.received_through.parse()?,
				transport_gap: row.transport_gap,
			},
		})
	}
}

impl Backend {
	pub(super) fn stream(&self) -> &str {
		&self.stream
	}

	pub(super) async fn committed(self: &Arc<Self>) -> std::result::Result<Committed, Failure> {
		let permit = Arc::clone(&self.reader_slots)
			.try_acquire_owned()
			.map_err(|_busy| fail(FailureKind::Unavailable, "commander_reader_busy"))?;
		let backend = Arc::clone(self);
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
			Committed::try_from(row)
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
			status.commander_id == commander,
			"the commander's ID in the settings is not the one in the index"
		);
		let bounds = status.checkpoint_bounds;
		bounds.validate()?;
		let profile = CommanderDatabase::ingest_profile(&mut db).await?;
		ensure!(
			profile.collector_id.as_str() == collector,
			"the collector_id in the settings is not the one in the index"
		);
		let stream = profile.stream_id;
		drop(db);
		let (jobs, receiver) = edd_controller::channel(2);
		let (started, ready) = oneshot::channel();
		let available = Arc::new(AtomicBool::new(false));
		let flag = Arc::clone(&available);
		let handle = tokio::runtime::Handle::current();
		tokio::task::spawn_blocking(move || {
			handle.block_on(worker(
				writer, data_dir, authority, receiver, shutdown, flag, started,
			));
		});
		let (hub, journal) = tokio::time::timeout(Duration::from_secs(10), ready)
			.await
			.context("the index of the commander was not ready after 10 seconds")??
			.context("cannot open the index of the commander")?;
		Ok((
			Arc::new(Self {
				generation_id,
				journal,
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
		let result = self
			.jobs
			.try_request(|reply| Job {
				batch,
				permit,
				reply,
			})
			.map_err(not_queued)?;
		// Dropping this receiver never cancels the queued persistence job or
		// releases its upload permit. It finishes/reconciles before new work.
		result
			.receive()
			.await
			.map_err(|error| unavailable("commander_writer_unavailable", error))?
			.map_err(|error| unavailable("commander_receipt_unavailable", error))
	}
	pub(super) async fn context(self: &Arc<Self>) -> std::result::Result<RuntimeContext, Failure> {
		let permit = Arc::clone(&self.reader_slots)
			.try_acquire_owned()
			.map_err(|_busy| fail(FailureKind::Unavailable, "commander_reader_busy"))?;
		let backend = Arc::clone(self);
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
		let permit = Arc::clone(&self.interest_slots)
			.try_acquire_owned()
			.map_err(|_busy| fail(FailureKind::Unavailable, "commander_interest_busy"))?;
		let backend = Arc::clone(self);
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
/// The writer runs every second, so it prints only a change.
fn log_writer(log: &CauseLog, commander: &CommanderId, result: &Result<bool>) {
	let commander = commander.as_str();
	match result {
		Ok(_) => {
			if log.succeeded() {
				eprintln!("The journal of commander {commander} is saved and processed again");
			}
		}
		Err(error) => {
			if let Some(cause) = log.failed(error) {
				eprintln!(
					"warning: the journal of commander {commander} can't be saved or processed. The API keeps what it has already taken, and tries again every second: {cause}"
				);
			}
		}
	}
}
fn not_queued(error: AdmissionError) -> Failure {
	match error {
		AdmissionError::Full => fail(FailureKind::Busy, "commander_writer_busy"),
		// The writer has stopped, so a retry can't succeed.
		AdmissionError::Closed => fail(FailureKind::Unavailable, "commander_writer_unavailable"),
	}
}
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
async fn worker(
	pool: ScopedPool,
	path: PathBuf,
	authority: ApiAuthority,
	mut jobs: Mailbox<Job>,
	mut shutdown: watch::Receiver<bool>,
	available: Arc<AtomicBool>,
	started: oneshot::Sender<Result<(Hub, SharedJournal)>>,
) {
	let _guard = Availability(Arc::clone(&available));
	let initialize = async {
		let mut db = pool.acquire().await?;
		let archive = OnlineArchive::open(&mut db, &path, &authority).await?;
		archive.recover(&mut db).await?;
		let cutoff = receipt_status(&mut db).await?.highest_sequence;
		let context = read_runtime_context(&mut db, &archive.profile().checkpoint)
			.await?
			.context("active checkpoint missing")?;
		let processed = context.checkpoint.processed_through();
		let journal = Journal::new(context.checkpoint.parser_version());
		let feed = Feed {
			hub: Hub::new(cutoff),
			journal: Arc::new(std::sync::Mutex::new(journal)),
			cutoff,
		};
		feed.catch_up(&archive, &mut db, processed).await?;
		feed.snapshot(context.transport_gap)?;
		let state = (processed, context.transport_gap);
		Ok::<_, anyhow::Error>((archive, feed, state))
	}
	.await;
	let (archive, feed, mut snapshot_state) = match initialize {
		Ok(value) => value,
		Err(error) => {
			let _ = started.send(Err(error));
			return;
		}
	};
	available.store(true, Ordering::Release);
	let _ = started.send(Ok((feed.hub.clone(), Arc::clone(&feed.journal))));
	let mut delay = Duration::ZERO;
	let log = CauseLog::default();
	loop {
		if *shutdown.borrow() {
			break;
		}
		let job = tokio::select! {
			biased;
			changed = shutdown.changed() => {
				if changed.is_err() || *shutdown.borrow() {
					break;
				}
				continue;
			}
			job = jobs.recv() => {
				let Some(job) = job else { break };
				Some(job)
			}
			() = tokio::time::sleep(delay) => None,
		};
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
			// An earlier step can have been committed even though it reported an
			// error. Read its records before the ones of this step.
			let before = tick
				.records
				.first()
				.map_or(tick.processed_through, |first| first.record.sequence - 1);
			feed.catch_up(&archive, &mut db, before).await?;
			feed.read(&tick.records)?;
			let committed = Committed::try_from(CommanderDatabase::fence(&mut db).await?)?;
			let Position {
				processed_through,
				received_through,
				transport_gap,
			} = committed.position;
			ensure!(
				processed_through == tick.processed_through,
				"journal checkpoint changed while its records were read"
			);
			let state = (processed_through, transport_gap);
			if state != snapshot_state {
				feed.snapshot(transport_gap)?;
				snapshot_state = state;
			}
			Ok::<_, anyhow::Error>(processed_through < received_through)
		}
		.await;
		available.store(result.is_ok(), Ordering::Release);
		log_writer(&log, &archive.profile().commander_id, &result);
		delay = if matches!(result, Ok(true)) {
			Duration::from_millis(1)
		} else {
			Duration::from_secs(1)
		};
		if result.is_err() {
			feed.hub.snapshot(StateSnapshot {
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
/// Reads committed records into the live journal and publishes what they say.
struct Feed {
	hub: Hub,
	journal: SharedJournal,
	/// The last record received before this process started. Records up to here
	/// are replay, not live events.
	cutoff: u64,
}

impl Feed {
	fn journal(&self) -> Result<std::sync::MutexGuard<'_, Journal>> {
		self.journal.lock().map_err(|_poisoned| {
			anyhow::anyhow!("reading the journal has failed; restart required")
		})
	}

	/// Reads the next records and publishes the live ones. The journal stays
	/// locked, so nobody sees an event before the state that it leads to.
	fn read<'a>(&self, records: impl IntoIterator<Item = &'a StoredRecord>) -> Result<()> {
		let mut journal = self.journal()?;
		for stored in records {
			let Reading {
				event: Some(event), ..
			} = journal.read(stored)?
			else {
				continue;
			};
			let Some(kind) = event.get("event").and_then(Value::as_str) else {
				continue;
			};
			if stored.record.sequence <= self.cutoff || !valid_event_type(kind) {
				continue;
			}
			self.hub.publish_record(crate::event_presentation::events(
				journal.commander().situation(),
				stored,
				&event,
				kind,
			));
		}
		Ok(())
	}

	/// Reads committed records back from the archive, up to a sequence.
	async fn catch_up(
		&self,
		archive: &OnlineArchive,
		db: &mut Connection,
		through: u64,
	) -> Result<()> {
		loop {
			let after = self.journal()?.processed_through();
			ensure!(
				after <= through,
				"journal was read past its checkpoint; rebuild required"
			);
			if after == through {
				return Ok(());
			}
			let (processed, records) = archive.read_processed_records(db, after).await?;
			ensure!(
				processed >= through,
				"journal checkpoint changed during rebuild"
			);
			self.read(
				records
					.iter()
					.take_while(|stored| stored.record.sequence <= through),
			)?;
		}
	}

	fn snapshot(&self, incomplete: bool) -> Result<()> {
		let snapshot = crate::event_presentation::snapshot(&*self.journal()?, Some(incomplete));
		self.hub.snapshot(snapshot);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_stopped_writer_is_unavailable_and_not_busy() {
		let (jobs, queue) = edd_controller::channel(1);
		jobs.try_send(()).unwrap();
		let full = not_queued(jobs.try_send(()).unwrap_err());
		assert!(matches!(full.kind, FailureKind::Busy));
		assert_eq!(full.code, "commander_writer_busy");
		drop(queue);
		let stopped = not_queued(jobs.try_send(()).unwrap_err());
		assert!(matches!(stopped.kind, FailureKind::Unavailable));
		assert_eq!(stopped.code, "commander_writer_unavailable");
	}

	#[tokio::test]
	async fn queued_job_owns_upload_permit_after_caller_leaves() {
		let slots = Arc::new(tokio::sync::Semaphore::new(1));
		let permit = Arc::new(crate::work::UploadPermit {
			_permit: Arc::clone(&slots).try_acquire_owned().unwrap(),
		});
		let (jobs, mut queue) = edd_controller::channel(2);
		let response = jobs
			.try_request(|reply| Job {
				batch: JournalBatch {
					schema_version: SCHEMA_VERSION,
					collector_id: "fixture".into(),
					stream_id: "fixture".into(),
					batch_id: "fixture".into(),
					records: vec![],
				},
				permit,
				reply,
			})
			.unwrap();
		drop(response);
		assert_eq!(slots.available_permits(), 0);
		let job = queue.recv().await.unwrap();
		assert_eq!(job.batch.stream_id, "fixture");
		// A real worker persists/reconciles the batch before sending a reply;
		// even an undeliverable reply leaves its owned permit with the job.
		assert!(
			job.reply
				.send(Err(anyhow::anyhow!("synthetic reply")))
				.is_err()
		);
		assert_eq!(slots.available_permits(), 0);
		drop(job.permit);
		assert_eq!(slots.available_permits(), 1);
	}

	fn stored(sequence: u64, event: &Value) -> StoredRecord {
		serde_json::from_value(json!({"record":{
			"sequence":sequence, "file_id":"synthetic", "byte_offset":sequence * 100,
			"raw_line":format!("{event}\n"), "event_id":format!("event-{sequence}")},
			"received_at_unix":100 + sequence}))
		.unwrap()
	}

	#[tokio::test]
	async fn only_records_after_startup_are_live_and_the_snapshot_reports_footfalls() {
		let feed = Feed {
			hub: Hub::new(1),
			journal: Arc::new(std::sync::Mutex::new(Journal::new(1))),
			cutoff: 1,
		};
		let jump = json!({"event":"FSDJump","timestamp":"2026-01-01T00:00:00Z",
			"StarSystem":"Synthetic","SystemAddress":2,"StarPos":[0,0,0],"Population":0});
		let scan = json!({"event":"Scan","timestamp":"2026-01-01T00:01:00Z","SystemAddress":2,
			"BodyID":5,"BodyName":"Synthetic 5","Landable":true,"WasFootfalled":false});
		feed.read(&[stored(1, &jump), stored(2, &scan)]).unwrap();
		feed.snapshot(false).unwrap();

		let recent = feed.hub.recent_page(None, &[], 10).unwrap();
		let recent = serde_json::to_value(recent).unwrap();
		assert_eq!(recent["frames"].as_array().unwrap().len(), 1, "{recent}");
		assert_eq!(recent["frames"][0]["event"]["kind"], "Scan");

		let mut subscription = feed.hub.subscribe(vec![], 1).unwrap();
		subscription.recv().await.unwrap();
		let snapshot = serde_json::to_value(subscription.recv().await.unwrap()).unwrap();
		let footfall = &snapshot["snapshot"]["payload"]["footfall"];
		assert_eq!(footfall["uninhabited"], true, "{snapshot}");
		assert_eq!(footfall["candidates"][0]["body_id"], 5);
	}
}
