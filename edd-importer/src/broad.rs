//! The command `eddington broad-scan`: merges one Spansh file into the material catalog, part by
//! part.
//!
//! It downloads nothing and keeps no copy of the file. The file can have up to 1 GiB on disk
//! and 262,144 systems, so the dump of the whole galaxy is too large. For more than 64 MiB,
//! set `--max-input-bytes`.
mod witness;
use crate::{acquisition, publication::Staging};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edd_cache::FrozenScanSelection;
use edd_domain::SystemObservation;
use edd_ingestion::{
	AcquisitionReservation,
	broad::{self, Limits, Plan, Progress, Run},
};
use edd_sources::{
	AdapterKind, ArtifactContext, SourceDigest, StreamFailure, normalizer_revision,
	stream_spansh_checked,
};
use flate2::read::MultiGzDecoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::{
	fs::{self, File, OpenOptions},
	io::{BufRead, BufReader, Read, Write},
	path::{Path, PathBuf},
	sync::Arc,
};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Parser)]
#[command(about = "Read a whole Spansh file, and merge its systems into the material catalog")]
struct Args {
	/// Database of the catalog.
	#[arg(long, default_value = "edda-dev")]
	database: String,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	/// Read a Spansh file and merge its systems into the catalog, or go on with an earlier
	/// run.
	Run(ScanArgs),
	/// Show how far a run is.
	Status {
		/// ID of the run, as the scan printed it.
		#[arg(long)]
		run_id: Uuid,
	},
	/// Approve a run after the database was restored, so that it can be resumed. This does
	/// not start it.
	ReviewRestored {
		/// ID of the run.
		#[arg(long)]
		run_id: Uuid,
		/// The number `fence` that `status` shows for the run. If the run has changed since,
		/// nothing happens.
		#[arg(long)]
		expected_fence: i64,
		/// The `plan_sha256` that `status` shows for the run.
		#[arg(long)]
		expected_plan_sha256: String,
	},
}
#[derive(clap::Args)]
struct ScanArgs {
	#[command(flatten)]
	resources: acquisition::ResourceOptions,
	/// Spansh file with systems (JSON, plain or gzip), below the source root of the resource
	/// policy.
	#[arg(long)]
	input: PathBuf,
	/// SHA-256 of the file as it is on disk. The scan fails if the file has another one.
	#[arg(long)]
	artifact_sha256: String,
	/// New directory below the source root for the report. It gets no copy of the file.
	#[arg(long)]
	output_dir: PathBuf,
	/// Go on with this run. The file and all limits have to be the same as before.
	#[arg(long)]
	resume_run: Option<Uuid>,
	/// Let the reservation be extended until this many seconds from the start, up to 86,400.
	/// Without it, the scan has to be done within --resource-seconds.
	#[arg(long, value_parser = clap::value_parser!(u32).range(1..=86400))]
	overall_resource_seconds: Option<u32>,
	/// Fail if the file has more systems than this, at most 262,144.
	#[arg(long, default_value_t = 262144)]
	max_records: u64,
	/// Largest size of the file in bytes, at most 1 GiB.
	#[arg(long, default_value_t = 64*1024*1024)]
	max_input_bytes: u64,
	/// Largest record in bytes when decompressed, at most 16 MiB.
	#[arg(long, default_value_t = 16*1024*1024)]
	max_record_bytes: u64,
	/// Records per transaction, at most 64.
	#[arg(long, default_value_t = 32)]
	chunk_records: u64,
	/// Bytes per transaction, from 1 KiB to 4 MiB.
	#[arg(long, default_value_t = 1024*1024)]
	chunk_bytes: u64,
	/// Add the bodies of at most this many systems, up to 262,144.
	#[arg(long, default_value_t = 4096)]
	max_detail_systems: u64,
	/// Add at most this many bodies, up to 1,000,000.
	#[arg(long, default_value_t = 100000)]
	max_detail_bodies: u64,
	/// Largest size of all added bodies in bytes, at most 64 MiB.
	#[arg(long, default_value_t = 64*1024*1024)]
	max_detail_bytes: u64,
}
impl ScanArgs {
	fn limits(&self) -> Limits {
		Limits {
			max_records: self.max_records,
			max_input_bytes: self.max_input_bytes,
			max_record_bytes: self.max_record_bytes,
			chunk_records: self.chunk_records,
			chunk_bytes: self.chunk_bytes,
			max_detail_systems: self.max_detail_systems,
			max_detail_bodies: self.max_detail_bodies,
			max_detail_bytes: self.max_detail_bytes,
		}
	}
}
struct Record {
	system: SystemObservation,
	ordinal: u64,
	prefix: String,
}
struct CancelOnDrop(Arc<AcquisitionReservation>);
impl Drop for CancelOnDrop {
	fn drop(&mut self) {
		self.0.cancel();
	}
}
async fn maintain(db: &mut PgConnection, guard: &AcquisitionReservation) -> Result<()> {
	if guard.renewal_due()? {
		let renewal = edd_ingestion::renew_acquisition(db, guard).await?;
		if renewal.extended {
			eprintln!(
				"Extended the reservation of disk space (number of extensions: {})",
				renewal.fence
			);
		} else {
			eprintln!(
				"The reservation of disk space already lasts as long as --overall-resource-seconds allows (number of extensions: {})",
				renewal.fence
			);
		}
	}
	guard.check_live()
}
async fn wait_worker<T>(
	db: &mut PgConnection,
	guard: &AcquisitionReservation,
	mut worker: tokio::task::JoinHandle<Result<T>>,
) -> Result<T> {
	loop {
		if let Err(error) = maintain(db, guard).await {
			guard.cancel();
			return Err(error);
		}
		let next = tokio::time::Instant::from_std(guard.next_lease_check()?);
		tokio::select! {
			result = &mut worker => return result?,
			() = tokio::time::sleep_until(next) => {},
		}
	}
}
struct Hasher<'a>(&'a mut Sha256);
impl Write for Hasher<'_> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		self.0.update(buf);
		Ok(buf.len())
	}
	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}
