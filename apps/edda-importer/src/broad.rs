//! Real bounded operator scan. No downloads, query linkage or retained source copy.
mod witness;
use crate::{Staging, acquisition};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edda_cache::FrozenScanSelection;
use edda_domain::SystemObservation;
use edda_ingestion::{
    AcquisitionReservation,
    broad::{self, Limits, Plan, Progress, Run},
};
use edda_sources::{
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
#[command(
    about = "Operator-only bounded Spansh scan with frozen admission, authenticated source bytes and atomic durable chunk progress"
)]
struct Args {
    #[arg(long, default_value = "edda-dev")]
    database: String,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Run(ScanArgs),
    Status {
        #[arg(long)]
        run_id: Uuid,
    },
    /// Review an inactive restored run against freshly attested target resources.
    /// Preserves the frozen plan and does not start scanning or reserve resources.
    ReviewRestored {
        #[arg(long)]
        run_id: Uuid,
        #[arg(long)]
        expected_fence: i64,
        #[arg(long)]
        expected_plan_sha256: String,
    },
}
#[derive(clap::Args)]
struct ScanArgs {
    #[command(flatten)]
    resources: acquisition::ResourceOptions,
    #[arg(long)]
    input: PathBuf,
    #[arg(long)]
    artifact_sha256: String,
    /// New source-root directory for the final compact report, never a source copy.
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long)]
    resume_run: Option<Uuid>,
    /// Opt-in renewable execution budget, including witness and parsing. The
    /// short resource TTL remains <=300s; this absolute budget is never renewed.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..=86400))]
    overall_resource_seconds: Option<u32>,
    #[arg(long, default_value_t = 262144)]
    max_records: u64,
    #[arg(long,default_value_t=64*1024*1024)]
    max_input_bytes: u64,
    #[arg(long,default_value_t=16*1024*1024)]
    max_record_bytes: u64,
    #[arg(long, default_value_t = 32)]
    chunk_records: u64,
    #[arg(long,default_value_t=1024*1024)]
    chunk_bytes: u64,
    #[arg(long, default_value_t = 4096)]
    max_detail_systems: u64,
    #[arg(long, default_value_t = 100000)]
    max_detail_bodies: u64,
    #[arg(long,default_value_t=64*1024*1024)]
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
        let receipt = edda_ingestion::renew_acquisition(db, guard).await?;
        eprintln!(
            "resource_renewal fence={} extended={} overall_budget_unchanged=true",
            receipt["renewal_fence"], receipt["extended"]
        );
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
            result=&mut worker=>return result?,
            _=tokio::time::sleep_until(next)=>{},
        }
    }
}
struct Hasher<'a>(&'a mut Sha256);
impl Write for Hasher<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn produce(
    witness: witness::Witness,
    guard: Arc<AcquisitionReservation>,
    limits: Limits,
    artifact: String,
    sender: mpsc::Sender<Record>,
) -> Result<bool> {
    let mut verified = witness.reader(guard.clone());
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
        sha256: Some(SourceDigest::parse(&artifact).map_err(anyhow::Error::msg)?),
    };
    let result = stream_spansh_checked(
        &mut decoded,
        limits.max_record_bytes as usize,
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
                .map_err(|_| anyhow::anyhow!("broad consumer stopped"))?;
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
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len() + bytes.len() > self.limit {
            self.exceeded = true;
            return Err(std::io::Error::other("bounded record output exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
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
    let manifest = json!({"format_version":2,"normalizer_revision":normalizer_revision(AdapterKind::SpanshSystemArray),"projection_families":[if identity{"system"}else{"body"}],"source":"spansh","source_sha256":artifact,"output_sha256":format!("{:x}",Sha256::digest(raw)),"output_bytes":raw.len(),"source_scan_complete":false,"systems_selected":records,"bodies_selected":bodies,"coverage":{"status":"partial"}});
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
        witness_bytes + batch.identities.len() as u64 + batch.details.len() as u64 + 2097152,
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
            record=receiver.recv()=>match record {Some(record)=>record,None=>break},
            _=tokio::time::sleep_until(next)=>continue,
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
        let identity = line(&system, limits.chunk_bytes as usize)?
            .context("identity record exceeds bounded chunk");
        let identity = identity?;
        let candidate = selection.admits(&system) && bodies.is_some();
        let body_count = bodies.as_ref().map_or(0, Vec::len) as u64;
        system.bodies = bodies;
        let detail = if candidate && body_count <= 1024 {
            line(
                &system,
                (limits.chunk_bytes as usize).saturating_sub(identity.len()),
            )?
        } else {
            None
        };
        let bytes = detail.as_ref().map_or(0, Vec::len) as u64;
        let admitted = candidate
            && detail.is_some()
            && batch.progress.admitted_systems < limits.max_detail_systems
            && batch.progress.admitted_bodies + body_count <= limits.max_detail_bodies
            && batch.progress.admitted_bytes + bytes <= limits.max_detail_bytes;
        let added = identity.len() + if admitted { bytes as usize } else { 0 };
        if batch.records > 0
            && (batch.records >= limits.chunk_records
                || batch.identities.len() + batch.details.len() + added
                    > limits.chunk_bytes as usize
                || (admitted && batch.detail_bodies + body_count > 1024))
        {
            flush(db, run, guard, stage, witness_bytes, &mut batch).await?;
        }
        ensure!(
            added <= limits.chunk_bytes as usize,
            "one selected system exceeds combined bounded chunk"
        );
        batch.identities.extend_from_slice(&identity);
        batch.records += 1;
        if admitted {
            batch.details.extend_from_slice(detail.as_ref().unwrap());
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
async fn execute(db: &mut PgConnection, args: ScanArgs) -> Result<Value> {
    let limits = args.limits();
    limits.validate()?;
    ensure!(
        !args.resources.allow_unmeasured_resources_for_development,
        "broad scans require measured resources; isolated extraction has a separate development path"
    );
    let artifact = SourceDigest::parse(&args.artifact_sha256)
        .map_err(anyhow::Error::msg)?
        .as_str()
        .to_owned();
    let required =
        limits.chunk_bytes + limits.max_input_bytes.div_ceil(witness::BLOCK as u64) * 32 + 2097152;
    ensure!(
        required <= args.resources.resource_bytes,
        "reservation must cover witness, chunk data and metadata together"
    );
    let input = edda_ingestion::require_measured_source_file(db, &args.input).await?;
    ensure!(
        edda_files::entry_absent(&args.output_dir)?,
        "broad report output must be a new entry"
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
    let stage = Staging::create(guard.staging_target().into())?;
    // Drops before the staging owner, so cancelled async work terminalizes every
    // cloned producer guard before cleaning only its unpublished temporary tree.
    let cancellation = CancelOnDrop(guard.clone());
    if let Some(parent) = guard.source_target().parent() {
        fs::create_dir_all(parent)?;
    }
    let observed = edda_ingestion::observe_resources(db).await?;
    ensure!(
        observed["allowed"] == true,
        "broad source/staging physical preflight refused"
    );
    let plan = if let Some(id) = args.resume_run {
        let previous = broad::read(db, id).await?;
        ensure!(
            previous.plan.limits == limits,
            "resume must keep frozen input/chunk/detail limits"
        );
        previous.plan
    } else {
        Plan {
            schema_version: 1,
            selection: serde_json::to_value(edda_cache::freeze_scan_selection(db).await?)?,
            limits: limits.clone(),
            resource_policy_revision: guard.policy_revision(),
        }
    };
    let mut run = broad::begin(
        db,
        &artifact,
        normalizer_revision(AdapterKind::SpanshSystemArray)
            .context("supported broad adapter revision missing")?,
        Some(&plan),
        args.resume_run,
        &guard,
    )
    .await?;
    eprintln!(
        "broad_scan run_id={} committed_records={} resume_from_zero=true",
        run.id, run.progress.committed_records
    );
    let operation = async {
        let witness_path = stage.path.join("byte-witness.bin");
        let input_guard = guard.clone();
        let expected = artifact.clone();
        let worker = tokio::task::spawn_blocking(move || {
            witness::build(
                &input,
                &witness_path,
                &expected,
                limits.max_input_bytes,
                &input_guard,
            )
        });
        let witness = wait_worker(db, &guard, worker).await?;
        let source_bytes = witness.bytes;
        let witness_bytes = source_bytes.div_ceil(witness::BLOCK as u64) * 32;
        let (sender, receiver) = mpsc::channel(1);
        let source_guard = guard.clone();
        let source_limits = run.plan.limits.clone();
        let source_artifact = artifact.clone();
        let producer = tokio::task::spawn_blocking(move || {
            produce(
                witness,
                source_guard,
                source_limits,
                source_artifact,
                sender,
            )
        });
        let consumed = consume(db, &mut run, &guard, &stage.path, witness_bytes, receiver).await;
        if consumed.is_err() {
            guard.cancel();
        }
        let produced = producer.await?;
        consumed?;
        let gzip = produced?;
        maintain(db, &guard).await?;
        broad::complete(db, &mut run, &guard, source_bytes).await?;
        fs::remove_file(stage.path.join("byte-witness.bin"))?;
        let mut report = broad::report(&run);
        report["source_bytes"] = json!(source_bytes);
        report["gzip_integrity_checked"] = json!(gzip);
        report["overall_resource_seconds"] = json!(args.overall_resource_seconds);
        write_file(
            &stage.path.join("scan-report.json"),
            &serde_json::to_vec_pretty(&report)?,
        )?;
        edda_ingestion::validate_acquisition(db, &guard).await?;
        guard.check_live()?;
        ensure!(
            edda_files::entry_absent(guard.source_target())?,
            "broad report output already exists"
        );
        File::open(&stage.path)?.sync_all()?;
        // A blocked fsync may consume the lease. Check again after it returns,
        // immediately before the no-replace publication boundary.
        guard.check_live()?;
        edda_files::publish_new(&stage.path, guard.source_target())?;
        if let Some(parent) = guard.source_target().parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok::<_, anyhow::Error>(report)
    }
    .await;
    match operation {
        Ok(report) => {
            let mut stage = stage;
            stage.published = true;
            drop(cancellation);
            let guard = Arc::try_unwrap(guard)
                .map_err(|_| anyhow::anyhow!("broad producer still owns reservation"))?;
            edda_ingestion::finish_acquisition(db, guard).await?;
            Ok(report)
        }
        Err(error) => {
            let _ = broad::fail(db, &run, "scan_failed_partial_progress").await;
            if let Ok(current) = broad::read(db, run.id).await {
                run = current;
            }
            if let Some(safe) = error.downcast_ref::<edda_sources::SourceFailure>() {
                eprintln!("source_failure={safe}");
            }
            eprintln!("{}", broad::report(&run));
            anyhow::bail!(
                "broad scan stopped; inspect durable status for run_id={}; resource reservation retained",
                run.id
            )
        }
    }
}
pub async fn run_cli() -> Result<()> {
    let args = Args::parse();
    let mut db = acquisition::connect(&args.database).await?;
    let result = match args.command {
        Command::Status { run_id } => broad::report(&broad::read(&mut db, run_id).await?),
        Command::Run(scan) => execute(&mut db, scan).await?,
        Command::ReviewRestored {
            run_id,
            expected_fence,
            expected_plan_sha256,
        } => {
            edda_ingestion::broad_restore::review_restored(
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
