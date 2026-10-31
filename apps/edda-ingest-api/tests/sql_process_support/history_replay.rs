//! Explicit copied-history acceptance. The ordinary opt-in process lane uses
//! synthetic input; private source paths are selected only by an explicit env var.
use super::*;
#[path = "history_collector.rs"]
mod collector;
#[path = "history_recovery.rs"]
mod recovery;
use edda_journal_archive::{DecodeMode, MAX_ARTIFACT_BYTES, decode_batch, read_bytes};
use edda_journal_protocol::{MAX_BATCH_BYTES, MAX_BATCH_RECORDS, MAX_RECORD_BYTES};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Read},
};

const RECORDS: u32 = 100_000;
const SOURCE_BYTES: u64 = 64 * 1024 * 1024;
const ARTIFACTS: u32 = 4096;

struct History {
    paths: Vec<PathBuf>,
    file_index: usize,
    input: Option<BufReader<File>>,
    offset: u64,
    sequence: u64,
    source_bytes: u64,
    partial_tail_bytes: u64,
    digest: Sha256,
    hashes: Vec<String>,
}
impl History {
    fn open(directory: &Path) -> Result<Self> {
        let mut paths = Vec::new();
        for (index, entry) in fs::read_dir(directory)?.enumerate() {
            ensure!(index < 100_000, "source directory entry bound exceeded");
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("Journal.") && name.ends_with(".log"))
            {
                ensure!(
                    entry.file_type()?.is_file(),
                    "source must be a regular journal file"
                );
                paths.push(entry.path());
                ensure!(paths.len() <= 4096, "source file bound exceeded");
            }
        }
        paths.sort();
        ensure!(!paths.is_empty(), "no source journals supplied");
        Ok(Self {
            paths,
            file_index: 0,
            input: None,
            offset: 0,
            sequence: 0,
            source_bytes: 0,
            partial_tail_bytes: 0,
            digest: Sha256::new(),
            hashes: Vec::new(),
        })
    }
    fn finish_file(&mut self) {
        self.hashes
            .push(format!("{:x}", std::mem::take(&mut self.digest).finalize()));
        self.input = None;
        self.offset = 0;
        self.file_index += 1;
    }
    fn next_record(&mut self) -> Result<Option<JournalRecord>> {
        loop {
            if self.input.is_none() {
                let Some(path) = self.paths.get(self.file_index) else {
                    return Ok(None);
                };
                ensure!(
                    fs::symlink_metadata(path)?.is_file(),
                    "source entry changed type"
                );
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)?;
                ensure!(
                    file.metadata()?.is_file(),
                    "opened source is not a regular file"
                );
                self.input = Some(BufReader::new(file));
            }
            let mut raw = Vec::new();
            let size = self
                .input
                .as_mut()
                .unwrap()
                .take((MAX_RECORD_BYTES + 1) as u64)
                .read_until(b'\n', &mut raw)?;
            if size == 0 {
                self.finish_file();
                continue;
            }
            self.source_bytes += size as u64;
            ensure!(
                self.source_bytes <= SOURCE_BYTES,
                "source byte bound exceeded"
            );
            ensure!(size <= MAX_RECORD_BYTES, "source line bound exceeded");
            self.digest.update(&raw);
            if !raw.ends_with(b"\n") {
                self.partial_tail_bytes += size as u64;
                self.finish_file();
                continue;
            }
            ensure!(
                self.sequence < u64::from(RECORDS),
                "source record bound exceeded"
            );
            self.sequence += 1;
            let file_id = format!("copied-sql-file-{:04}", self.file_index);
            let raw_line = String::from_utf8(raw).context("complete source line is not UTF-8")?;
            let record = JournalRecord {
                sequence: self.sequence,
                event_id: event_id(&file_id, self.offset, &raw_line),
                file_id,
                byte_offset: self.offset,
                raw_line,
            };
            self.offset += size as u64;
            return Ok(Some(record));
        }
    }
}

