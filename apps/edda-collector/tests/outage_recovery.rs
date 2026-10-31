//! Bounded owned-process outage/backpressure proof; no live journals/server.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use edda_collector::Store;
use edda_journal_protocol::{BatchReceipt, JournalBatch, JournalRecord, SCHEMA_VERSION, event_id};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    process::{Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::process::{Child, Command};

const TOKEN: &str = "synthetic-outage-collector-transport-credential";
const PRIVATE: &str = "PRIVATE_SYNTHETIC_OUTAGE_LINE";
const SPOOL: usize = 2 * 1024 * 1024;
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let root =
            std::env::temp_dir().join(format!("edda-collector-outage-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        fs::create_dir(root.join("journals"))?;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(root.join("token"))?
            .write_all(TOKEN.as_bytes())?;
        Ok(Self(root))
    }
    fn journal(&self) -> PathBuf {
        self.0.join("journals/Journal.20260101.01.log")
    }
    fn state(&self) -> PathBuf {
        self.0.join("state")
    }
    fn command(&self, server: &str, once: bool) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_edda-collector"));
        command
            .args([
                "--server",
                server,
                "--collector-id",
                "synthetic-outage-pc",
                "--allow-insecure-http",
                "--max-spool-bytes",
                "2097152",
                "--poll-seconds",
                "120",
                "--journal-dir",
            ])
            .arg(self.0.join("journals"))
            .arg("--state-dir")
            .arg(self.state())
            .arg("--token-file")
            .arg(self.0.join("token"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if once {
            command.arg("--once");
        }
        command
    }
    fn pending(&self) -> Result<(String, Vec<JournalRecord>, serde_json::Value)> {
        let store = Store::open_existing(&self.state())?;
        ensure!(serde_json::to_vec(&store.state)?.len() <= SPOOL);
        let mut snapshots = 0;
        for entry in fs::read_dir(self.state())? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().ends_with(".json") {
                snapshots += 1;
                ensure!(entry.metadata()?.len() <= (SPOOL + 65536) as u64);
            }
        }
        ensure!(
            snapshots <= 2,
            "collector retained unbounded committed snapshots"
        );
        Ok((
            store.state.stream_id.clone(),
            store.state.pending.clone(),
            store.status(),
        ))
    }
    async fn once(&self, server: &str) -> Result<Output> {
        let output =
            tokio::time::timeout(Duration::from_secs(8), self.command(server, true).output())
                .await??;
        sanitized(&output)?;
        Ok(output)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn sanitized(output: &Output) -> Result<()> {
    ensure!(
        output.stdout.len() <= 65536 && output.stderr.len() <= 65536,
        "bounded collector diagnostic exceeded"
    );
    let text = String::from_utf8_lossy(&output.stderr);
    ensure!(
        !text.contains(PRIVATE) && !text.contains(TOKEN),
        "collector logged raw content or credential"
    );
    Ok(())
}
#[derive(Default)]
struct Machine {
    mode: AtomicUsize, // 0=503 outage,1=durable matching acknowledgements,2=empty receipt
    calls: Mutex<Vec<(Instant, JournalBatch)>>,
    accepted: Mutex<BTreeMap<u64, JournalRecord>>,
}
struct Server {
    base: String,
    state: Arc<Machine>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn deliver(
    State(state): State<Arc<Machine>>,
    headers: HeaderMap,
    Json(batch): Json<JournalBatch>,
) -> Response {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        != Some(&format!("Bearer {TOKEN}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    {
        let mut calls = state.calls.lock().unwrap();
        if calls.len() >= 32 {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        calls.push((Instant::now(), batch.clone()));
    }
    let mode = state.mode.load(Ordering::SeqCst);
    if mode == 0 {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if mode == 2 {
        return Json(BatchReceipt {
            schema_version: SCHEMA_VERSION,
            batch_id: batch.batch_id,
            accepted: vec![],
            duplicates: vec![],
            rejected: vec![],
            received_through: 0,
            processed_through: 0,
        })
        .into_response();
    }
    let mut records = state.accepted.lock().unwrap();
    let mut accepted = vec![];
    let mut duplicates = vec![];
    for record in batch.records {
        if let Some(old) = records.get(&record.sequence) {
            if old != &record {
                return StatusCode::CONFLICT.into_response();
            }
            duplicates.push(record.event_id.clone());
        } else {
            accepted.push(record.event_id.clone());
            records.insert(record.sequence, record);
        }
    }
    let mut through = 0;
    while records.contains_key(&(through + 1)) {
        through += 1;
    }
    Json(BatchReceipt {
        schema_version: SCHEMA_VERSION,
        batch_id: batch.batch_id,
        accepted,
        duplicates,
        rejected: vec![],
        received_through: through,
        processed_through: through,
    })
    .into_response()
}
impl Server {
    async fn start(mode: usize) -> Result<Self> {
        let state = Arc::new(Machine::default());
        state.mode.store(mode, Ordering::SeqCst);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let app = Router::new()
            .route("/v1/collector/events", post(deliver))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Ok(Self { base, state, task })
    }
    async fn wait_calls(&self, count: usize, child: &mut Child) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self.state.calls.lock().unwrap().len() >= count {
                    return Ok::<_, anyhow::Error>(());
                }
                ensure!(
                    child.try_wait()?.is_none(),
                    "continuous collector exited before retrying retained input"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("bounded synthetic collector request did not arrive")??;
        Ok(())
    }
}
async fn stop(child: Child, graceful: bool) -> Result<Output> {
    let mut child = child;
    if graceful {
        ensure!(
            unsafe {
                libc::kill(
                    i32::try_from(child.id().context("owned collector PID missing")?)?,
                    libc::SIGINT,
                )
            } == 0
        );
    } else {
        child.start_kill()?;
    }
    let output = tokio::time::timeout(Duration::from_secs(3), child.wait_with_output()).await??;
    ensure!(
        !graceful || output.status.success(),
        "collector did not stop gracefully"
    );
    sanitized(&output)?;
    Ok(output)
}

#[tokio::test]
async fn empty_matching_receipt_is_retryable_without_dropping_or_rejecting_records() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.journal(), format!("header\r\n{PRIVATE}\n"))?;
    let server = Server::start(2).await?;
    let once = fixture.once(&server.base).await?;
    ensure!(
        !once.status.success(),
        "once mode accepted a receipt with no acknowledged records"
    );
    let (stream, original, status) = fixture.pending()?;
    ensure!(original.len() == 2 && status["blocked"] == false);
    let mut child = fixture.command(&server.base, false).spawn()?;
    server.wait_calls(3, &mut child).await?;
    let output = stop(child, true).await?;
    ensure!(String::from_utf8_lossy(&output.stderr).contains("pending lines retained"));
    let (again, pending, status) = fixture.pending()?;
    ensure!(
        again == stream && pending == original && status["blocked"] == false,
        "empty receipt changed durable record identity or made a permanent rejection"
    );
    {
        let calls = server.state.calls.lock().unwrap();
        ensure!(
            calls.len() >= 3
                && calls[1].1.records == calls[2].1.records
                && calls[1].1.stream_id == calls[2].1.stream_id
        );
        ensure!(
            calls[2].0.duration_since(calls[1].0) >= Duration::from_millis(450),
            "no-progress protocol retry skipped bounded jitter"
        );
    }
    server.state.mode.store(1, Ordering::SeqCst);
    ensure!(fixture.once(&server.base).await?.status.success());
    ensure!(fixture.pending()?.1.is_empty() && server.state.accepted.lock().unwrap().len() == 2);
    let calls = server.state.calls.lock().unwrap().len();
    ensure!(fixture.once(&server.base).await?.status.success());
    ensure!(
        server.state.calls.lock().unwrap().len() == calls,
        "acknowledged input was uploaded again"
    );
    Ok(())
}

#[tokio::test]
async fn full_spool_outage_restart_and_deleted_source_preserve_only_captured_durability()
-> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), full_spool()).await??;
    Ok(())
}
async fn full_spool() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut expected = vec!["header\r\n".to_owned()];
    for index in 0..5 {
        expected.push(format!("{PRIVATE}:{index}:{}\r\n", "\"".repeat(600 * 1024)));
    }
    fs::write(fixture.journal(), expected.concat())?;
    let server = Server::start(0).await?;
    let failure = fixture.once(&server.base).await?;
    ensure!(!failure.status.success(), "outage returned success");
    let (stream, original, status) = fixture.pending()?;
    ensure!(
        original.len() == 2 && status["next_sequence"] == 3 && status["checkpoint_files"] == 1,
        "fixture did not saturate encoded spool before source EOF"
    );
    ensure!(original[0].raw_line == expected[0] && original[1].raw_line == expected[1]);
    {
        let mut store = Store::open_existing(&fixture.state())?;
        let before = serde_json::to_vec(&store.state)?;
        ensure!(
            store.capture(&fixture.0.join("journals"), SPOOL)? == 0,
            "saturated spool accepted an oversized next record"
        );
        ensure!(
            serde_json::to_vec(&store.state)? == before,
            "full spool advanced an uncaptured cursor or record sequence"
        );
    }
    // Input can grow during the outage; backpressure leaves that tail in the
    // source rather than claiming it is already durable in the collector.
    let tail = format!("{PRIVATE}:late-tail\n");
    OpenOptions::new()
        .append(true)
        .open(fixture.journal())?
        .write_all(tail.as_bytes())?;
    expected.push(tail);
    let mut child = fixture.command(&server.base, false).spawn()?;
    server.wait_calls(2, &mut child).await?;
    stop(child, false).await?;
    let (again, pending, status) = fixture.pending()?;
    ensure!(
        again == stream && pending == original && status["next_sequence"] == 3,
        "outage/crash changed the captured prefix"
    );
    {
        let calls = server.state.calls.lock().unwrap();
        ensure!(
            calls.len() == 2
                && calls[0].1.records == calls[1].1.records
                && calls[0].1.stream_id == calls[1].1.stream_id,
            "outage retry rewrote opaque transport identity"
        );
    }
    // Hide the complete owned source (without copying or destroying its tail).
    // Already captured records must deliver even when their file disappears.
    let saved = fixture.0.join("unavailable-source.log");
    fs::rename(fixture.journal(), &saved)?;
    server.state.mode.store(1, Ordering::SeqCst);
    let missing = fixture.once(&server.base).await?;
    ensure!(
        missing.status.success(),
        "missing source blocked durable pending delivery"
    );
    ensure!(String::from_utf8_lossy(&missing.stderr).contains("1 checkpointed journal files unavailable; checkpoints retained; uncaptured history cannot be verified"),"missing source was silently treated as complete history");
    let (_, pending, status) = fixture.pending()?;
    ensure!(
        pending.is_empty() && status["checkpoint_files"] == 1 && status["next_sequence"] == 3,
        "missing source was forgotten or unsent tail was invented"
    );
    ensure!(status["source_health"]["unavailable_checkpoint_files"] == 1);
    ensure!(status["source_health"]["checkpoint_files_with_unavailability_observed"] == 1);
    ensure!(
        server.state.accepted.lock().unwrap().len() == 2,
        "uncaptured tail appeared durable without source bytes"
    );
    let calls = server.state.calls.lock().unwrap().len();
    ensure!(fixture.once(&server.base).await?.status.success());
    ensure!(
        server.state.calls.lock().unwrap().len() == calls,
        "accepted missing-file prefix was reuploaded"
    );
    ensure!(fixture.pending()?.2["source_health"] == status["source_health"]);
    // Restore the exact same source generation and finish the uncaptured tail.
    fs::rename(&saved, fixture.journal())?;
    ensure!(
        fixture.once(&server.base).await?.status.success(),
        "restored source tail did not drain under spool backpressure"
    );
    let (_, pending, status) = fixture.pending()?;
    ensure!(
        pending.is_empty()
            && status["checkpoint_files"] == 1
            && status["next_sequence"] == (expected.len() + 1) as u64
    );
    ensure!(status["source_health"]["unavailable_checkpoint_files"] == 0);
    ensure!(status["source_health"]["checkpoint_files_with_unavailability_observed"] == 1);
    {
        let accepted = server.state.accepted.lock().unwrap();
        ensure!(accepted.len() == expected.len());
        let mut offset = 0;
        for (index, raw) in expected.iter().enumerate() {
            let record = accepted
                .get(&(index as u64 + 1))
                .context("durable stream has a gap")?;
            ensure!(
                record.raw_line == *raw
                    && record.byte_offset == offset
                    && record.file_id == original[0].file_id
                    && record.event_id == event_id(&record.file_id, offset, raw),
                "outage/restart/source return changed exact bytes, offset or identity"
            );
            offset += raw.len() as u64;
        }
    }
    // After full capture, deleting the source still cannot trigger backfill or
    // automatic checkpoint pruning on later restarts.
    fs::remove_file(fixture.journal())?;
    let calls = server.state.calls.lock().unwrap().len();
    ensure!(fixture.once(&server.base).await?.status.success());
    ensure!(
        server.state.calls.lock().unwrap().len() == calls
            && fixture.pending()?.2["checkpoint_files"] == 1
    );
    Ok(())
}