fn produce(
	witness: witness::Witness,
	guard: &Arc<AcquisitionReservation>,
	limits: &Limits,
	artifact: &str,
	sender: &mpsc::Sender<Record>,
) -> Result<bool> {
	let mut verified = witness.reader(Arc::clone(guard));
	let mut buffered = BufReader::with_capacity(65536, &mut verified);
	let gzip = buffered.fill_buf()?.starts_with(&[0x1f, 0x8b]);
	let decoded: Box<dyn Read + '_> = if gzip {
		Box::new(MultiGzDecoder::new(buffered))
	} else {
		Box::new(buffered)
	};
	let mut decoded = BufReader::with_capacity(65536, decoded);
	let mut prefix = Sha256::new();
	let mut ordinal = 0;
	let context = ArtifactContext {
		sha256: Some(artifact.parse()?),
	};
	let result = stream_spansh_checked(
		&mut decoded,
		usize::try_from(limits.max_record_bytes)?,
		&context,
		|system| -> Result<()> {
			guard.check_live()?;
			ordinal += 1;
			ensure!(
				ordinal <= limits.max_records,
				"frozen broad record budget reached before EOF"
			);
			serde_json::to_writer(Hasher(&mut prefix), &system)?;
			prefix.update(b"\n");
			sender
				.blocking_send(Record {
					system,
					ordinal,
					prefix: format!("{:x}", prefix.clone().finalize()),
				})
				.map_err(|_closed| anyhow::anyhow!("broad consumer stopped"))?;
			Ok(())
		},
	);
	drop(decoded);
	match result {
		Ok(_) => {}
		Err(StreamFailure::Source(error)) => return Err(anyhow::Error::new(error)),
		Err(StreamFailure::Consumer { error, .. }) => return Err(error),
	}
	verified.verified_eof()?;
	guard.check_live()?;
	Ok(gzip)
}
struct Limited {
	bytes: Vec<u8>,
	limit: usize,
	exceeded: bool,
}
impl Write for Limited {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		if self.bytes.len() + buf.len() > self.limit {
			self.exceeded = true;
			return Err(std::io::Error::other("bounded record output exceeded"));
		}
		self.bytes.extend_from_slice(buf);
		Ok(buf.len())
	}
	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}