fn without_receipt_clocks(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("received_at_unix");
            fields.remove("receipt");
            for value in fields.values_mut() {
                without_receipt_clocks(value);
            }
        }
        Value::Array(values) => {
            for value in values {
                without_receipt_clocks(value);
            }
        }
        _ => {}
    }
}
fn comparable(projection: &Projection) -> Result<Value> {
    let mut value = serde_json::to_value(projection)?;
    without_receipt_clocks(&mut value);
    Ok(value)
}

async fn upgrade_empty_authority(f: &mut Fixture) -> Result<()> {
    let limits = RebindLimits {
        max_files: ARTIFACTS,
        max_records: RECORDS,
        max_archive_bytes: 100663296,
        max_seconds: 60,
    };
    edda_runtime::commander_setup_generation_lifecycle(&mut f.admin, &f.raw, &limits).await?;
    edda_runtime::commander_setup_generation_abort(&mut f.admin, &f.raw, &limits).await?;
    edda_runtime::commander_setup_parser_upgrade(&mut f.admin, &f.raw, &limits).await?;
    let generation = new_generation(&mut f.admin, 3, 1).await?;
    replay_generation(&mut f.admin, &f.raw, generation, 60).await?;
    let plan =
        edda_runtime::commander_plan_parser_upgrade(&mut f.admin, &f.raw, &limits, generation)
            .await?;
    let outcome =
        edda_runtime::commander_upgrade_parser(&mut f.admin, &f.raw, &limits, &plan).await?;
    let mut config: Value = serde_json::from_slice(&fs::read(&f.config)?)?;
    config["authority"] = serde_json::to_value(&outcome.authority)?;
    fs::write(&f.config, serde_json::to_vec(&config)?)?;
    f.authority = outcome.authority;
    Ok(())
}

async fn deliver(f: &Fixture, records: Vec<JournalRecord>) -> Result<JournalBatch> {
    let input = batch(records);
    ensure!(
        serde_json::to_vec(&input)?.len() <= MAX_BATCH_BYTES,
        "encoded batch exceeds bound"
    );
    let receipt = f.post(&input).await?;
    ensure!(
        receipt["accepted"]
            .as_array()
            .is_some_and(|v| v.len() == input.records.len())
            && receipt["rejected"] == json!([]),
        "source record was not accepted exactly once"
    );
    let through = input.records.last().unwrap().sequence;
    ensure!(
        receipt["received_through"] == through,
        "receipt prefix differs from supplied history"
    );
    f.wait_through(through).await?;
    Ok(input)
}

// Retain only bounded sequence identities, not a second in-memory raw history.
struct Proof {
    event_id: String,
    file_id: String,
    offset: u64,
}
fn verify_archive(f: &Fixture, expected: &[Proof]) -> Result<BTreeMap<String, String>> {
    verify_archive_at(&f.raw, expected)
}
fn verify_archive_at(root: &Path, expected: &[Proof]) -> Result<BTreeMap<String, String>> {
    ensure!(
        fs::read_dir(root.join("records"))?.next().is_none(),
        "unexpected legacy raw artifact"
    );
    let mut seen = vec![false; expected.len()];
    let mut artifacts = BTreeMap::new();
    let mut bytes = 0u64;
    for entry in fs::read_dir(root.join("batches"))? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file(), "nonregular raw artifact");
        let key = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid artifact key"))?;
        ensure!(
            edda_journal_archive::valid_artifact_key("batch", &key),
            "invalid raw artifact key"
        );
        let raw = read_bytes(&mut File::open(entry.path())?, MAX_ARTIFACT_BYTES)?;
        bytes += raw.len() as u64;
        ensure!(bytes <= 100663296, "raw artifact bytes exceeded profile");
        let decoded = decode_batch(&raw, DecodeMode::Strict)?;
        ensure!(
            decoded.archive_version == edda_journal_archive::ARCHIVE_VERSION,
            "unsupported raw artifact version"
        );
        for stored in decoded.records {
            let record = stored.record;
            let index = usize::try_from(record.sequence.checked_sub(1).context("zero sequence")?)?;
            let proof = expected
                .get(index)
                .context("archive sequence exceeds supplied history")?;
            ensure!(
                !seen[index]
                    && proof.file_id == record.file_id
                    && proof.offset == record.byte_offset
                    && proof.event_id == record.event_id
                    && record.event_id
                        == event_id(&record.file_id, record.byte_offset, &record.raw_line),
                "raw archive changed bytes, order, offset or identity"
            );
            seen[index] = true;
        }
        artifacts.insert(key, format!("{:x}", Sha256::digest(&raw)));
        ensure!(
            artifacts.len() <= ARTIFACTS as usize,
            "artifact count exceeded profile"
        );
    }
    ensure!(
        seen.iter().all(|seen| *seen),
        "archive omitted supplied records"
    );
    Ok(artifacts)
}

