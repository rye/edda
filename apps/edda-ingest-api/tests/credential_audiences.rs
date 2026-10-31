//! Real startup and HTTP audience proof with private, distinct synthetic files.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_journal_protocol::{JournalBatch, JournalRecord, event_id};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

const COLLECTOR: &str = "synthetic-collector-only-process-token";
const READER: &str = "synthetic-private-reader-process-token";
const INTEREST: &str = "synthetic-cache-interest-process-token";
const PREVIOUS_COLLECTOR: &str = "synthetic-previous-collector-process-token";
const PREVIOUS_READER: &str = "synthetic-previous-reader-process-token";
const PREVIOUS_INTEREST: &str = "synthetic-previous-interest-process-token";

struct Files(PathBuf);
impl Files {
    fn new() -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let root =
            std::env::temp_dir().join(format!("edda-credential-test-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&root)?;
        let files = Self(root);
        for (name, token) in [
            ("collector", COLLECTOR),
            ("reader", READER),
            ("interest", INTEREST),
        ] {
            files.write(name, token)?;
        }
        Ok(files)
    }
    fn write(&self, name: &str, value: &str) -> Result<()> {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.0.join(name))?
            .write_all(value.as_bytes())?;
        Ok(())
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn command(files: &Files, store: &str, reader: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_edda-ingest-api"));
    command.arg("--no-config");
    command
        .args(["--bind", "127.0.0.1:0", "--data-dir"])
        .arg(files.0.join(store))
        .args([
            "--collector-id",
            "synthetic",
            "--commander-id",
            "synthetic",
            "--token-file",
        ])
        .arg(files.0.join("collector"));
    if let Some(reader) = reader {
        command.arg("--reader-token-file").arg(files.0.join(reader));
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
fn no_secret(line: &str) -> bool {
    ![
        COLLECTOR,
        READER,
        INTEREST,
        PREVIOUS_COLLECTOR,
        PREVIOUS_READER,
        PREVIOUS_INTEREST,
    ]
    .iter()
    .any(|secret| line.contains(secret))
}

#[tokio::test]
async fn credential_overlap_expires_old_requests_and_sse_without_resetting_enrollment() -> Result<()>
{
    use std::time::{SystemTime, UNIX_EPOCH};
    let files = Files::new()?;
    for (name, value) in [
        ("previous-collector", PREVIOUS_COLLECTOR),
        ("previous-reader", PREVIOUS_READER),
        ("previous-interest", PREVIOUS_INTEREST),
    ] {
        files.write(name, value)?;
    }
    let until = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 10;
    files.write(
        "overlap",
        &json!({"version":1,
        "collector":{"token_file":files.0.join("previous-collector"),"valid_until_unix":until},
        "reader":{"token_file":files.0.join("previous-reader"),"valid_until_unix":until},
        "interest":{"token_file":files.0.join("previous-interest"),"valid_until_unix":until}})
        .to_string(),
    )?;
    let mut launch = command(&files, "overlap-state", Some("reader"));
    launch
        .arg("--interest-token-file")
        .arg(files.0.join("interest"))
        .arg("--credential-overlap-file")
        .arg(files.0.join("overlap"));
    let service = Running::start(launch).await?;
    let http = client()?;
    let first = batch();
    let receipt: Value = http
        .post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(PREVIOUS_COLLECTOR)
        .json(&first)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(receipt["accepted"].as_array().is_some_and(|v| v.len() == 1));
    for (token, path) in [
        (PREVIOUS_READER, "/v1/commander/context"),
        (READER, "/v1/commander/context"),
        (PREVIOUS_INTEREST, "/internal/v1/commander-interest"),
        (INTEREST, "/internal/v1/commander-interest"),
    ] {
        ensure!(
            http.get(format!("{}{path}", service.base))
                .bearer_auth(token)
                .send()
                .await?
                .status()
                .is_success()
        );
    }
    for (token, path) in [
        (PREVIOUS_COLLECTOR, "/v1/commander/context"),
        (PREVIOUS_INTEREST, "/v1/commander/context"),
        (PREVIOUS_READER, "/internal/v1/commander-interest"),
    ] {
        ensure!(
            http.get(format!("{}{path}", service.base))
                .bearer_auth(token)
                .send()
                .await?
                .status()
                == 401
        );
    }
    ensure!(
        http.post(format!("{}/v1/collector/events", service.base))
            .bearer_auth(PREVIOUS_READER)
            .json(&first)
            .send()
            .await?
            .status()
            == 401
    );
    let streaming = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut old = streaming
        .get(format!("{}/v1/commander/events", service.base))
        .bearer_auth(PREVIOUS_READER)
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        old.chunk().await?.is_some(),
        "old reader did not establish an SSE subscription"
    );
    let mut current = streaming
        .get(format!("{}/v1/commander/events", service.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?;
    ensure!(current.chunk().await?.is_some());
    tokio::time::timeout(Duration::from_secs(12), async {
        let mut bytes = 0;
        while let Some(chunk) = old.chunk().await? {
            bytes += chunk.len();
            ensure!(bytes <= 1048576);
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("previous reader SSE did not close at its credential deadline")??;
    let raw_line =
        "{\"event\":\"Materials\",\"Raw\":[{\"Name\":\"iron\",\"Count\":9}]}\n".to_owned();
    let offset = first.records[0].raw_line.len() as u64;
    let mut second = batch();
    second.batch_id = "rotation-follow-up".into();
    second.records = vec![JournalRecord {
        sequence: 2,
        file_id: "synthetic-file".into(),
        byte_offset: offset,
        event_id: event_id("synthetic-file", offset, &raw_line),
        raw_line,
    }];
    ensure!(
        http.post(format!("{}/v1/collector/events", service.base))
            .bearer_auth(PREVIOUS_COLLECTOR)
            .json(&second)
            .send()
            .await?
            .status()
            == 401
    );
    for (token, path) in [
        (PREVIOUS_READER, "/v1/commander/context"),
        (PREVIOUS_INTEREST, "/internal/v1/commander-interest"),
    ] {
        ensure!(
            http.get(format!("{}{path}", service.base))
                .bearer_auth(token)
                .send()
                .await?
                .status()
                == 401
        );
    }
    let context: Value = http
        .get(format!("{}/v1/commander/context", service.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        context["processed_through"] == 1,
        "expired collector changed the durable prefix"
    );
    let receipt: Value = http
        .post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&second)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        receipt["accepted"].as_array().is_some_and(|v| v.len() == 1)
            && receipt["processed_through"] == 2
    );
    let duplicate: Value = http
        .post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&second)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        duplicate["duplicates"]
            .as_array()
            .is_some_and(|v| v.len() == 1)
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut bytes = Vec::new();
        loop {
            let chunk = current
                .chunk()
                .await?
                .context("current reader SSE expired with old credential")?;
            ensure!(bytes.len() + chunk.len() <= 1048576);
            bytes.extend_from_slice(&chunk);
            if String::from_utf8_lossy(&bytes).contains("\"sequence\":2") {
                return Ok::<_, anyhow::Error>(());
            }
        }
    })
    .await??;
    drop(current);
    service.stop().await?;
    for name in ["previous-collector", "previous-reader", "previous-interest"] {
        std::fs::remove_file(files.0.join(name))?;
    }
    let mut launch = command(&files, "overlap-state", Some("reader"));
    launch
        .arg("--interest-token-file")
        .arg(files.0.join("interest"))
        .arg("--credential-overlap-file")
        .arg(files.0.join("overlap"));
    let restarted = Running::start(launch).await?;
    ensure!(
        http.get(format!("{}/v1/commander/context", restarted.base))
            .bearer_auth(PREVIOUS_READER)
            .send()
            .await?
            .status()
            == 401,
        "restart revived an expired previous credential"
    );
    let inventory: Value = http
        .get(format!("{}/v1/commander/inventory", restarted.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(inventory["processed_through"] == "2" && inventory["materials"]["Raw"]["iron"] == 9);
    restarted.stop().await?;
    Ok(())
}

#[tokio::test]
async fn credential_overlap_configuration_refuses_aliases_and_disabled_scope_before_state_creation()
-> Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let files = Files::new()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let entry =
        |name: &str, until: u64| json!({"token_file":files.0.join(name),"valid_until_unix":until});
    for (index, document) in [
        json!({"version":1,"collector":entry("reader",now+60)}),
        json!({"version":1,"interest":entry("interest",now+60)}),
        json!({"version":1,"reader":entry("reader",now+86402)}),
        json!({"version":2,"reader":entry("reader",now+60)}),
        json!({"version":1}),
        json!({"version":1,"collector":entry("interest",now+60),"reader":entry("interest",now+60)}),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("overlap-invalid-{index}");
        files.write(&name, &document.to_string())?;
        let state = format!("refused-{index}");
        let mut launch = command(&files, &state, Some("reader"));
        launch
            .arg("--credential-overlap-file")
            .arg(files.0.join(&name));
        let output = launch.output().await?;
        ensure!(!output.status.success() && !files.0.join(state).exists());
        ensure!(no_secret(&String::from_utf8_lossy(&output.stderr)));
    }
    files.write(
        "overlap-shared",
        &json!({"version":1,"collector":entry("interest",now+60)}).to_string(),
    )?;
    let mut launch = command(&files, "refused-shared", None);
    launch
        .arg("--allow-shared-credentials-for-development")
        .arg("--credential-overlap-file")
        .arg(files.0.join("overlap-shared"));
    let output = launch.output().await?;
    ensure!(!output.status.success() && !files.0.join("refused-shared").exists());
    ensure!(no_secret(&String::from_utf8_lossy(&output.stderr)));
    Ok(())
}
struct Running {
    child: Child,
    logs: Option<tokio::task::JoinHandle<Result<()>>>,
    base: String,
    legacy: bool,
}
impl Running {
    async fn start(mut command: Command) -> Result<Self> {
        let mut child = command.spawn()?;
        let mut lines =
            BufReader::new(child.stderr.take().context("missing synthetic stderr")?).lines();
        let mut legacy = false;
        let address = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(line) = lines.next_line().await? {
                ensure!(no_secret(&line), "service logged an audience credential");
                if line == "journal_credentials legacy_shared_development=true" {
                    legacy = true;
                }
                if let Some(rest) = line.strip_prefix("Edda journal prototype listening on ") {
                    return Ok::<_, anyhow::Error>(
                        rest.split_whitespace()
                            .next()
                            .context("missing bound address")?
                            .to_owned(),
                    );
                }
            }
            anyhow::bail!("synthetic service exited before startup")
        })
        .await??;
        let logs = tokio::spawn(async move {
            while let Some(line) = lines.next_line().await? {
                ensure!(no_secret(&line), "service logged an audience credential");
            }
            Ok(())
        });
        Ok(Self {
            child,
            logs: Some(logs),
            base: format!("http://{address}"),
            legacy,
        })
    }
    async fn stop(mut self) -> Result<()> {
        let pid = i32::try_from(self.child.id().context("test child already exited")?)?;
        ensure!(
            unsafe { libc::kill(pid, libc::SIGINT) } == 0,
            "failed to stop test-owned service"
        );
        ensure!(
            tokio::time::timeout(Duration::from_secs(8), self.child.wait())
                .await??
                .success(),
            "synthetic service failed graceful shutdown"
        );
        if let Some(logs) = self.logs.take() {
            tokio::time::timeout(Duration::from_secs(2), logs).await???;
        }
        Ok(())
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(logs) = self.logs.take() {
            logs.abort();
        }
    }
}
fn batch() -> JournalBatch {
    let raw_line="{\"event\":\"Location\",\"StarSystem\":\"Synthetic Private\",\"SystemAddress\":42,\"StarPos\":[1,2,3]}\n".to_owned();
    JournalBatch {
        schema_version: 1,
        collector_id: "synthetic".into(),
        stream_id: "synthetic-stream".into(),
        batch_id: "synthetic-batch".into(),
        records: vec![JournalRecord {
            sequence: 1,
            file_id: "synthetic-file".into(),
            byte_offset: 0,
            event_id: event_id("synthetic-file", 0, &raw_line),
            raw_line,
        }],
    }
}
fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}
async fn rejected(mut command: Command, store: &Path) -> Result<()> {
    let output = tokio::time::timeout(Duration::from_secs(8), command.output()).await??;
    ensure!(
        !output.status.success(),
        "unsafe credential configuration started"
    );
    ensure!(
        no_secret(&String::from_utf8_lossy(&output.stderr)),
        "startup error logged an audience credential"
    );
    ensure!(
        !store.exists(),
        "unsafe credential startup opened the raw store"
    );
    Ok(())
}

#[tokio::test]
async fn startup_refuses_missing_shared_reused_interest_and_remote_legacy_credentials() -> Result<()>
{
    let files = Files::new()?;
    rejected(command(&files, "missing", None), &files.0.join("missing")).await?;
    rejected(
        command(&files, "shared", Some("collector")),
        &files.0.join("shared"),
    )
    .await?;
    for name in ["collector", "reader"] {
        let store = format!("reused-{name}-store");
        let mut reuse = command(&files, &store, Some("reader"));
        reuse.arg("--interest-token-file").arg(files.0.join(name));
        rejected(reuse, &files.0.join(store)).await?;
    }
    // Replace the one generated bind argument; the child still never binds.
    let mut remote = Command::new(env!("CARGO_BIN_EXE_edda-ingest-api"));
    remote.arg("--no-config");
    remote
        .args([
            "--bind",
            "0.0.0.0:0",
            "--collector-id",
            "synthetic",
            "--data-dir",
        ])
        .arg(files.0.join("remote"))
        .arg("--token-file")
        .arg(files.0.join("collector"))
        .arg("--allow-shared-credentials-for-development")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    rejected(remote, &files.0.join("remote")).await?;
    files.write("oversized", &"x".repeat(4097))?;
    rejected(
        command(&files, "oversized-store", Some("oversized")),
        &files.0.join("oversized-store"),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn real_process_keeps_transport_private_reader_and_minimum_interest_disjoint() -> Result<()> {
    let files = Files::new()?;
    let mut configuration = command(&files, "server", Some("reader"));
    configuration
        .arg("--interest-token-file")
        .arg(files.0.join("interest"));
    let service = Running::start(configuration).await?;
    ensure!(!service.legacy);
    let http = client()?;
    for token in [READER, INTEREST] {
        let denied = http
            .post(format!("{}/v1/collector/events", service.base))
            .bearer_auth(token)
            .json(&batch())
            .send()
            .await?;
        ensure!(denied.status() == reqwest::StatusCode::UNAUTHORIZED);
    }
    let receipt: Value = http
        .post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&batch())
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(receipt["received_through"] == 1 && receipt["accepted"].as_array().unwrap().len() == 1);
    for path in [
        "/v1/commander/context",
        "/v1/commander/inventory",
        "/v1/commander/body-context",
        "/v1/commander/opportunities",
        "/v1/commander/events",
    ] {
        for (token, expected) in [
            (COLLECTOR, reqwest::StatusCode::UNAUTHORIZED),
            (INTEREST, reqwest::StatusCode::UNAUTHORIZED),
            (READER, reqwest::StatusCode::OK),
        ] {
            let response = http
                .get(format!("{}{path}", service.base))
                .bearer_auth(token)
                .send()
                .await?;
            ensure!(
                response.status() == expected,
                "wrong audience status at {path}"
            );
            drop(response); // Do not keep a live SSE body open during shutdown.
        }
    }
    for (token, expected) in [
        (COLLECTOR, reqwest::StatusCode::UNAUTHORIZED),
        (READER, reqwest::StatusCode::UNAUTHORIZED),
        (INTEREST, reqwest::StatusCode::OK),
    ] {
        let response = http
            .get(format!("{}/internal/v1/commander-interest", service.base))
            .bearer_auth(token)
            .send()
            .await?;
        ensure!(response.status() == expected);
        if response.status().is_success() {
            let value: Value = response.json().await?;
            ensure!(
                value["confirmed_position"] == json!({"x":1.0,"y":2.0,"z":3.0})
                    && !value.to_string().contains("Synthetic Private")
            );
        }
    }
    let context: Value = http
        .get(format!("{}/v1/commander/context", service.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        context["confirmed_location"]["system_address"] == "42"
            && context["processed_through"] == 1
    );
    let duplicate: Value = http
        .post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&batch())
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        duplicate["duplicates"].as_array().unwrap().len() == 1,
        "credential split changed durable retry identities"
    );
    service.stop().await?;
    // Restart with the same three files and raw store; authority and audience
    // boundaries survive without resetting the collector or replaying a delta.
    let mut configuration = command(&files, "server", Some("reader"));
    configuration
        .arg("--interest-token-file")
        .arg(files.0.join("interest"));
    let restarted = Running::start(configuration).await?;
    let context: Value = http
        .get(format!("{}/v1/commander/context", restarted.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(context["processed_through"] == 1);
    restarted.stop().await?;
    Ok(())
}

#[tokio::test]
async fn shared_audience_requires_explicit_loopback_compatibility_and_interest_stays_independent()
-> Result<()> {
    let files = Files::new()?;
    let mut configuration = command(&files, "legacy", None);
    configuration
        .arg("--allow-shared-credentials-for-development")
        .arg("--interest-token-file")
        .arg(files.0.join("interest"));
    let service = Running::start(configuration).await?;
    ensure!(service.legacy);
    let http = client()?;
    ensure!(
        http.get(format!("{}/v1/commander/context", service.base))
            .bearer_auth(COLLECTOR)
            .send()
            .await?
            .status()
            .is_success()
    );
    ensure!(
        http.get(format!("{}/internal/v1/commander-interest", service.base))
            .bearer_auth(COLLECTOR)
            .send()
            .await?
            .status()
            == reqwest::StatusCode::UNAUTHORIZED
    );
    service.stop().await?;
    Ok(())
}

#[tokio::test]
async fn inventory_categories_keep_source_receipt_and_unknown_evidence_across_restart() -> Result<()>
{
    let files = Files::new()?;
    let service = Running::start(command(&files, "inventory", Some("reader"))).await?;
    let http = client()?;
    let record = |sequence, event: Value| {
        let raw_line = format!("{event}\n");
        JournalRecord {
            sequence,
            file_id: "synthetic-inventory-file".into(),
            byte_offset: sequence * 4096,
            event_id: event_id("synthetic-inventory-file", sequence * 4096, &raw_line),
            raw_line,
        }
    };
    let mut input = batch();
    input.records = vec![
        record(
            1,
            json!({"event":"Materials","timestamp":"2000-01-01T00:00:00Z",
            "Raw":[{"Name":"polonium","Count":7}],"Encoded":[]}),
        ),
        record(
            2,
            json!({"event":"MaterialCollected","timestamp":"2026-10-25T00:00:00Z",
            "Category":"Encoded","Name":"dataminedwake","Count":1}),
        ),
    ];
    http.post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&input)
        .send()
        .await?
        .error_for_status()?;
    let read = |base: String| {
        let http = http.clone();
        async move {
            Ok::<Value, anyhow::Error>(
                http.get(format!("{base}/v1/commander/inventory"))
                    .bearer_auth(READER)
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?,
            )
        }
    };
    let first = read(service.base.clone()).await?;
    ensure!(
        first["schema_version"] == 2
            && first["materials"]["Raw"]["polonium"] == 7
            && first["observed_at"] == "2026-10-25T00:00:00Z"
            && first["observed_at_scope"]
                == "latest_inventory_event_across_categories_legacy_field"
    );
    let raw = &first["category_status"]["Raw"];
    ensure!(
        raw["evidence"]["version"] == 1
            && raw["evidence"]["observed_at"] == "2000-01-01T00:00:00Z"
            && raw["evidence"]["sequence"] == "1"
            && raw["confidence"] == "complete_applied_prefix"
            && raw["source_age_seconds"].as_u64().unwrap()
                > raw["receipt_age_seconds"].as_u64().unwrap()
            && raw["stale"].is_null()
            && first["freshness_policy"].is_null()
    );
    ensure!(first["category_status"]["Encoded"]["evidence"]["sequence"] == "2");
    input.batch_id = "synthetic-missing-source-time".into();
    input.records = vec![record(
        3,
        json!({"event":"MaterialCollected",
        "Category":"Manufactured","Name":"chemicalprocessors","Count":1}),
    )];
    http.post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&input)
        .send()
        .await?
        .error_for_status()?;
    let before = read(service.base.clone()).await?;
    let manufactured = &before["category_status"]["Manufactured"];
    ensure!(
        manufactured["evidence"]["observed_at"].is_null()
            && manufactured["evidence"]["received_at_unix"].is_u64()
            && manufactured["source_age_status"] == "unknown"
            && manufactured["source_age_seconds"].is_null()
            && manufactured["receipt_age_status"] == "known"
            && manufactured["confidence"] == "incomplete"
    );
    // Retrying the same raw identity cannot manufacture a new receipt time.
    let duplicate: Value = http
        .post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&input)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(duplicate["duplicates"].as_array().unwrap().len() == 1);
    service.stop().await?;
    let restarted = Running::start(command(&files, "inventory", Some("reader"))).await?;
    let after = read(restarted.base.clone()).await?;
    ensure!(
        after["materials"] == before["materials"]
            && after["category_complete"] == before["category_complete"]
    );
    for category in ["Raw", "Manufactured", "Encoded"] {
        ensure!(
            after["category_status"][category]["evidence"]
                == before["category_status"][category]["evidence"],
            "restart changed category observation or original receipt"
        );
    }
    restarted.stop().await?;
    Ok(())
}

#[tokio::test]
async fn private_context_and_body_reads_keep_invalid_source_time_unknown() -> Result<()> {
    let files = Files::new()?;
    let service = Running::start(command(&files, "read-time", Some("reader"))).await?;
    let http = client()?;
    let mut input = batch();
    input.records = [
        json!({"event":"Location","SystemAddress":18446744073709551615u64,"StarPos":[-1,2,3],"timestamp":"invalid-source-time"}),
        json!({"event":"Scan","SystemAddress":18446744073709551615u64,"BodyID":9007199254740993u64,"Landable":false,"timestamp":"invalid-source-time"}),
        json!({"event":"ApproachBody","SystemAddress":18446744073709551615u64,"BodyID":9007199254740993u64,"timestamp":"invalid-source-time"}),
    ].into_iter().enumerate().map(|(n, event)| {
        let sequence = n as u64 + 1;
        let raw_line = format!("{event}\n");
        JournalRecord {sequence,file_id:"synthetic-read-time".into(),byte_offset:sequence * 4096,
            event_id:event_id("synthetic-read-time",sequence * 4096,&raw_line),raw_line}
    }).collect();
    http.post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&input)
        .send()
        .await?
        .error_for_status()?;
    let context: Value = http
        .get(format!("{}/v1/commander/context", service.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        context["confirmed_location"]["observed_at"].is_null(),
        "invalid private location source time was reported as an observation timestamp"
    );
    ensure!(
        context["schema_version"] == 2
            && context["confirmed_location"]["observation"]["source_time_status"] == "invalid"
            && context["confirmed_location"]["observation"]["source_age_status"] == "unknown"
            && context["confirmed_location"]["observation"]["receipt_age_status"] == "known"
            && context["confirmed_location"]["system_address"] == "18446744073709551615"
            && context["confirmed_location"]["observation"]["stale"].is_null()
    );
    let body: Value = http
        .get(format!("{}/v1/commander/body-context", service.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        body["current_body"]["evidence"]["observed_at"].is_null(),
        "invalid private body source time was reported as an observation timestamp"
    );
    ensure!(
        body["schema_version"] == 2
            && body["current_body"]["identity"]
                == json!({"version":1,"system_address":"18446744073709551615","body_id":"9007199254740993"})
            && body["current_body"]["dossier"]["identity"] == body["current_body"]["identity"]
            && body["current_body"]["evidence"]["observation"]["source_time_status"] == "invalid"
            && body["current_body"]["evidence"]["observation"]["received_at_unix"]
                .as_u64()
                .is_some_and(|time| time > 0)
            && body["current_body"]["evidence"]["observation"]["receipt_age_status"] == "known"
            && body["current_body"]["dossier"]["scan"]["landable"] == false
    );
    let legacy_id = body["current_body"]["body_id"]
        .as_u64()
        .context("legacy numeric body ID missing")?;
    ensure!(
        legacy_id == 9007199254740993 && legacy_id as f64 as u64 != legacy_id,
        "fixture did not cross the numeric consumer precision boundary"
    );
    service.stop().await?;
    let restarted = Running::start(command(&files, "read-time", Some("reader"))).await?;
    let after: Value = http
        .get(format!("{}/v1/commander/body-context", restarted.base))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    for pointer in [
        "/system/evidence/observation",
        "/current_body/evidence/observation",
        "/current_body/dossier/scan/evidence/observation",
        "/last_scanned_body/evidence/observation",
    ] {
        let old = body
            .pointer(pointer)
            .context("missing original body evidence")?;
        let new = after
            .pointer(pointer)
            .context("missing restarted body evidence")?;
        ensure!(
            new["received_at_unix"] == old["received_at_unix"]
                && new["sequence"] == old["sequence"]
                && new["observed_at"] == old["observed_at"],
            "filesystem restart changed original per-event body receipt"
        );
    }
    restarted.stop().await?;
    Ok(())
}

#[tokio::test]
async fn configured_source_freshness_is_per_evidence_and_does_not_change_retained_counts()
-> Result<()> {
    let files = Files::new()?;
    let mut invalid = command(&files, "bad-freshness", Some("reader"));
    invalid.args(["--private-source-max-age-seconds", "0"]);
    ensure!(!invalid.output().await?.status.success());
    ensure!(!files.0.join("bad-freshness").exists());
    let mut launch = command(&files, "freshness", Some("reader"));
    launch.args([
        "--journal-parser-version",
        "3",
        "--private-source-max-age-seconds",
        "60",
    ]);
    let service = Running::start(launch).await?;
    let http = client()?;
    let mut input = batch();
    input.records = [
        json!({"event":"Location","SystemAddress":10,"StarPos":[-1,2,3],"timestamp":"2000-01-01T00:00:00Z"}),
        json!({"event":"Materials","Raw":[{"Name":"iron","Count":9}],"timestamp":"2000-01-01T00:00:00Z"}),
        json!({"event":"Materials","Encoded":[],"timestamp":"2999-01-01T00:00:00Z"}),
        json!({"event":"Scan","BodyID":7,"Landable":false}),
        json!({"event":"ApproachBody","BodyID":7,"timestamp":"2000-01-01T00:00:00Z"}),
        json!({"event":"FSSBodySignals","BodyID":7,"Signals":[],"timestamp":"2999-01-01T00:00:00Z"}),
    ].into_iter().enumerate().map(|(n,event)| {
        let sequence=n as u64+1;
        let raw_line=format!("{event}\n");
        JournalRecord {sequence,file_id:"source-freshness".into(),byte_offset:sequence*4096,
            event_id:event_id("source-freshness",sequence*4096,&raw_line),raw_line}
    }).collect();
    http.post(format!("{}/v1/collector/events", service.base))
        .bearer_auth(COLLECTOR)
        .json(&input)
        .send()
        .await?
        .error_for_status()?;
    let read = async |base: &str, path: &str| -> Result<Value> {
        Ok(http
            .get(format!("{base}/v1/commander/{path}"))
            .bearer_auth(READER)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    };
    let context = read(&service.base, "context").await?;
    ensure!(
        context["freshness_policy"]["max_age_seconds"] == 60
            && context["stale"] == true
            && context["confirmed_location"]["observation"]["receipt_age_status"] == "known"
    );
    let inventory = read(&service.base, "inventory").await?;
    ensure!(
        inventory["category_status"]["Raw"]["stale"] == true
            && inventory["category_status"]["Raw"]["complete"] == true
            && inventory["category_status"]["Encoded"]["source_age_status"] == "future_timestamp"
            && inventory["category_status"]["Encoded"]["stale"].is_null()
            && inventory["category_status"]["Manufactured"]["stale"].is_null()
            && inventory["stale"].is_null()
            && inventory["materials"]["Raw"]["iron"] == 9
    );
    let body = read(&service.base, "body-context").await?;
    ensure!(body["current_body"]["evidence"]["observation"]["stale"] == true
        && body["current_body"]["dossier"]["scan"]["evidence"]["observation"]["stale"].is_null()
        && body["current_body"]["dossier"]["signal_reports"][0]["evidence"]["observation"]["source_age_status"] == "future_timestamp"
        && body["current_body"]["dossier"]["signal_reports"][0]["evidence"]["observation"]["stale"].is_null()
        && body["stale"].is_null());
    service.stop().await?;
    let mut launch = command(&files, "freshness", Some("reader"));
    launch.args(["--journal-parser-version", "3"]);
    let restarted = Running::start(launch).await?;
    let after = read(&restarted.base, "inventory").await?;
    ensure!(
        after["freshness_policy"].is_null()
            && after["category_status"]["Raw"]["stale"].is_null()
            && after["materials"] == inventory["materials"]
            && after["category_complete"] == inventory["category_complete"]
            && after["category_status"]["Raw"]["evidence"]
                == inventory["category_status"]["Raw"]["evidence"]
    );
    restarted.stop().await?;
    Ok(())
}