fn line(system: &SystemObservation, limit: usize) -> Result<Option<Vec<u8>>> {
	#[derive(serde::Serialize)]
	struct Encoded<'a> {
		distance_ly: f64,
		system: &'a SystemObservation,
	}
	let mut writer = Limited {
		bytes: vec![],
		limit: limit.saturating_sub(1),
		exceeded: false,
	};
	let result = serde_json::to_writer(
		&mut writer,
		&Encoded {
			distance_ly: 0.0,
			system,
		},
	);
	if writer.exceeded {
		return Ok(None);
	}
	result?;
	writer.bytes.push(b'\n');
	Ok(Some(writer.bytes))
}
#[derive(Default)]
struct Batch {
	identities: Vec<u8>,
	details: Vec<u8>,
	records: u64,
	detail_records: u64,
	detail_bodies: u64,
	progress: Progress,
}
fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
	let mut options = OpenOptions::new();
	options.create_new(true).write(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600);
	}
	let mut file = options.open(path)?;
	file.write_all(bytes)?;
	file.sync_all()?;
	Ok(())
}
fn chunk(
	root: &Path,
	name: &str,
	raw: &[u8],
	records: u64,
	bodies: u64,
	artifact: &str,
	identity: bool,
) -> Result<PathBuf> {
	let directory = root.join(name);
	fs::create_dir(&directory)?;
	write_file(&directory.join("systems.jsonl"), raw)?;
	let manifest = json!({
		"format_version":2,
		"normalizer_revision":normalizer_revision(AdapterKind::SpanshSystemArray),
		"projection_families":[if identity{"system"}else{"body"}],
		"source":"spansh",
		"source_sha256":artifact,
		"output_sha256":format!("{:x}",Sha256::digest(raw)),
		"output_bytes":raw.len(),
		"source_scan_complete":false,
		"systems_selected":records,
		"bodies_selected":bodies,
		"coverage":{"status":"partial"}
	});
	write_file(
		&directory.join("manifest.json"),
		&serde_json::to_vec(&manifest)?,
	)?;
	Ok(directory)
}
async fn flush(
	db: &mut PgConnection,
	run: &mut Run,
	guard: &AcquisitionReservation,
	stage: &Path,
	witness_bytes: u64,
	batch: &mut Batch,
) -> Result<()> {
	if batch.records == 0 {
		return Ok(());
	}
	// Single async owner: renewal and physical observation finish before any
	// chunk entry is created. No renewal can run concurrently with this TX.
	maintain(db, guard).await?;
	guard.check_progress(
		0,
		witness_bytes + batch.identities.len() as u64 + batch.details.len() as u64 + 2_097_152,
	)?;
	let work = Staging::create(stage.join("chunk"))?;
	let identities = chunk(
		&work.path,
		"identities",
		&batch.identities,
		batch.records,
		0,
		&run.artifact_sha256,
		true,
	)?;
	let details = if batch.detail_records == 0 {
		None
	} else {
		Some(chunk(
			&work.path,
			"details",
			&batch.details,
			batch.detail_records,
			batch.detail_bodies,
			&run.artifact_sha256,
			false,
		)?)
	};
	batch.progress.committed_chunks = run.progress.committed_chunks + 1;
	broad::commit_chunk(
		db,
		run,
		guard,
		broad::Chunk {
			identities: &identities,
			details: details.as_deref(),
			progress: &batch.progress,
		},
	)
	.await?;
	drop(work);
	*batch = Batch {
		progress: run.progress.clone(),
		..Default::default()
	};
	Ok(())
}
async fn consume(
	db: &mut PgConnection,
	run: &mut Run,
	guard: &AcquisitionReservation,
	stage: &Path,
	witness_bytes: u64,
	mut receiver: mpsc::Receiver<Record>,
) -> Result<()> {
	let selection: FrozenScanSelection = serde_json::from_value(run.plan.selection.clone())?;
	selection.validate()?;
	let saved = run.progress.clone();
	let limits = run.plan.limits.clone();
	let mut replay_checked = saved.committed_records == 0;
	let mut batch = Batch {
		progress: saved.clone(),
		..Default::default()
	};
	loop {
		maintain(db, guard).await?;
		let next = tokio::time::Instant::from_std(guard.next_lease_check()?);
		let record = tokio::select! {
			record = receiver.recv() => match record {Some(record) => record, None => break},
			() = tokio::time::sleep_until(next) => continue,
		};
		guard.check_live()?;
		if record.ordinal <= saved.committed_records {
			if record.ordinal == saved.committed_records {
				ensure!(
					record.prefix == saved.prefix_sha256,
					"replayed normalized prefix differs from committed progress"
				);
				replay_checked = true;
			}
			continue;
		}
		ensure!(replay_checked, "source did not reproduce saved prefix");
		let mut system = record.system;
		let bodies = system.bodies.take();
		let chunk_bytes = usize::try_from(limits.chunk_bytes)?;
		let identity = line(&system, chunk_bytes)?.context("identity record exceeds bounded chunk");
		let identity = identity?;
		let candidate = selection.admits(&system) && bodies.is_some();
		let body_count = bodies.as_ref().map_or(0, Vec::len) as u64;
		system.bodies = bodies;
		let detail = if candidate && body_count <= 1024 {
			line(&system, chunk_bytes.saturating_sub(identity.len()))?
		} else {
			None
		};
		let detail_bytes = detail.as_ref().map_or(0, Vec::len);
		let bytes = detail_bytes as u64;
		let admitted = detail.filter(|_| {
			batch.progress.admitted_systems < limits.max_detail_systems
				&& batch.progress.admitted_bodies + body_count <= limits.max_detail_bodies
				&& batch.progress.admitted_bytes + bytes <= limits.max_detail_bytes
		});
		let added = identity.len() + admitted.as_ref().map_or(0, Vec::len);
		if batch.records > 0
			&& (batch.records >= limits.chunk_records
				|| batch.identities.len() + batch.details.len() + added > chunk_bytes
				|| (admitted.is_some() && batch.detail_bodies + body_count > 1024))
		{
			flush(db, run, guard, stage, witness_bytes, &mut batch).await?;
		}
		ensure!(
			added <= chunk_bytes,
			"one selected system exceeds combined bounded chunk"
		);
		batch.identities.extend_from_slice(&identity);
		batch.records += 1;
		if let Some(detail) = admitted {
			batch.details.extend_from_slice(&detail);
			batch.detail_records += 1;
			batch.detail_bodies += body_count;
			batch.progress.admitted_systems += 1;
			batch.progress.admitted_bodies += body_count;
			batch.progress.admitted_bytes += bytes;
		} else if candidate {
			batch.progress.deferred_systems += 1;
		}
		batch.progress.committed_records = record.ordinal;
		batch.progress.prefix_sha256 = record.prefix;
	}
	ensure!(
		replay_checked,
		"source ended before its saved committed prefix"
	);
	flush(db, run, guard, stage, witness_bytes, &mut batch).await
}
/// The frozen plan of the run to resume, or a new one.
async fn plan(
	db: &mut PgConnection,
	resume: Option<Uuid>,
	limits: Limits,
	policy_revision: i64,
) -> Result<Plan> {
	if let Some(id) = resume {
		let previous = broad::read(db, id).await?;
		ensure!(
			previous.plan.limits == limits,
			"--resume-run needs the same limits as the run had before"
		);
		return Ok(previous.plan);
	}
	Ok(Plan {
		schema_version: 1,
		selection: serde_json::to_value(edd_cache::freeze_scan_selection(db).await?)?,
		limits,
		resource_policy_revision: policy_revision,
	})
}