fn synthetic_sources(root: &Path) -> Result<PathBuf> {
    let source = root.join("synthetic-journals");
    directory(&source)?;
    let mut first = String::from(
        "{\"event\":\"Commander\",\"Name\":\"PRIVATE_SQL_PROCESS_TEXT_MUST_STAY_PRIVATE\"}\r\n",
    );
    first.push_str(
        "{\"event\":\"Location\",\"SystemAddress\":18446744073709551615,\"StarPos\":[-1,2,3]}\r\n",
    );
    first.push_str("{\"event\":\"Materials\",\"Raw\":[{\"Name\":\"iron\",\"Count\":3000}],\"Manufactured\":[],\"Encoded\":[]}\r\n");
    first.push_str("{\"event\":\"Scan\",\"SystemAddress\":18446744073709551615,\"BodyID\":9007199254740993,\"Landable\":true,\"WasMapped\":false}\r\n");
    first.push_str("{\"event\":\"FSSBodySignals\",\"SystemAddress\":18446744073709551615,\"BodyID\":9007199254740993,\"Signals\":[{\"Type\":\"$SAA_SignalType_Biological;\",\"Count\":2}]}\r\n");
    for _ in 0..1024 {
        first.push_str(
            "{\"event\":\"Synthesis\",\"Materials\":[{\"Name\":\"iron\",\"Count\":1}]}\r\n",
        );
    }
    write(&source.join("Journal.01.log"), first.as_bytes())?;
    write(&source.join("Journal.02.log"), b"not JSON\r\n{\"event\":\"FutureUnknownSynthetic\"}\n{\"event\":\"Materials\",\"Raw\":[{\"Name\":\"iron\",\"Count\":1976}],\"Manufactured\":[],\"Encoded\":[]}\n{\"event\":\"MissionCompleted\",\"MaterialsReward\":[{\"Name\":\"iron\",\"Category\":\"Raw\",\"Count\":2}]}\n{\"event\":\"Music\"")?;
    Ok(source)
}

