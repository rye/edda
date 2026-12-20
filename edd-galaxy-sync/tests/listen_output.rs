//! What `listen` prints last. Supervisors read the end of its log to learn that
//! another process blocks the queue, so the wording and its place are fixed.
#![cfg(unix)]

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result};
use edd_eddn::spool::{Reader, initialize};
use flate2::{Compression, write::ZlibEncoder};
use std::{
	fs::{self, Permissions},
	io::Write,
	os::unix::fs::PermissionsExt,
	path::Path,
	process::Stdio,
	time::{Duration, Instant},
};
use tokio::{
	process::{Child, Command},
	time,
};
use zeromq::{PubSocket, Socket, SocketSend};

/// `listen` on the spool in `root`, with its output in `root/log`.
fn listen(root: &Path, endpoint: &str, patience: &str) -> Result<Child> {
	let output = fs::File::create(root.join("log"))?;
	Ok(Command::from(eddington::command("galaxy"))
		.args(["--no-config", "--root"])
		.arg(root)
		.args(["listen", "--endpoint", endpoint])
		.args(["--reserve-bytes", "0", "--storage-retry-seconds", patience])
		.env_remove("DATABASE_URL")
		// A backtrace would push the cause out of the last lines.
		.env("RUST_BACKTRACE", "1")
		.stdin(Stdio::null())
		.stdout(output.try_clone()?)
		.stderr(output)
		.kill_on_drop(true)
		.spawn()?)
}

fn frame(json: &str) -> Result<Vec<u8>> {
	let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
	encoder.write_all(json.as_bytes())?;
	Ok(encoder.finish()?)
}

#[tokio::test]
async fn a_queue_that_stays_locked_is_named_in_the_last_lines() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	initialize(root)?;
	let mut publisher = PubSocket::new();
	let endpoint = publisher.bind("tcp://127.0.0.1:0").await?.to_string();
	let mut child = listen(root, &endpoint, "1")?;
	let frame = frame("{}")?;
	let Reader::Sqlite(other) = Reader::open(root)? else {
		anyhow::bail!("expected a SQLite queue");
	};
	let status = time::timeout(Duration::from_secs(60), async {
		let mut locked = false;
		loop {
			publisher.send(frame.clone().into()).await?;
			if !locked && Reader::open(root)?.latest()? > 0 {
				// As a worker that never releases the lock.
				other.execute_batch("BEGIN IMMEDIATE")?;
				locked = true;
			}
			if let Some(status) = child.try_wait()? {
				return Ok::<_, anyhow::Error>(status);
			}
			time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.context("listen did not give up")??;
	let log = fs::read_to_string(root.join("log"))?;
	assert_eq!(status.code(), Some(1), "{log}");
	let lines: Vec<_> = log.lines().collect();
	let end = &lines[lines.len().saturating_sub(5)..];
	let position = |start: &str| {
		let found = end.iter().position(|line| line.starts_with(start));
		found.with_context(|| format!("no {start:?} at the end of:\n{log}"))
	};
	let abandoned = position("capture_loss: abandoned at shutdown: ")?;
	let failed = position("capture_failed: ")?;
	let error = position("Error: EDDN capture stopped: ")?;
	assert!(abandoned < failed && failed < error, "{log}");
	assert_eq!(error, end.len() - 1, "{log}");
	assert!(end[failed].contains("database is locked"), "{log}");
	assert!(end[error].contains("database is locked"), "{log}");
	Ok(())
}

/// The system refuses to open the queue, first when `listen` starts and again
/// while another process has it locked.
#[tokio::test]
async fn a_queue_that_cannot_be_opened_for_a_while_loses_nothing() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	initialize(root)?;
	let queue = root.join("queue.sqlite");
	let Reader::Sqlite(other) = Reader::open(root)? else {
		anyhow::bail!("expected a SQLite queue");
	};
	let stored = || -> Result<Vec<u64>> {
		let mut rows = other.prepare("SELECT payload FROM messages ORDER BY sequence")?;
		rows.query_map([], |row| row.get::<_, Vec<u8>>(0))?
			.map(|payload| Ok(serde_json::from_slice(&payload?)?))
			.collect()
	};
	stored()?;
	let allow = |mode| fs::set_permissions(&queue, Permissions::from_mode(mode));
	allow(0o000)?;
	if fs::File::open(&queue).is_ok() {
		// A privileged user is never refused.
		return Ok(());
	}
	let mut publisher = PubSocket::new();
	let endpoint = publisher.bind("tcp://127.0.0.1:0").await?.to_string();
	let mut child = listen(root, &endpoint, "60")?;
	let log = || fs::read_to_string(root.join("log")).unwrap_or_default();
	let refused = async {
		while !log().contains("opening the spool failed; retrying") {
			time::sleep(Duration::from_millis(20)).await;
		}
	};
	let waited = time::timeout(Duration::from_secs(30), refused).await;
	waited.with_context(|| format!("no refusal:\n{}", log()))?;
	allow(0o600)?;

	let started = Instant::now();
	let (mut sent, mut locked, mut freed) = (0_u64, None, None);
	loop {
		anyhow::ensure!(
			child.try_wait()?.is_none() && started.elapsed() < Duration::from_secs(60),
			"listen ended or stalled:\n{}",
			log()
		);
		sent += 1;
		publisher.send(frame(&sent.to_string())?.into()).await?;
		let stored = stored()?;
		match (locked, freed) {
			(None, _) if stored.len() > 5 => {
				other.execute_batch("BEGIN IMMEDIATE")?;
				allow(0o000)?;
				locked = Some(Instant::now());
			}
			// Longer than one commit waits for the lock, so that `listen`
			// opens the queue again and is refused.
			(Some(at), None) if at.elapsed() > Duration::from_secs(3) => {
				other.execute_batch("ROLLBACK")?;
				time::sleep(Duration::from_millis(500)).await;
				allow(0o600)?;
				freed = Some(sent);
			}
			(_, Some(last)) if stored.last().is_some_and(|&stored| stored > last) => break,
			_ => {}
		}
		time::sleep(Duration::from_millis(20)).await;
	}
	let stored = stored()?;
	let expected: Vec<_> = (stored[0]..=stored[stored.len() - 1]).collect();
	assert_eq!(stored, expected, "{}", log());
	assert!(!log().contains("capture_loss"), "{}", log());
	Ok(())
}