struct Scanned {
	source_bytes: u64,
	gzip: bool,
}

/// Reads the whole source, and commits what the plan selects from it.
async fn scan(
	db: &mut PgConnection,
	run: &mut Run,
	guard: &Arc<AcquisitionReservation>,
	stage: &Path,
	input: PathBuf,
	artifact: &str,
) -> Result<Scanned> {
	let limits = run.plan.limits.clone();
	let witness_path = stage.join("byte-witness.bin");
	let worker = tokio::task::spawn_blocking({
		let (path, artifact) = (witness_path.clone(), artifact.to_owned());
		let guard = Arc::clone(guard);
		move || witness::build(&input, &path, &artifact, limits.max_input_bytes, &guard)
	});
	let witness = wait_worker(db, guard, worker).await?;
	let source_bytes = witness.bytes;
	let witness_bytes = source_bytes.div_ceil(witness::BLOCK as u64) * 32;
	let (sender, receiver) = mpsc::channel(1);
	let producer = tokio::task::spawn_blocking({
		let (guard, artifact) = (Arc::clone(guard), artifact.to_owned());
		move || produce(witness, &guard, &limits, &artifact, &sender)
	});
	let consumed = consume(db, run, guard, stage, witness_bytes, receiver).await;
	if consumed.is_err() {
		guard.cancel();
	}
	let gzip = producer.await?;
	consumed?;
	let gzip = gzip?;
	maintain(db, guard).await?;
	broad::complete(db, run, guard, source_bytes).await?;
	fs::remove_file(witness_path)?;
	Ok(Scanned { source_bytes, gzip })
}

