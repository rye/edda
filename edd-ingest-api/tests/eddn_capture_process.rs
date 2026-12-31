//! A second signal ends the API although messages of EDDN still wait.

#![cfg(unix)]

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result, ensure};
use edd_eddn::spool::{Reader, initialize};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::Value;
use std::{
	fs, io::Write, net::SocketAddr, os::unix::fs::OpenOptionsExt, path::Path, process::Stdio,
	time::Duration,
};
use tokio::{
	io::{AsyncBufRead, AsyncBufReadExt, BufReader, Lines},
	process::{Child, Command},
	time,
};
use zeromq::{PubSocket, Socket, SocketSend};

#[tokio::test]
async fn second_signal_abandons_api_capture_backlog() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path().join("spool");
	fs::create_dir(&root)?;
	initialize(&root)?;
	let mut publisher = PubSocket::new();
	let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
	let mut child = spawn_api(dir.path(), &endpoint.to_string())?;
	let mut logs = BufReader::new(
		child
			.stderr
			.take()
			.context("fixture API stderr is unavailable")?,
	)
	.lines();
	let address = listen_address(&mut logs).await?;
	ensure!(address.ip().is_loopback());
	let http = reqwest::Client::builder()
		.no_proxy()
		.timeout(Duration::from_secs(2))
		.build()?;
	let url = format!("http://{address}/health");
	time::timeout(Duration::from_secs(15), async {
		loop {
			let health: Value = http
				.get(&url)
				.send()
				.await?
				.error_for_status()?
				.json()
				.await?;
			if health["eddn_capture"]["connected"] == true {
				return Ok::<_, anyhow::Error>(());
			}
			time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await??;

	// Keep the worker in a SQLite write while input builds up behind it.
	let Reader::Sqlite(db) = Reader::open(&root)? else {
		anyhow::bail!("expected SQLite spool");
	};
	db.execute_batch("BEGIN IMMEDIATE")?;
	let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
	write!(encoder, "{{\"padding\":\"{}\"}}", "x".repeat(512))?;
	let frame = encoder.finish()?;
	// Queue more than the writer can move into one in-flight batch.
	let backlog_bytes = 128 * 1024;
	time::timeout(Duration::from_secs(15), async {
		loop {
			for _ in 0..64 {
				publisher.send(frame.clone().into()).await?;
			}
			let health: Value = http
				.get(&url)
				.send()
				.await?
				.error_for_status()?
				.json()
				.await?;
			if health["eddn_capture"]["channel_depth_bytes"]
				.as_u64()
				.unwrap_or(0)
				> backlog_bytes
			{
				return Ok::<_, anyhow::Error>(());
			}
			time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await??;
	// Transport shutdown confirms that the first signal was observed while the
	// spool writer is blocked.
	edd_test_support::signal(child.id(), libc::SIGTERM)?;
	time::timeout(Duration::from_secs(5), async {
		while tokio::net::TcpStream::connect(address).await.is_ok() {
			time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await?;
	ensure!(
		child.try_wait()?.is_none(),
		"fixture API exited during the drain"
	);
	edd_test_support::signal(child.id(), libc::SIGINT)?;
	// Keep SQLite locked until capture has applied cancellation. Signal
	// delivery alone leaves the writer free to drain once the lock is released.
	time::timeout(Duration::from_secs(5), async {
		while let Some(line) = logs.next_line().await? {
			if line == "warning: EDDN capture stops without waiting until everything it received is stored: second operator interrupt" {
				return Ok(());
			}
		}
		anyhow::bail!("fixture API exited before cancelling capture drain")
	})
	.await??;
	db.execute_batch("ROLLBACK")?;
	assert!(
		time::timeout(Duration::from_secs(5), child.wait())
			.await??
			.success()
	);
	let events = fs::read_to_string(root.join("capture-events.jsonl"))?;
	assert_abandoned_backlog(&events)
}

fn assert_abandoned_backlog(events: &str) -> Result<()> {
	assert!(
		events
			.lines()
			.any(|line| line.contains("capture_failed")
				&& line.contains("second operator interrupt")),
		"{events}"
	);
	let loss = events
		.lines()
		.map(serde_json::from_str::<Value>)
		.collect::<serde_json::Result<Vec<_>>>()?
		.into_iter()
		.find(|event| {
			event["kind"] == "capture_loss"
				&& event["detail"]
					.as_str()
					.is_some_and(|detail| detail.starts_with("abandoned at shutdown: "))
		})
		.with_context(|| format!("missing shutdown loss event: {events}"))?;
	let detail = loss["detail"].as_str().context("missing loss detail")?;
	// How many messages were waiting, and their bytes.
	for unit in [" received messages", " bytes)"] {
		let count = detail
			.split_once(unit)
			.and_then(|(before, _)| before.rsplit([' ', '(']).next())
			.with_context(|| format!("missing the number of{unit} in {detail}"))?
			.parse::<usize>()?;
		assert!(count > 0, "{detail}");
	}
	assert!(!events.contains("capture_stop"), "{events}");
	Ok(())
}

fn spawn_api(dir: &Path, endpoint: &str) -> Result<Child> {
	for (file, value) in [
		(
			"collector.token",
			b"fixture-collector-credential".as_slice(),
		),
		("reader.token", b"fixture-reader-credential".as_slice()),
	] {
		fs::OpenOptions::new()
			.create_new(true)
			.write(true)
			.mode(0o600)
			.open(dir.join(file))?
			.write_all(value)?;
	}
	let config = dir.join("eddington.toml");
	fs::write(
		&config,
		format!(
			r#"[edd-ingest-api]
bind = "127.0.0.1:0"
data_dir = "data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
[edd-ingest-api.eddn]
endpoint = "{endpoint}"
spool_root = "spool"
reserve_bytes = 0
queue_bytes = 10485760
max_record_bytes = 1024
"#
		),
	)?;
	Ok(Command::from(eddington::command("ingest-api"))
		.arg("--config")
		.arg(config)
		.current_dir(dir)
		.env_remove("DATABASE_URL")
		.env_remove("EDDINGTON_DATABASE_URL")
		.stdin(Stdio::null())
		.stderr(Stdio::piped())
		.kill_on_drop(true)
		.spawn()?)
}

async fn listen_address(logs: &mut Lines<impl AsyncBufRead + Unpin>) -> Result<SocketAddr> {
	time::timeout(Duration::from_secs(15), async {
		while let Some(line) = logs.next_line().await? {
			if let Some((addr, _)) = line
				.strip_prefix("Eddington API listening on ")
				.and_then(|line| line.split_once(' '))
			{
				return Ok::<SocketAddr, anyhow::Error>(addr.parse()?);
			}
		}
		anyhow::bail!("fixture API exited before binding")
	})
	.await?
}
