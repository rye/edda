//! Actual optional HTTPS API with distinct synthetic audience files.
#![cfg(unix)]
#[path = "../../../crates/edda-http/tests/support/mod.rs"]
mod certificates;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, process::Stdio, time::Duration};
use tokio::{net::TcpListener, process::Command};
const COLLECTOR: &str = "synthetic-https-api-collector-token-0001";
const READER: &str = "synthetic-https-api-private-reader-token-0002";
#[tokio::test]
async fn https_api_preserves_audience_checks_and_durable_idempotent_receipts() -> Result<()> {
    let certs = certificates::Certificates::new()?;
    certificates::write(&certs.root.join("collector.token"), COLLECTOR.as_bytes())?;
    certificates::write(&certs.root.join("reader.token"), READER.as_bytes())?;
    let reserved = TcpListener::bind("127.0.0.1:0").await?;
    let address = reserved.local_addr()?;
    drop(reserved);
    let mut command = Command::new(env!("CARGO_BIN_EXE_edda-ingest-api"));
    command
        .env_clear()
        .args([
            "--bind",
            &address.to_string(),
            "--collector-id",
            "tls-fixture",
            "--data-dir",
        ])
        .arg(certs.root.join("store"))
        .arg("--token-file")
        .arg(certs.root.join("collector.token"))
        .arg("--reader-token-file")
        .arg(certs.root.join("reader.token"))
        .arg("--tls-cert-file")
        .arg(&certs.cert)
        .arg("--tls-key-file")
        .arg(&certs.key)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(certs.root.join("stderr"))?)
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    let client = certs.client()?;
    let base = format!("https://{address}");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            ensure!(
                child.try_wait()?.is_none(),
                "owned HTTPS API exited before ready"
            );
            if client
                .get(format!("{base}/health/ready"))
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
    ensure!(
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()?
            .get(format!("{base}/health/live"))
            .send()
            .await
            .is_err()
    );
    ensure!(
        client
            .get(format!("{base}/v1/commander/context"))
            .bearer_auth(COLLECTOR)
            .send()
            .await?
            .status()
            == 401
    );
    let raw =
        "{\"event\":\"Location\",\"SystemAddress\":18446744073709551615,\"StarPos\":[-1,2,3]}\r\n";
    let input = json!({"schema_version":1,"collector_id":"tls-fixture","stream_id":"tls-stream","batch_id":"tls-batch",
        "records":[{"sequence":1,"file_id":"tls-file","byte_offset":0,"event_id":edda_journal_protocol::event_id("tls-file",0,raw),"raw_line":raw}]});
    let endpoint = format!("{base}/v1/collector/events");
    ensure!(
        client
            .post(&endpoint)
            .bearer_auth(READER)
            .json(&input)
            .send()
            .await?
            .status()
            == 401
    );
    for (key, count) in [("accepted", 1), ("duplicates", 1)] {
        let receipt: Value = client
            .post(&endpoint)
            .bearer_auth(COLLECTOR)
            .json(&input)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        ensure!(
            receipt[key].as_array().unwrap().len() == count && receipt["received_through"] == 1
        );
    }
    let context: Value = client
        .get(format!("{base}/v1/commander/context"))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(context["confirmed_location"]["system_address"] == u64::MAX.to_string());
    ensure!(unsafe { libc::kill(i32::try_from(child.id().unwrap())?, libc::SIGINT) } == 0);
    ensure!(
        tokio::time::timeout(Duration::from_secs(3), child.wait())
            .await??
            .success()
    );
    let logs = fs::read_to_string(certs.root.join("stderr"))?;
    ensure!(
        logs.len() < 65536
            && !logs.contains(COLLECTOR)
            && !logs.contains(READER)
            && !logs.contains(raw)
    );
    Ok(())
}