async fn publish(
	db: &mut PgConnection,
	guard: &AcquisitionReservation,
	stage: &mut Staging,
	report: &Value,
) -> Result<()> {
	write_file(
		&stage.path.join("scan-report.json"),
		&serde_json::to_vec_pretty(report)?,
	)?;
	edd_ingestion::validate_acquisition(db, guard).await?;
	guard.check_live()?;
	let target = guard.source_target();
	ensure!(
		edd_files::entry_absent(target)?,
		"broad report output already exists"
	);
	File::open(&stage.path)?.sync_all()?;
	// A blocked fsync may consume the lease. Check again after it returns,
	// immediately before the no-replace publication boundary.
	guard.check_live()?;
	stage.publish(target)?;
	if let Some(parent) = target.parent() {
		File::open(parent)?.sync_all()?;
	}
	Ok(())
}

async fn execute(db: &mut PgConnection, args: ScanArgs) -> Result<Value> {
	let limits = args.limits();
	limits.validate()?;
	ensure!(
		!args.resources.allow_unmeasured_resources_for_development,
		"broad-scan always needs a resource policy, so --allow-unmeasured-resources-for-development does not work here"
	);
	let artifact: SourceDigest = args.artifact_sha256.parse()?;
	let artifact = artifact.as_str();
	let required = limits.chunk_bytes
		+ limits.max_input_bytes.div_ceil(witness::BLOCK as u64) * 32
		+ 2_097_152;
	ensure!(
		required <= args.resources.resource_bytes,
		"--resource-bytes must be at least {required} for these limits"
	);
	let input = edd_ingestion::require_measured_source_file(db, &args.input).await?;
	ensure!(
		edd_files::entry_absent(&args.output_dir)?,
		"the output directory {} already exists; choose a new name",
		args.output_dir.display()
	);
	let guard = Arc::new(
		acquisition::begin_with_budget(
			db,
			&args.resources,
			&args.output_dir,
			args.overall_resource_seconds,
		)
		.await?,
	);
	let mut stage = Staging::create(guard.staging_target().into())?;
	// Drops before the staging owner, so cancelled async work terminalizes every
	// cloned producer guard before cleaning only its unpublished temporary tree.
	let cancellation = CancelOnDrop(Arc::clone(&guard));
	if let Some(parent) = guard.source_target().parent() {
		fs::create_dir_all(parent)?;
	}
	let observed = edd_ingestion::observe_resources(db).await?;
	ensure!(
		observed.allowed,
		"the resource policy does not allow the scan now; \"eddington catalog runtime resource-status\" shows why"
	);
	let plan = plan(db, args.resume_run, limits, guard.policy_revision()).await?;
	let mut run = broad::begin(
		db,
		artifact,
		normalizer_revision(AdapterKind::SpanshSystemArray)
			.context("supported broad adapter revision missing")?,
		Some(&plan),
		args.resume_run,
		&guard,
	)
	.await?;
	eprintln!(
		"The scan has the run ID {}. It reads the file from the beginning, and {} systems of it are already merged.",
		run.id, run.progress.committed_records
	);
	let operation = async {
		let scanned = scan(db, &mut run, &guard, &stage.path, input, artifact).await?;
		let mut report = broad::report(&run);
		report["source_bytes"] = json!(scanned.source_bytes);
		report["gzip_integrity_checked"] = json!(scanned.gzip);
		report["overall_resource_seconds"] = json!(args.overall_resource_seconds);
		publish(db, &guard, &mut stage, &report).await?;
		Ok(report)
	}
	.await;
	match operation {
		Ok(report) => {
			drop(cancellation);
			let guard = Arc::try_unwrap(guard)
				.map_err(|_shared| anyhow::anyhow!("broad producer still owns reservation"))?;
			edd_ingestion::finish_acquisition(db, guard).await?;
			Ok(report)
		}
		Err(error) => Err(stopped(db, run, &error).await),
	}
}

