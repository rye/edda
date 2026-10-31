//! Actual owned HTTP process: authenticate before upload, finite slow-input slots.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_journal_protocol::{JournalBatch, JournalRecord, event_id};
use serde_json::Value;
use std::{fs, io::Write, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    process::Command,
};
const COLLECTOR: &str = "synthetic-ingress-collector-token-0001";
const READER: &str = "synthetic-ingress-reader-token-0002";
struct Owned(PathBuf);
impl Owned {
    fn new() -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let path = std::env::temp_dir().join(format!("edda-ingress-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let owned = Self(path);
        for (name, token) in [("collector", COLLECTOR), ("reader", READER)] {
            owned.file(name)?.write_all(token.as_bytes())?;
        }
        Ok(owned)
    }
    fn file(&self, name: &str) -> Result<fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        Ok(fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.0.join(name))?)
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
async fn socket_response(socket: TcpStream) -> Result<String> {
    let mut bytes = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(7),
        socket.take(4096).read_to_end(&mut bytes),
    )
    .await??;
    ensure!(
        bytes.len() < 4096,
        "HTTP diagnostic exceeded response bound"
    );
    Ok(String::from_utf8(bytes)?)
}
#[tokio::test]
async fn auth_precedes_body_and_slow_uploads_cannot_fill_the_persistence_queue() -> Result<()> {
    let root = Owned::new()?;
    let reserved = TcpListener::bind("127.0.0.1:0").await?;
    let address = reserved.local_addr()?;
    drop(reserved);
    let base = format!("http://{address}");
    let mut child = Command::new(env!("CARGO_BIN_EXE_edda-ingest-api"))
        .env_clear()
        .args(["--bind", &address.to_string(), "--data-dir"])
        .arg(root.0.join("store"))
        .args(["--collector-id", "synthetic", "--token-file"])
        .arg(root.0.join("collector"))
        .arg("--reader-token-file")
        .arg(root.0.join("reader"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(root.file("stderr")?)
        .kill_on_drop(true)
        .spawn()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            ensure!(
                child.try_wait()?.is_none(),
                "owned API exited before startup"
            );
            if client
                .get(format!("{base}/health/live"))
                .send()
                .await
                .is_ok_and(|r| r.status() == 200)
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    // Never send the declared body. A JSON-first extractor would wait on it.
    for authorization in [
        String::new(),
        format!("Authorization: Bearer {READER}\r\n"),
        format!("Authorization: Bearer {COLLECTOR}\r\nAuthorization: Bearer {READER}\r\n"),
    ] {
        let mut socket = TcpStream::connect(address).await?;
        socket.write_all(format!("POST /v1/collector/events HTTP/1.1\r\nHost: {address}\r\n{authorization}Content-Type: application/json\r\nContent-Length: 4194304\r\n\r\n").as_bytes()).await?;
        let response =
            tokio::time::timeout(Duration::from_secs(1), socket_response(socket)).await??;
        ensure!(
            response.starts_with("HTTP/1.1 401"),
            "unauthorized upload waited for or parsed its body"
        );
    }
    let mut partial = TcpStream::connect(address).await?;
    partial
        .write_all(b"POST /v1/collector/events HTTP/1.1\r\nHost: ")
        .await?;
    let mut uploads = Vec::new();
    for _ in 0..2 {
        let mut socket = TcpStream::connect(address).await?;
        socket.write_all(format!("POST /v1/collector/events HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {COLLECTOR}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{{").as_bytes()).await?;
        uploads.push(socket);
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if client
                .post(format!("{base}/v1/collector/events"))
                .bearer_auth(COLLECTOR)
                .body("{}")
                .header("Content-Type", "application/json")
                .send()
                .await?
                .status()
                == 429
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let context: Value = client
        .get(format!("{base}/v1/commander/context"))
        .bearer_auth(READER)
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        context["received_through"] == 0,
        "slow uploads changed durable progress"
    );
    let first = uploads.pop().unwrap();
    let second = uploads.pop().unwrap();
    let (a, b, c) = tokio::join!(
        socket_response(first),
        socket_response(second),
        socket_response(partial)
    );
    ensure!(
        a?.starts_with("HTTP/1.1 408") && b?.starts_with("HTTP/1.1 408"),
        "incomplete upload did not expire"
    );
    let partial = c?;
    ensure!(
        partial.is_empty() || partial.starts_with("HTTP/1.1 408"),
        "partial headers stayed live or dispatched"
    );
    let raw = "{\"event\":\"Fileheader\"}\n".to_owned();
    let batch = JournalBatch {
        schema_version: 1,
        collector_id: "synthetic".into(),
        stream_id: "synthetic-stream".into(),
        batch_id: "synthetic-ingress-batch".into(),
        records: vec![JournalRecord {
            sequence: 1,
            file_id: "synthetic-file".into(),
            byte_offset: 0,
            event_id: event_id("synthetic-file", 0, &raw),
            raw_line: raw,
        }],
    };
    let response = client
        .post(format!("{base}/v1/collector/events"))
        .bearer_auth(COLLECTOR)
        .json(&batch)
        .send()
        .await?;
    ensure!(response.status() == 200 && response.headers()["cache-control"] == "no-store");
    let receipt: Value = response.json().await?;
    ensure!(
        receipt["received_through"] == 1,
        "upload capacity did not recover"
    );
    child.kill().await?;
    let _ = child.wait().await?;
    let log = fs::read_to_string(root.0.join("stderr"))?;
    ensure!(
        log.len() <= 8192 && !log.contains(COLLECTOR) && !log.contains(READER),
        "unsafe owned diagnostics"
    );
    Ok(())
}
