#![cfg(unix)]

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::Command,
	time::timeout,
};

const BYTES: u64 = 64 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(120);

fn command(root: &Path) -> Command {
	let mut command = Command::new(env!("CARGO_BIN_EXE_edda-galaxy-sync"));
	command
		.arg("--root")
		.arg(root)
		.args(["--disk-reserve-bytes", "0"])
		.env_remove("DATABASE_URL")
		.kill_on_drop(true);
	command
}

async fn success(command: &mut Command) -> Result<()> {
	let output = timeout(WAIT, command.output())
		.await
		.with_context(|| format!("waiting for {command:?}"))??;
	ensure!(
		output.status.success(),
		"{}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(())
}

fn seed_part(root: &Path, manifest: &str) -> Result<std::path::PathBuf> {
	let id = format!("{:x}", Sha256::digest(manifest));
	let part = root.join("artifacts").join(format!("{id}.part"));
	let file = fs::File::create(&part)?;
	file.set_len(BYTES)?;
	file.sync_all()?;
	fs::write(part.with_extension("part.synced"), BYTES.to_string())?;
	Ok(part)
}

async fn interrupt_hash(command: &mut Command, part: &Path) -> Result<()> {
	let mut child = command.stderr(Stdio::piped()).spawn()?;
	let mut lines = BufReader::new(child.stderr.take().context("child stderr")?).lines();
	timeout(WAIT, async {
		let mut last_line = String::new();
		while let Some(line) = lines.next_line().await? {
			if line.contains("Verifying downloaded artifact SHA256") {
				return Ok(());
			}
			last_line = line;
		}
		anyhow::bail!("command exited before hashing: {last_line}")
	})
	.await
	.context("waiting for the downloaded artifact hash to start")??;

	// SAFETY: the PID belongs to the test's child, which has reached its hash worker.
	let pid = libc::pid_t::try_from(child.id().context("child PID")?)?;
	ensure!(
		unsafe { libc::kill(pid, libc::SIGTERM) } == 0,
		"send SIGTERM"
	);
	let status = timeout(Duration::from_secs(3), child.wait())
		.await
		.context("waiting for prompt exit after SIGTERM")??;
	assert_eq!(status.code(), Some(130));
	assert_eq!(part.metadata()?.len(), BYTES);
	assert!(part.with_extension("part.synced").exists());
	assert!(!part.with_extension("artifact").exists());
	assert!(!part.with_extension("complete.json").exists());
	assert!(!part.with_extension("verified.json").exists());
	Ok(())
}

#[tokio::test]
async fn catch_up_sigterm_stops_hash_and_download_reuses_the_part() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("sync");
	success(command(&root).arg("init")).await?;

	// Catch-up requires a capture owner. Only the fixture lock and state are needed.
	let capture = fs::File::create(root.join("capture.lock"))?;
	fs2::FileExt::try_lock_exclusive(&capture)?;
	fs::write(root.join("listener.json"), "{}")?;
	let manifest = format!(
		r#"{{"url":"https://example.invalid/Journal.Scan-fixture.bz2","bytes":{BYTES},"sha256":null,"etag":"\"fixture\"","encoding":"bzip2","kind":"archive","coverage_start":"2026-12-10T00:00:00Z","coverage_end":"2026-12-11T00:00:00Z"}}"#
	);
	let part = seed_part(&root, &manifest)?;
	let list = temp.path().join("manifests.json");
	fs::write(&list, format!("[{manifest}]"))?;
	interrupt_hash(
		command(&root)
			.args([
				"catch-up",
				"--reserve-bytes",
				"0",
				"--from",
				"2026-12-10T00:00:00Z",
				"--until",
				"2026-12-11T00:00:00Z",
			])
			.arg("--manifests")
			.arg(list),
		&part,
	)
	.await?;
	let single = temp.path().join("manifest.json");
	fs::write(&single, &manifest)?;
	success(
		command(&root)
			.args(["download", "--reserve-bytes", "0", "--manifest"])
			.arg(single),
	)
	.await?;
	let receipt: serde_json::Value =
		serde_json::from_reader(fs::File::open(part.with_extension("verified.json"))?)?;
	assert_eq!(
		receipt["sha256"],
		"3b6a07d0d404fab4e23b6d34bc6696a6a312dd92821332385e5af7c01c421351"
	);
	assert_eq!(part.with_extension("artifact").metadata()?.len(), BYTES);
	assert!(!part.exists());
	Ok(())
}

#[tokio::test]
#[ignore = "starts a loopback HTTP fixture for maintenance discovery"]
async fn maintain_sigterm_stops_hashing_a_downloaded_part() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path();
	success(command(root).arg("init")).await?;
	success(command(root).args(["configure-scope", "--all"])).await?;
	let listener = TcpListener::bind("127.0.0.1:0").await?;
	let base = format!("http://{}", listener.local_addr()?);
	let manifest = format!(
		r#"{{"url":"{base}/month","bytes":{BYTES},"sha256":null,"etag":"\"fixture\"","encoding":"gzip","kind":"month","coverage_start":"2026-11-12T04:39:29Z","coverage_end":"2026-12-12T04:39:29Z"}}"#
	);
	let part = seed_part(root, &manifest)?;
	let server = tokio::spawn(async move {
		for _ in 0..3 {
			let (socket, _) = listener.accept().await?;
			let mut socket = BufReader::new(socket);
			let mut line = String::new();
			socket.read_line(&mut line).await?;
			ensure!(line.starts_with("HEAD "), "unexpected request: {line}");
			loop {
				line.clear();
				if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
					break;
				}
			}
			let response = format!(
				"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {BYTES}\r\nETag: \"fixture\"\r\nLast-Modified: Sat, 12 Dec 2026 04:39:29 GMT\r\n\r\n"
			);
			socket.write_all(response.as_bytes()).await?;
		}
		Ok::<_, anyhow::Error>(())
	});
	let mut maintain = command(root);
	maintain.args([
		"maintain",
		"--once",
		"--bootstrap",
		"month",
		"--reserve-bytes",
		"0",
		"--allow-loopback-http",
	]);
	for tier in ["day", "week", "month"] {
		maintain
			.arg(format!("--{tier}-url"))
			.arg(format!("{base}/{tier}"));
	}
	interrupt_hash(&mut maintain, &part).await?;
	timeout(WAIT, server).await???;
	let state: serde_json::Value =
		serde_json::from_reader(fs::File::open(root.join("maintenance.json"))?)?;
	assert!(
		state["error"]
			.as_str()
			.context("maintenance error")?
			.contains("interrupted"),
		"{state}"
	);
	Ok(())
}