/// Records and prints how far a failed run came.
async fn stopped(db: &mut PgConnection, mut run: Run, error: &anyhow::Error) -> anyhow::Error {
	let _ = broad::fail(db, &run, "scan_failed_partial_progress").await;
	if let Ok(current) = broad::read(db, run.id).await {
		run = current;
	}
	if let Some(safe) = error.downcast_ref::<edd_sources::SourceFailure>() {
		eprintln!("error: the source file cannot be read as a Spansh file: {safe}");
	}
	eprintln!("{}", broad::report(&run));
	anyhow::anyhow!(
		"the scan stopped. What it has merged stays in the catalog, and \"eddington broad-scan status --run-id {id}\" shows how far it is. \
		 Release its reservation of disk space, then go on with --resume-run {id}.",
		id = run.id
	)
}
/// Runs `eddington broad-scan`, and prints a report as one line of JSON.
///
/// `run` reads the file twice: first to check its SHA-256, and then to merge it. It adds the
/// name, address and position of each system to the catalog, and the bodies of those that the
/// settings of `edd-cache` choose at the start of the run. `status` shows a run, and
/// `review-restored` approves one after a restore.
///
/// If a scan fails, the parts that it has merged stay in the catalog, and `run --resume-run`
/// can go on. The reservation stays too, so an operator has to release it first. See
/// [`edd_ingestion::broad`].
///
/// The login needs the rights of the database owner, unlike `import-work work`.
///
/// `input` is the whole command line, with the name of the program first.
///
/// # Errors
///
/// Returns an error if an argument is not valid, the reservation or the resources don't allow
/// the work, the file is not the expected one or not valid, or the database fails.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	let mut db = acquisition::connect(&args.database).await?;
	let result = match args.command {
		Command::Status { run_id } => broad::report(&broad::read(&mut db, run_id).await?),
		Command::Run(scan) => execute(&mut db, scan).await?,
		Command::ReviewRestored {
			run_id,
			expected_fence,
			expected_plan_sha256,
		} => {
			edd_ingestion::broad_restore::review_restored(
				&mut db,
				run_id,
				expected_fence,
				&expected_plan_sha256,
			)
			.await?
		}
	};
	println!("{}", serde_json::to_string(&result)?);
	Ok(())
}

#[cfg(test)]
#[path = "broad/renewal_tests.rs"]
mod renewal_tests;
