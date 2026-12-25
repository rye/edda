//! Optional bounded SQL metadata authority. No migration, role creation, network
//! collector/controller work or raw-content SQL storage occurs in handlers.
use super::{Store, now, valid_event_type};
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
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{
	PgConnection, PgPool, Row,
	postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{
	collections::HashMap,
	fs::{self, OpenOptions},
	io::Read,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
	username: String,
	password_file: Option<PathBuf>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
	version: u32,
	authority: ApiAuthority,
	socket_dir: PathBuf,
	port: u16,
	database: String,
	writer: Login,
	reader: Login,
	interest: Login,
}
fn private_file(path: &Path, max: u64) -> Result<Vec<u8>> {
	let metadata = fs::symlink_metadata(path)?;
	ensure!(
		metadata.file_type().is_file() && metadata.len() <= max,
		"SQL configuration/credential must be a bounded regular private file"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::{MetadataExt, PermissionsExt};
		ensure!(
			metadata.nlink() == 1 && metadata.permissions().mode().trailing_zeros() >= 6,
			"SQL configuration/credential must be private and not hard-linked"
		);
	}
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW);
	}
	let file = options.open(path)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let opened = file.metadata()?;
		ensure!(
			opened.ino() == metadata.ino() && opened.dev() == metadata.dev() && opened.nlink() == 1,
			"SQL private file changed during open"
		);
	}
	let mut bytes = Vec::new();
	file.take(max + 1).read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() as u64 <= max && bytes.len() as u64 == metadata.len(),
		"SQL private file changed during bounded read"
	);
	Ok(bytes)
}
impl Config {
	fn options(&self, login: &Login) -> Result<PgConnectOptions> {
		let options = PgConnectOptions::new_without_pgpass();
		ensure!(
			options.get_options().is_none_or(|v| v.trim().is_empty()),
			"SQL API refuses ambient PGOPTIONS"
		);
		ensure!(
			self.version == 1
				&& self.authority.version == 1
				&& self.port > 0
				&& self.socket_dir.is_absolute()
				&& fs::symlink_metadata(&self.socket_dir)?.file_type().is_dir(),
			"SQL API requires explicit supported private Unix-socket configuration"
		);
		ensure!(
			!self.database.is_empty()
				&& self.database.len() <= 63
				&& (login.username.starts_with("edda_") || login.username.starts_with("edd_"))
				&& login.username.len() <= 63
				&& login
					.username
					.bytes()
					.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
			"SQL database/login configuration is invalid"
		);
		let password = match &login.password_file {
			None => String::new(),
			Some(path) => {
				let raw = String::from_utf8(private_file(path, 4096)?)?;
				raw.trim_end_matches(['\r', '\n']).to_owned()
			}
		};
		let socket = fs::canonicalize(&self.socket_dir)?;
		Ok(options
			.host(socket.to_str().context("SQL socket path must be UTF8")?)
			.socket(&socket)
			.port(self.port)
			.database(&self.database)
			.username(&login.username)
			.password(&password)
			.ssl_mode(PgSslMode::Disable)
			.application_name("edd-private-commander-api")
			.options([
				("search_path", "pg_catalog,public"),
				("statement_timeout", "5000"),
				("lock_timeout", "500"),
				("idle_in_transaction_session_timeout", "5000"),
			]))
	}
}
async fn audit(
	db: &mut PgConnection,
	cap: CommanderCapability,
	expected: &ApiAuthority,
) -> Result<()> {
	let status = verify_commander_service(db, cap)
		.await
		.context("commander SQL role/profile audit refused")?;
	ensure!(
		status["profile_id"] == expected.profile_id.to_string()
			&& status["active_generation"] == expected.generation_id.to_string(),
		"commander SQL authority/profile differs"
	);
	Ok(())
}
async fn pool(
	options: PgConnectOptions,
	cap: CommanderCapability,
	maximum: u32,
	authority: &ApiAuthority,
) -> Result<PgPool> {
	let expected = authority.clone();
	let log = Arc::new(CauseLog::default());
	Ok(PgPoolOptions::new()
		.max_connections(maximum)
		.min_connections(0)
		.acquire_timeout(Duration::from_millis(750))
		.max_lifetime(Some(Duration::from_secs(300)))
		.idle_timeout(Some(Duration::from_secs(30)))
		.after_connect(move |db, _| {
			let expected = expected.clone();
			let log = log.clone();
			Box::pin(async move {
				// The pool keeps this error to itself and tries again until its
				// timeout, so a refusal would look like a busy pool.
				if let Err(error) = audit(db, cap, &expected).await {
					if let Some(cause) = log.failed(&error) {
						eprintln!("commander SQL {cap:?} connection refused: {cause}");
					}
					return Err(sqlx::Error::Protocol(
						"commander SQL connection refused".into(),
					));
				}
				log.succeeded();
				Ok(())
			})
		})
		.connect_with(options)
		.await?)
}
struct Job {
	batch: JournalBatch,
	permit: Arc<crate::work::UploadPermit>,
	reply: oneshot::Sender<Result<BatchReceipt>>,
}
pub(super) struct Backend {
	pub(super) generation_id: uuid::Uuid,
	pub(super) journal_indexes: Arc<std::sync::Mutex<crate::journal_indexes::Indexes>>,
	jobs: mpsc::Sender<Job>,
	reader: PgPool,
	interest: PgPool,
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

pub(super) struct InterestRow {
	pub(super) commander_id: String,
	pub(super) source_generation: String,
	pub(super) source_revision: String,
	pub(super) confirmed_position: Option<Vec<f64>>,
	pub(super) observed_at: Option<String>,
	pub(super) received_at_unix: Option<String>,
	pub(super) transport_gap: bool,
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
						.map_err(|_| anyhow::anyhow!("interest position shape differs"))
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

impl Backend {
	pub(super) async fn journal_index_fence(
		self: &Arc<Self>,
	) -> std::result::Result<JournalIndexFence, Failure> {
		let permit = self
			.reader_slots
			.clone()
			.try_acquire_owned()
			.map_err(|_| fail(FailureKind::Unavailable, "commander_reader_busy"))?;
		let backend = self.clone();
		let work = tokio::spawn(async move {
			let _permit = permit;
			let mut db = backend
				.reader
				.acquire()
				.await
				.map_err(|error| unavailable("commander_reader_busy", error))?;
			// Small indexed metadata only: no checkpoint blob or raw history per lookup.
			let row=sqlx::query("SELECT generation_id::pg_catalog.text,processed_through::pg_catalog.text,received_through::pg_catalog.text,transport_gap FROM edda_commander.active_context").fetch_one(&mut *db).await.map_err(|error| unavailable("journal_index_fence_unavailable", error))?;
			let decode = || -> anyhow::Result<JournalIndexFence> {
				Ok(JournalIndexFence {
					generation_id: row.try_get::<String, _>("generation_id")?.parse()?,
					processed_through: row.try_get::<String, _>("processed_through")?.parse()?,
					received_through: row.try_get::<String, _>("received_through")?.parse()?,
					transport_gap: row.try_get("transport_gap")?,
				})
			};
			decode().map_err(|error| unavailable("journal_index_fence_invalid", error))
		});
		tokio::time::timeout(Duration::from_secs(2), work)
			.await
			.map_err(|_| fail(FailureKind::Unavailable, "journal_index_fence_timeout"))?
			.map_err(|_| fail(FailureKind::Unavailable, "journal_index_fence_unavailable"))?
	}
	pub(super) async fn start(
		path: &Path,
		data_dir: PathBuf,
		commander: CommanderId,
		collector: &str,
		shutdown: watch::Receiver<bool>,
	) -> Result<(Arc<Self>, Hub)> {
		let config: Config = serde_json::from_slice(&private_file(path, 16384)?)?;
		let generation_id = config.authority.generation_id;
		ensure!(
			config.writer.username != config.reader.username
				&& config.writer.username != config.interest.username
				&& config.reader.username != config.interest.username,
			"SQL API requires three distinct scoped logins"
		);
		let writer = pool(
			config.options(&config.writer)?,
			CommanderCapability::Ingest,
			1,
			&config.authority,
		)
		.await?;
		let reader = pool(
			config.options(&config.reader)?,
			CommanderCapability::Reader,
			2,
			&config.authority,
		)
		.await?;
		let interest = pool(
			config.options(&config.interest)?,
			CommanderCapability::Interest,
			1,
			&config.authority,
		)
		.await?;
		let mut db = writer.acquire().await?;
		let status = verify_commander_service(&mut db, CommanderCapability::Ingest).await?;
		ensure!(
			status["commander_id"] == commander.as_str(),
			"configured HTTP commander differs from immutable SQL profile"
		);
		let bounds: CheckpointBounds = serde_json::from_value(status["checkpoint_bounds"].clone())?;
		bounds.validate()?;
		let profile: Value = sqlx::query_scalar("SELECT edda_commander.ingest_profile()")
			.fetch_one(&mut *db)
			.await?;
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
				config.authority,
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
			.map_err(|_| fail(FailureKind::Busy, "commander_writer_busy"))?;
		// Dropping this receiver never cancels the queued persistence job or
		// releases its upload permit. It finishes/reconciles before new work.
		result
			.await
			.map_err(|_| fail(FailureKind::Unavailable, "commander_writer_unavailable"))?
			.map_err(|error| unavailable("commander_receipt_unavailable", error))
	}
	pub(super) async fn context(self: &Arc<Self>) -> std::result::Result<RuntimeContext, Failure> {
		let permit = self
			.reader_slots
			.clone()
			.try_acquire_owned()
			.map_err(|_| fail(FailureKind::Unavailable, "commander_reader_busy"))?;
		let backend = self.clone();
		let work = tokio::spawn(async move {
			let _permit = permit;
			backend.context_query().await
		});
		tokio::time::timeout(Duration::from_secs(2), work)
			.await
			.map_err(|_| fail(FailureKind::Unavailable, "commander_reader_timeout"))?
			.map_err(|_| fail(FailureKind::Unavailable, "commander_reader_unavailable"))?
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
			.map_err(|_| fail(FailureKind::Unavailable, "commander_interest_busy"))?;
		let backend = self.clone();
		let work = tokio::spawn(async move {
			let _permit = permit;
			backend.interest_query().await
		});
		tokio::time::timeout(Duration::from_secs(2), work)
			.await
			.map_err(|_| fail(FailureKind::Unavailable, "commander_interest_timeout"))?
			.map_err(|_| fail(FailureKind::Unavailable, "commander_interest_unavailable"))?
	}
	async fn interest_query(&self) -> std::result::Result<CoarseInterest, Failure> {
		let mut db = self
			.interest
			.acquire()
			.await
			.map_err(|error| unavailable("commander_interest_busy", error))?;
		let row = sqlx::query(
			"SELECT commander_id,source_generation,source_revision::pg_catalog.text,confirmed_position,observed_at,received_at_unix::pg_catalog.text,transport_gap FROM edda_commander.active_interest",
		)
		.try_map(|row: sqlx::postgres::PgRow| {
			Ok(InterestRow {
				commander_id: row.try_get("commander_id")?,
				source_generation: row.try_get("source_generation")?,
				source_revision: row.try_get("source_revision")?,
				confirmed_position: row.try_get("confirmed_position")?,
				observed_at: row.try_get("observed_at")?,
				received_at_unix: row.try_get("received_at_unix")?,
				transport_gap: row.try_get("transport_gap")?,
			})
		})
		.fetch_optional(&mut *db)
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
async fn worker(
	pool: PgPool,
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
		let cutoff = receipt_status(&mut db).await?["highest_sequence"]
			.as_str()
			.context("receipt watermark missing")?
			.parse::<u64>()?;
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
#[expect(
	clippy::too_many_lines,
	reason = "receipt preparation, commit, and acknowledgement share one ordered SQL protocol"
)]
async fn receive(
	archive: &OnlineArchive,
	db: &mut PgConnection,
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
		sqlx::query_scalar("SELECT edda_commander.lookup_event_sequences($1)")
			.bind(json!(valid.iter().map(|r| &r.event_id).collect::<Vec<_>>()))
			.fetch_one(&mut *db)
			.await?
	};
	let through = receipt_status(db).await?["receipt_through"]
		.as_str()
		.context("receipt extent missing")?
		.parse::<u64>()?;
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
	receipt.received_through = status["receipt_through"]
		.as_str()
		.context("receipt extent missing")?
		.parse()?;
	receipt.processed_through = status["processed_through"]
		.as_str()
		.context("applied receipt cursor missing")?
		.parse()?;
	Ok(receipt)
}
async fn reconcile_journal_indexes(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	cache: &std::sync::Mutex<crate::journal_indexes::Indexes>,
	target: u64,
) -> Result<()> {
	loop {
		let after = cache
			.lock()
			.map_err(|_| anyhow::anyhow!("journal index unavailable"))?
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
			.map_err(|_| anyhow::anyhow!("journal index unavailable"))?;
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
		let Ok(value) = serde_json::from_str::<Value>(&stored.record.raw_line) else {
			projection.malformed_record();
			projection.processed_through = stored.record.sequence;
			continue;
		};
		projection.apply_parsed(&value, &stored);
		projection.processed_through = stored.record.sequence;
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
