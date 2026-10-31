//! Actual thin collector over owned TLS. The optional CA does not change OS trust.
#![cfg(unix)]
#[path = "../../../crates/edda-http/tests/support/mod.rs"]
mod certificates;
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use edda_journal_protocol::{BatchReceipt, JournalBatch, SCHEMA_VERSION};
use std::{
    fs,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{process::Command, sync::watch};
const TOKEN: &str = "synthetic-collector-tls-only-token-0001";
const RAW: &str = "{\"event\":\"UnknownTlsFixture\",\"SystemAddress\":18446744073709551615,\"Private\":\"private-raw-tls-fixture\"}\r\n";
async fn receive(
    State(calls): State<Arc<AtomicUsize>>,
    headers: HeaderMap,
    Json(batch): Json<JournalBatch>,
) -> Result<Json<BatchReceipt>, StatusCode> {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        != Some(&format!("Bearer {TOKEN}"))
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    assert_eq!(batch.records.len(), 1);
    assert_eq!(batch.records[0].raw_line, RAW);
    calls.fetch_add(1, Ordering::SeqCst);
    Ok(Json(BatchReceipt {
        schema_version: SCHEMA_VERSION,
        batch_id: batch.batch_id,
        accepted: batch.records.iter().map(|r| r.event_id.clone()).collect(),
        duplicates: vec![],
        rejected: vec![],
        received_through: 1,
        processed_through: 0,
    }))
}
#[tokio::test]
async fn collector_additional_ca_is_explicit_and_preserves_tls_name_checks_and_raw_wire()
-> Result<()> {
    let certs = certificates::Certificates::new()?;
    let journal = certs.root.join("journals");
    fs::create_dir(&journal)?;
    certificates::write(&journal.join("Journal.2026.log"), RAW.as_bytes())?;
    let token = certs.root.join("collector.token");
    certificates::write(&token, TOKEN.as_bytes())?;
    let listener = edda_http::bind(
        "127.0.0.1:0".parse()?,
        edda_http::BindOptions {
            backlog: 16,
            reuse_address_on_unix: true,
        },
    )?;
    let address = listener.local_addr()?;
    let calls = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/v1/collector/events", post(receive))
        .with_state(calls.clone());
    let (stop, shutdown) = watch::channel(false);
    let tls = edda_http::TlsConfig::load(&certs.cert, &certs.key, Duration::from_secs(1))?;
    let server = tokio::spawn(edda_http::serve_transport(
        listener,
        app,
        edda_http::Limits {
            connections: 4,
            header_timeout: Duration::from_secs(1),
            header_buffer_bytes: 32768,
            max_headers: Some(64),
            keep_alive: false,
            connection_lifetime: Some(Duration::from_secs(3)),
            overload_backoff: Duration::from_millis(5),
            shutdown: edda_http::Shutdown::Abort,
        },
        shutdown,
        Some(tls),
    ));
    let run = |name: &str, ca: Option<&std::path::Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_edda-collector"));
        command
            .env_clear()
            .args([
                "--server",
                &format!("https://{address}"),
                "--collector-id",
                "tls-fixture",
                "--journal-dir",
            ])
            .arg(&journal)
            .arg("--state-dir")
            .arg(certs.root.join(name))
            .arg("--token-file")
            .arg(&token)
            .arg("--once")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(ca) = ca {
            command.arg("--ca-file").arg(ca);
        }
        command
    };
    let untrusted =
        tokio::time::timeout(Duration::from_secs(5), run("untrusted", None).output()).await??;
    ensure!(!untrusted.status.success() && calls.load(Ordering::SeqCst) == 0);
    let trusted = tokio::time::timeout(
        Duration::from_secs(5),
        run("trusted", Some(&certs.ca)).output(),
    )
    .await??;
    ensure!(
        trusted.status.success() && calls.load(Ordering::SeqCst) == 1,
        "explicit owned CA did not enable authenticated TLS collection"
    );
    for output in [untrusted, trusted] {
        ensure!(output.stderr.len() < 65536 && output.stdout.len() < 65536);
        let text = String::from_utf8_lossy(&output.stderr);
        ensure!(!text.contains(TOKEN) && !text.contains("private-raw-tls-fixture"));
    }
    stop.send(true)?;
    tokio::time::timeout(Duration::from_secs(2), server).await???;
    Ok(())
}
