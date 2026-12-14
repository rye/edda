//! What `listen` prints last. Supervisors read the end of its log to learn that
//! another process blocks the queue, so the wording and its place are fixed.
#![cfg(unix)]

use anyhow::{Context, Result};
use edda_eddn::spool::{Reader, initialize};
use flate2::{Compression, write::ZlibEncoder};
use std::{fs, io::Write, process::Stdio, time::Duration};
use tokio::{process::Command, time};
use zeromq::{PubSocket, Socket, SocketSend};

#[tokio::test]
async fn a_queue_that_stays_locked_is_named_in_the_last_lines() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	initialize(root)?;
	let mut publisher = PubSocket::new();
	let endpoint = publisher.bind("tcp://127.0.0.1:0").await?.to_string();
	let log = root.join("log");
	let output = fs::File::create(&log)?;
	let mut child = Command::new(env!("CARGO_BIN_EXE_edda-galaxy-sync"))
		.args(["--no-config", "--root"])
		.arg(root)
		.args(["listen", "--endpoint", &endpoint])
		.args(["--reserve-bytes", "0", "--storage-retry-seconds", "1"])
		.env_remove("DATABASE_URL")
		// A backtrace would push the cause out of the last lines.
		.env("RUST_BACKTRACE", "1")
		.stdin(Stdio::null())
		.stdout(output.try_clone()?)
		.stderr(output)
		.kill_on_drop(true)
		.spawn()?;
	let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
	encoder.write_all(b"{}")?;
	let frame = encoder.finish()?;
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
	let log = fs::read_to_string(log)?;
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
