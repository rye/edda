#![cfg(unix)]

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::Command,
	time::timeout,
};

// A sparse part this large cannot finish hashing before the signal lands, even
// on a fast runner. Without a stop check between reads, hashing would outlast
// the binary's 30-second shutdown deadline and exit 124 instead of 130.
const BYTES: u64 = 256 * 1024 * 1024 * 1024;
// A hang guard, not a latency bound: the exit status proves the prompt stop.
const WAIT: Duration = Duration::from_secs(300);

fn command(root: &Path) -> Command {
	let mut command = Command::from(eddington::command("galaxy"));
	command
		.arg("--root")
		.arg(root)
		.args(["--disk-reserve-bytes", "1", "--database-volume"])
		.arg(root)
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
	let status = timeout(WAIT, child.wait())
		.await
		.context("waiting for exit after SIGTERM")??;
	assert_eq!(
		status.code(),
		Some(130),
		"124 means hashing ignored the stop"
	);
	assert_eq!(part.metadata()?.len(), BYTES);
	assert!(part.with_extension("part.synced").exists());
	assert!(!part.with_extension("artifact").exists());
	assert!(!part.with_extension("complete.json").exists());
	assert!(!part.with_extension("verified.json").exists());
	Ok(())
}

#[tokio::test]
// Resuming the same bytes without a download is covered deterministically by
// `download::tests::interrupted_download_hash_keeps_part_and_resumes_without_download`;
// rehashing this sparse part here would take minutes.
async fn catch_up_sigterm_stops_hashing_and_keeps_the_part() -> Result<()> {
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
	assert!(!root.join("catch-up-state.json").exists());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit loopback HTTP and isolated PostgreSQL maintenance fixture"]
async fn maintain_sigterm_stops_hashing_a_downloaded_part() -> Result<()> {
	let pg = edd_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy_store::install(&mut db).await?;
	let options = database.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	let temp = tempfile::tempdir()?;
	let root = temp.path();
	success(command(root).arg("init")).await?;
	success(command(root).args(["configure-scope", "--all"])).await?;
	let anchor = root.join("anchor.json");
	fs::write(
		&anchor,
		r#"{"url":"https://example.invalid/full","bytes":1,"sha256":null,"etag":"\"pin\"","encoding":"gzip","kind":"full","coverage_start":"1970-01-01T00:00:00Z","coverage_end":"1970-01-01T00:00:00Z"}"#,
	)?;
	success(
		command(root)
			.args(["configure-budget", "--disk-floor-only", "--manifest"])
			.arg(anchor),
	)
	.await?;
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
	maintain
		.args(["--database-url", url.as_str()])
		.env_remove("PGOPTIONS");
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
