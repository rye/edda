use anyhow::{Context, Result, ensure};
use axum::{Json, Router, extract::State, routing::post};
use edda_journal_protocol::{BatchReceipt, JournalBatch, RecordRejection, SCHEMA_VERSION};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

const PRIVATE_LINE: &str = "PRIVATE_SYNTHETIC_RAW_LINE";
const SERVER_TEXT: &str = "PRIVATE_UNTRUSTED_SERVER_REASON";
const TOKEN: &str = "synthetic-collector-only-transport-credential";

#[tokio::test]
async fn offline_pause_survives_startup_without_credentials_and_resume_delivers_original_records()
-> Result<()> {
    let f = Fixture::new()?;
    let original;
    let before;
    {
        let mut store = edda_collector::Store::open(&f.0.join("state"))?;
        store.enroll("synthetic-game-pc")?;
        store.capture(&f.0.join("journals"), 4 * 1024 * 1024)?;
        original = store.state.pending.clone();
        before = serde_json::to_value(&store.state)?;
        ensure!(
            !f.admin().arg("pause").output()?.status.success(),
            "pause bypassed active state lock"
        );
    }
    let output = f.admin().arg("pause").output()?;
    ensure!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        report["paused"] == true && report["records_removed"] == 0 && report["uploaded"] == false
    );
    let batches = Arc::new(Mutex::new(Vec::<JournalBatch>::new()));
    async fn deliver(
        State(batches): State<Arc<Mutex<Vec<JournalBatch>>>>,
        Json(batch): Json<JournalBatch>,
    ) -> Json<BatchReceipt> {
        batches.lock().unwrap().push(batch.clone());
        Json(BatchReceipt {
            schema_version: SCHEMA_VERSION,
            batch_id: batch.batch_id,
            accepted: batch.records.iter().map(|r| r.event_id.clone()).collect(),
            duplicates: vec![],
            rejected: vec![],
            received_through: batch.records.last().unwrap().sequence,
            processed_through: batch.records.last().unwrap().sequence,
        })
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let server = format!("http://{}", listener.local_addr()?);
    let app = Router::new()
        .route("/v1/collector/events", post(deliver))
        .with_state(batches.clone());
    let _server = Server(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    fs::rename(f.0.join("token"), f.0.join("saved-token"))?;
    fs::rename(f.0.join("journals"), f.0.join("saved-journals"))?;
    for attempt in 0..2 {
        let output = if attempt == 0 {
            f.collector(&server).await?
        } else {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                f.collector_command(&server).output(),
            )
            .await??
        };
        ensure!(
            output.status.success(),
            "paused collector touched missing credential/source inputs"
        );
        let text = String::from_utf8(output.stderr)?;
        ensure!(
            text.contains("collector paused")
                && !text.contains(PRIVATE_LINE)
                && !text.contains(TOKEN)
        );
        ensure!(
            batches.lock().unwrap().is_empty(),
            "paused startup sent a request"
        );
    }
    {
        let store = edda_collector::Store::open_existing(&f.0.join("state"))?;
        ensure!(store.is_paused());
        let mut paused = serde_json::to_value(&store.state)?;
        paused.as_object_mut().unwrap().remove("paused");
        ensure!(
            paused == before,
            "paused startup changed cursor, enrollment or retained bytes"
        );
    }
    let output = f.admin().arg("status").output()?;
    let status: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(status["paused"] == true && status["pending_records"] == 2);
    fs::rename(f.0.join("saved-token"), f.0.join("token"))?;
    fs::rename(f.0.join("saved-journals"), f.0.join("journals"))?;
    ensure!(f.admin().arg("resume").output()?.status.success());
    ensure!(f.collector(&server).await?.status.success());
    {
        let calls = batches.lock().unwrap();
        ensure!(
            calls.len() == 1
                && calls[0].records == original
                && calls[0].stream_id == before["stream_id"],
            "resume changed retained delivery identities"
        );
    }
    ensure!(f.collector(&server).await?.status.success());
    ensure!(
        batches.lock().unwrap().len() == 1,
        "resume reuploaded acknowledged records"
    );
    Ok(())
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Result<Self> {
        let root =
            std::env::temp_dir().join(format!("edda-collector-recovery-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("journals"))?;
        fs::write(
            root.join("journals/Journal.20260101.01.log"),
            format!("first\r\n{PRIVATE_LINE}\n"),
        )?;
        fs::write(root.join("token"), TOKEN)?;
        Ok(Self(root))
    }
    fn admin(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_edda-collector-admin"));
        c.arg("--state-dir").arg(self.0.join("state"));
        c
    }
    fn collector_command(&self, server: &str) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-collector"));
        c.args([
            "--server",
            server,
            "--collector-id",
            "synthetic-game-pc",
            "--allow-insecure-http",
        ])
        .arg("--journal-dir")
        .arg(self.0.join("journals"))
        .arg("--state-dir")
        .arg(self.0.join("state"))
        .arg("--token-file")
        .arg(self.0.join("token"))
        .kill_on_drop(true);
        c
    }
    async fn collector(&self, server: &str) -> Result<std::process::Output> {
        let mut c = self.collector_command(server);
        c.arg("--once");
        Ok(tokio::time::timeout(std::time::Duration::from_secs(5), c.output()).await??)
    }
}

#[cfg(unix)]
#[tokio::test]
async fn transient_retry_keeps_identity_and_sigint_stops_a_long_poll() -> Result<()> {
    use axum::{http::StatusCode, response::IntoResponse};
    use std::{
        fs::OpenOptions,
        os::unix::fs::OpenOptionsExt,
        process::Stdio,
        time::{Duration, Instant},
    };
    let f = Fixture::new()?;
    type Calls = Arc<Mutex<Vec<(Instant, JournalBatch)>>>;
    let calls: Calls = Arc::new(Mutex::new(vec![]));
    async fn deliver(
        State(calls): State<Calls>,
        Json(batch): Json<JournalBatch>,
    ) -> axum::response::Response {
        let mut calls = calls.lock().unwrap();
        let first = calls.is_empty();
        calls.push((Instant::now(), batch.clone()));
        if first {
            return (StatusCode::SERVICE_UNAVAILABLE, SERVER_TEXT).into_response();
        }
        Json(BatchReceipt {
            schema_version: SCHEMA_VERSION,
            batch_id: batch.batch_id,
            accepted: batch.records.iter().map(|r| r.event_id.clone()).collect(),
            duplicates: vec![],
            rejected: vec![],
            received_through: 2,
            processed_through: 2,
        })
        .into_response()
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let server = format!("http://{}", listener.local_addr()?);
    let app = Router::new()
        .route("/v1/collector/events", post(deliver))
        .with_state(calls.clone());
    let _server = Server(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let log_path = f.0.join("collector.log");
    let log = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&log_path)?;
    let mut command = f.collector_command(&server);
    command
        .args(["--poll-seconds", "120"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    let mut child = command.spawn()?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let text = fs::read_to_string(&log_path)?;
            ensure!(text.len() <= 65536);
            ensure!(
                !text.contains(SERVER_TEXT)
                    && !text.contains(PRIVATE_LINE)
                    && !text.contains(TOKEN)
            );
            if text.contains("delivery durable through sequence 2; pending=0") {
                break;
            }
            ensure!(
                child.try_wait()?.is_none(),
                "collector exited before durable transient retry"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("transient retry failed to finish")??;
    {
        let calls = calls.lock().unwrap();
        ensure!(
            calls.len() == 2 && calls[0].1.records == calls[1].1.records,
            "retry changed opaque record bytes or sequence"
        );
        ensure!(calls[0].1.stream_id == calls[1].1.stream_id);
        ensure!(
            calls[1].0.duration_since(calls[0].0) >= Duration::from_millis(450),
            "retry bypassed jitter floor"
        );
    }
    let pid = i32::try_from(child.id().context("owned child missing")?)?;
    ensure!(
        unsafe { libc::kill(pid, libc::SIGINT) } == 0,
        "signal owned collector"
    );
    let status = tokio::time::timeout(Duration::from_secs(3), child.wait())
        .await
        .context("collector ignored SIGINT during long poll")??;
    ensure!(status.success());
    let output = f.admin().arg("status").output()?;
    ensure!(output.status.success());
    let status: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(status["pending_records"] == 0 && status["blocked"] == false);
    ensure!(f.collector(&server).await?.status.success());
    ensure!(calls.lock().unwrap().len() == 2);
    Ok(())
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[tokio::test]
async fn exact_admin_retry_retains_rejected_raw_identity_and_never_reuploads_accepted_input()
-> Result<()> {
    let fixture = Fixture::new()?;
    let batches = Arc::new(Mutex::new(Vec::<JournalBatch>::new()));
    async fn receipt(
        State(batches): State<Arc<Mutex<Vec<JournalBatch>>>>,
        Json(batch): Json<JournalBatch>,
    ) -> Json<BatchReceipt> {
        let mut batches = batches.lock().unwrap();
        let first = batches.is_empty();
        batches.push(batch.clone());
        Json(BatchReceipt {
            schema_version: SCHEMA_VERSION,
            batch_id: batch.batch_id,
            accepted: if first {
                vec![batch.records[0].event_id.clone()]
            } else {
                batch.records.iter().map(|r| r.event_id.clone()).collect()
            },
            duplicates: vec![],
            rejected: if first {
                vec![RecordRejection {
                    event_id: batch.records[1].event_id.clone(),
                    reason: SERVER_TEXT.into(),
                }]
            } else {
                vec![]
            },
            received_through: if first { 1 } else { 2 },
            processed_through: if first { 1 } else { 2 },
        })
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let app = Router::new()
        .route("/v1/collector/events", post(receipt))
        .with_state(batches.clone());
    let _server = Server(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let server = format!("http://{address}");
    let output = fixture.collector(&server).await?;
    ensure!(
        !output.status.success(),
        "rejection must stop the collector"
    );
    let logs = String::from_utf8(output.stderr)?;
    ensure!(logs.contains("edda-collector-admin status"));
    ensure!(!logs.contains(PRIVATE_LINE) && !logs.contains(SERVER_TEXT) && !logs.contains(TOKEN));
    let output = fixture.admin().arg("status").output()?;
    ensure!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(report["blocked"] == true && report["pending_records"] == 1);
    ensure!(report["rejection"]["records"][0]["sequence"] == 2);
    let text = serde_json::to_string(&report)?;
    ensure!(!text.contains(PRIVATE_LINE) && !text.contains(SERVER_TEXT) && !text.contains(TOKEN));
    let report_id = report["rejection"]["id"].as_str().context("report ID")?;
    let output = fixture.collector(&server).await?;
    ensure!(
        !output.status.success() && batches.lock().unwrap().len() == 1,
        "restart silently retried a blocked report"
    );
    let output = fixture
        .admin()
        .args([
            "retry-rejections",
            "--report-id",
            &uuid::Uuid::new_v4().to_string(),
        ])
        .output()?;
    ensure!(!output.status.success());
    let output = fixture
        .admin()
        .args(["retry-rejections", "--report-id", report_id])
        .output()?;
    ensure!(output.status.success());
    let authorized: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        authorized["records_removed"] == 0
            && authorized["sequences_changed"] == false
            && authorized["uploaded"] == false
    );
    let output = fixture.collector(&server).await?;
    ensure!(output.status.success(), "exact retained retry failed");
    {
        let batches = batches.lock().unwrap();
        ensure!(
            batches.len() == 2 && batches[0].records.len() == 2 && batches[1].records.len() == 1
        );
        ensure!(
            batches[1].records[0] == batches[0].records[1],
            "retry changed opaque bytes or transport identity"
        );
        ensure!(batches[0].stream_id == batches[1].stream_id);
    }
    let output = fixture.admin().arg("status").output()?;
    let status: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(status["blocked"] == false && status["pending_records"] == 0);
    ensure!(fixture.collector(&server).await?.status.success());
    ensure!(
        batches.lock().unwrap().len() == 2,
        "ordinary restart reuploaded acknowledged input"
    );
    Ok(())
}

#[tokio::test]
async fn credential_bounds_fail_before_state_creation_or_network_use() -> Result<()> {
    let f = Fixture::new()?;
    for value in [
        "short".into(),
        "x".repeat(4097),
        "synthetic-credential-with-control\u{7f}".into(),
    ] {
        fs::write(f.0.join("token"), &value)?;
        let output = f.collector("http://127.0.0.1:1").await?;
        ensure!(!output.status.success());
        ensure!(!f.0.join("state").exists());
        let text = String::from_utf8(output.stderr)?;
        ensure!(text.contains("credential") && !text.contains(&value));
    }
    fs::write(f.0.join("token"), TOKEN)?;
    let mut command = f.collector_command("http://127.0.0.1:1");
    command.args(["--once", "--max-spool-bytes", "67108865"]);
    let output = command.output().await?;
    ensure!(!output.status.success() && !f.0.join("state").exists());
    ensure!(String::from_utf8(output.stderr)?.contains("spool cap must be 2..64 MiB"));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn credential_special_files_are_refused_before_state_or_network_without_blocking()
-> Result<()> {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let f = Fixture::new()?;
    let token = f.0.join("token");
    let saved = f.0.join("saved-token");
    fs::rename(&token, &saved)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let server = format!("http://{}", listener.local_addr()?);
    for case in 0..4 {
        match case {
            0 => symlink(&saved, &token)?,
            1 => fs::create_dir(&token)?,
            2 => {
                let name = CString::new(token.as_os_str().as_bytes())?;
                ensure!(
                    unsafe { libc::mkfifo(name.as_ptr(), 0o600) } == 0,
                    "create owned credential FIFO"
                );
            }
            3 => fs::write(&token, [0xff; 24])?,
            _ => unreachable!(),
        }
        let output = f.collector(&server).await?;
        ensure!(
            !output.status.success() && !f.0.join("state").exists(),
            "invalid credential created collector state"
        );
        let error = String::from_utf8(output.stderr)?;
        ensure!(
            error.contains("credential") && !error.contains(TOKEN) && !error.contains(PRIVATE_LINE)
        );
        ensure!(
            listener.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock,
            "invalid credential reached network"
        );
        if case == 1 {
            fs::remove_dir(&token)?;
        } else {
            fs::remove_file(&token)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn interrupted_receipt_retries_and_sigint_cancels_an_active_request_without_acknowledgment()
-> Result<()> {
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn request(socket: &mut tokio::net::TcpStream) -> Result<JournalBatch> {
        let mut bytes = vec![];
        let mut buffer = [0u8; 4096];
        let header = loop {
            if let Some(p) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                break p + 4;
            }
            ensure!(bytes.len() <= 16384, "synthetic header bound");
            let count = socket.read(&mut buffer).await?;
            ensure!(count > 0, "synthetic request interrupted");
            bytes.extend_from_slice(&buffer[..count]);
        };
        let length: usize = std::str::from_utf8(&bytes[..header])?
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
            .context("synthetic request content length")?
            .1
            .trim()
            .parse()?;
        ensure!(length <= edda_journal_protocol::MAX_BATCH_BYTES);
        while bytes.len() < header + length {
            let count = socket.read(&mut buffer).await?;
            ensure!(count > 0, "synthetic body interrupted");
            bytes.extend_from_slice(&buffer[..count]);
            ensure!(bytes.len() <= header + length);
        }
        Ok(serde_json::from_slice(&bytes[header..header + length])?)
    }
    let f = Fixture::new()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let server = format!("http://{}", listener.local_addr()?);
    let calls = Arc::new(Mutex::new(Vec::<JournalBatch>::new()));
    let recorded = calls.clone();
    let second = Arc::new(tokio::sync::Notify::new());
    let ready = second.clone();
    let _server = Server(tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let first_batch = request(&mut first).await.unwrap();
        recorded.lock().unwrap().push(first_batch);
        first
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 128\r\nConnection: close\r\n\r\n{")
            .await
            .unwrap();
        first.shutdown().await.unwrap();
        drop(first);
        let (mut pending, _) = listener.accept().await.unwrap();
        let second_batch = request(&mut pending).await.unwrap();
        recorded.lock().unwrap().push(second_batch);
        ready.notify_one();
        // Deliberately withhold the entire second response. The collector must
        // stop through cancellation rather than waiting for its 30-second timeout.
        let mut byte = [0u8; 1];
        let _ = pending.read(&mut byte).await;
    }));
    let mut command = f.collector_command(&server);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn()?;
    tokio::time::timeout(std::time::Duration::from_secs(5), second.notified())
        .await
        .context("collector did not retry interrupted receipt")?;
    let pid = i32::try_from(child.id().context("owned child missing")?)?;
    ensure!(unsafe { libc::kill(pid, libc::SIGINT) } == 0);
    let output = tokio::time::timeout(std::time::Duration::from_secs(3), child.wait_with_output())
        .await
        .context("collector did not cancel active request")??;
    ensure!(output.status.success());
    let logs = String::from_utf8(output.stderr)?;
    ensure!(logs.contains("receipt unavailable; pending lines retained"));
    ensure!(!logs.contains(PRIVATE_LINE) && !logs.contains(TOKEN));
    {
        let calls = calls.lock().unwrap();
        ensure!(calls.len() == 2 && calls[0].records == calls[1].records);
        ensure!(calls[0].stream_id == calls[1].stream_id);
    }
    let output = f.admin().arg("status").output()?;
    ensure!(output.status.success());
    let status: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(status["pending_records"] == 2 && status["blocked"] == false);
    Ok(())
}