#[tokio::test]
#[ignore = "owned SQL/HTTP history replay; optional EDDA_SQL_REPLAY_JOURNAL_DIR selects private copied input explicitly"]
async fn bounded_history_replay_preserves_raw_and_full_checkpoint_through_crash() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(600), history_replay(false)).await??;
    Ok(())
}
#[tokio::test]
#[ignore = "owned SQL/HTTP history replay, real backup/quarantined restore/rebind and post-restore delta; optional explicit copied source"]
async fn bounded_history_backup_restore_preserves_checkpoint_and_resumes_once() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(600), history_replay(true)).await??;
    Ok(())
}
async fn history_replay(with_recovery: bool) -> Result<()> {
    let started = Instant::now();
    let mut f = Fixture::with_history_capacity(RECORDS, ARTIFACTS, 1024, 256).await?;
    let synthetic = std::env::var_os("EDDA_SQL_REPLAY_JOURNAL_DIR").is_none();
    let source = match std::env::var_os("EDDA_SQL_REPLAY_JOURNAL_DIR") {
        Some(path) => {
            let path = PathBuf::from(path);
            ensure!(
                path.is_absolute(),
                "EDDA_SQL_REPLAY_JOURNAL_DIR requires an absolute path; Cargo runs tests in the package directory"
            );
            path
        }
        None => synthetic_sources(&f.root)?,
    };
    let profile = read_profile(&mut f.admin).await?;
    let mut baseline = Projection {
        parser_version: 3,
        ..Default::default()
    };
    let mut expected = Vec::new();
    let mut preflight = History::open(&source)?;
    while let Some(record) = preflight.next_record()? {
        expected.push(Proof {
            event_id: record.event_id.clone(),
            file_id: record.file_id.clone(),
            offset: record.byte_offset,
        });
        let parsed = serde_json::from_str::<Value>(&record.raw_line).ok();
        let stored = StoredRecord {
            record,
            received_at_unix: 0,
        };
        match parsed {
            Some(value) => {
                baseline.apply_parsed(&value, &stored);
            }
            None => {
                baseline.malformed_record();
            }
        }
        baseline.processed_through = stored.record.sequence;
        if baseline
            .processed_through
            .is_multiple_of(MAX_BATCH_RECORDS as u64)
        {
            encode_checkpoint(&baseline, &profile.checkpoint)?;
        }
    }
    ensure!(!expected.is_empty(), "source has no complete records");
    ensure!(
        !with_recovery || baseline.processed_through < u64::from(RECORDS),
        "backup/recovery proof requires capacity for one post-restore record"
    );
    let source_replay_checkpoint_bytes = encode_checkpoint(&baseline, &profile.checkpoint)?.len();
    if synthetic {
        ensure!(
            baseline.processed_through == 1033
                && baseline.unknown_events == 1
                && baseline.malformed_events == 1
                && baseline.material_inventory["Raw"]["iron"] == 1978
                && baseline
                    .inventory_complete
                    .values()
                    .all(|complete| *complete)
                && baseline
                    .confirmed_location
                    .as_ref()
                    .is_some_and(|location| location.system_address.as_deref()
                        == Some("18446744073709551615")),
            "synthetic independent count, missingness or unsigned identity expectation failed"
        );
    }
    println!(
        "SQL history preflight complete: {} records, {} source bytes, {} receipt-free checkpoint bytes",
        baseline.processed_through, preflight.source_bytes, source_replay_checkpoint_bytes
    );
    upgrade_empty_authority(&mut f).await?;
    f.start().await?;
    let mut history = History::open(&source)?;
    ensure!(
        history.paths == preflight.paths,
        "source file list changed after preflight"
    );
    let mut input = Vec::new();
    let mut last = None;
    let mut crashed = false;
    while let Some(record) = history.next_record()? {
        let proof = expected
            .get(record.sequence as usize - 1)
            .context("source grew after preflight")?;
        ensure!(
            proof.event_id == record.event_id,
            "source bytes changed after preflight"
        );
        input.push(record);
        let too_large = serde_json::to_vec(&batch(input.clone()))?.len() > MAX_BATCH_BYTES;
        let overflow = if too_large { input.pop() } else { None };
        if input.len() == MAX_BATCH_RECORDS || too_large {
            ensure!(!input.is_empty(), "source record cannot fit encoded batch");
            let sent = deliver(&f, std::mem::take(&mut input)).await?;
            let through = sent.records.last().unwrap().sequence;
            if through.is_multiple_of(4096) {
                println!("SQL history replay committed through sequence {through}");
            }
            if !crashed && through >= baseline.processed_through / 2 {
                f.stop(false).await?;
                f.start().await?;
                f.wait_through(through).await?;
                let duplicate = f.post(&sent).await?;
                ensure!(
                    duplicate["duplicates"]
                        .as_array()
                        .is_some_and(|v| v.len() == sent.records.len())
                        && duplicate["accepted"] == json!([]),
                    "mid-replay retry was not a duplicate"
                );
                crashed = true;
            }
            last = Some(sent);
        }
        if let Some(record) = overflow {
            input.push(record);
        }
    }
    if !input.is_empty() {
        last = Some(deliver(&f, input).await?);
    }
    ensure!(
        history.hashes == preflight.hashes && history.sequence == preflight.sequence,
        "source changed during replay"
    );
    f.wait_through(baseline.processed_through).await?;
    let actual = read_runtime_context(&mut f.admin, &profile.checkpoint)
        .await?
        .context("missing final checkpoint")?;
    ensure!(
        actual.received_through == baseline.processed_through
            && !actual.transport_gap
            && comparable(&actual.projection)? == comparable(&baseline)?,
        "SQL checkpoint differs from ordered source replay"
    );
    let archive = verify_archive(&f, &expected)?;
    let index_count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut f.admin)
        .await?;
    ensure!(
        index_count == expected.len() as i64,
        "SQL raw index count differs from source"
    );
    f.stop(true).await?;
    f.start().await?;
    let last = last.context("no delivered batch")?;
    let duplicate = f.post(&last).await?;
    ensure!(
        duplicate["duplicates"]
            .as_array()
            .is_some_and(|v| v.len() == last.records.len())
            && duplicate["accepted"] == json!([]),
        "final restart retried acknowledged history"
    );
    let actual = read_runtime_context(&mut f.admin, &profile.checkpoint)
        .await?
        .context("missing restarted checkpoint")?;
    ensure!(
        actual.received_through == baseline.processed_through
            && !actual.transport_gap
            && comparable(&actual.projection)? == comparable(&baseline)?,
        "restart or duplicate delivery changed checkpoint"
    );
    let checkpoint_bytes = encode_checkpoint(&actual.projection, &profile.checkpoint)?.len();
    ensure!(
        verify_archive(&f, &expected)? == archive,
        "restart or retry changed raw artifacts"
    );
    if with_recovery {
        recovery::seed_companions(&f).await?;
    }
    f.stop(true).await?;
    let recovered = if with_recovery {
        Some(recovery::verify(&mut f, &profile, &expected, &actual.projection).await?)
    } else {
        None
    };
    let mut recheck = History::open(&source)?;
    while recheck.next_record()?.is_some() {}
    ensure!(
        recheck.paths == preflight.paths && recheck.hashes == preflight.hashes,
        "source files changed"
    );
    f.cluster.assert_storage_bound()?;
    let report = json!({"schema_version":2,"status":"passed","parser_version":3,
    "files":preflight.paths.len(),"complete_records":baseline.processed_through,
    "source_bytes":preflight.source_bytes,"partial_tail_bytes":preflight.partial_tail_bytes,
    "checkpoint_bytes":checkpoint_bytes,"archive_artifacts":archive.len(),
    "source_replay_checkpoint_bytes":source_replay_checkpoint_bytes,
    "unknown_events":baseline.unknown_events,"malformed_events":baseline.malformed_events,
    "inventory_complete":baseline.inventory_complete,"mid_replay_crash_exercised":crashed,
    "backup_restore":recovered,
    "elapsed_seconds":started.elapsed().as_secs_f64(),
    "scope": if with_recovery {
        "Isolated SQL/HTTP replay, offline backup/quarantined restore/rebind and one generated post-restore record. No collector, service activation, independent game count validation or throughput claim."
    } else {
        "Isolated SQL/HTTP source replay and checkpoint parity; no collector, backup/restore, independent game count validation or throughput claim."
    }});
    if let Some(path) = std::env::var_os("EDDA_SQL_REPLAY_REPORT") {
        ensure!(
            Path::new(&path).is_absolute(),
            "EDDA_SQL_REPLAY_REPORT requires an absolute path"
        );
        write(Path::new(&path), &serde_json::to_vec_pretty(&report)?)?;
    }
    println!("{report}");
    Ok(())
}
