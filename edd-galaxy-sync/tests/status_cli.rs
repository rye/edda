//! The output of `status`, and how `listen` ends after a signal.

#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Output};

const COVERAGE: &str = "galaxy-wide; partial published observations";
const LOSS: &str = "PUB/SUB delivery is unacknowledged; see capture-events.jsonl";

fn run(root: &Path, command: &str) -> Result<Output> {
	Ok(eddington::command("galaxy")
		.arg("--root")
		.arg(root)
		.arg(command)
		.env_remove("DATABASE_URL")
		.output()?)
}

fn status(root: &Path) -> Result<Vec<Value>> {
	let output = run(root, "status")?;
	assert!(output.status.success(), "{output:?}");
	assert!(output.stderr.is_empty(), "{output:?}");
	let stdout = String::from_utf8(output.stdout)?;
	assert!(stdout.ends_with('\n'));
	let mut lines = stdout
		.lines()
		.map(serde_json::from_str::<Value>)
		.collect::<serde_json::Result<Vec<_>>>()?;
	// Available space can change independently of the fixture.
	assert!(
		lines
			.last_mut()
			.unwrap()
			.as_object_mut()
			.unwrap()
			.remove("free_bytes")
			.is_some_and(|bytes| bytes.is_u64())
	);
	Ok(lines)
}

#[test]
fn status_without_optional_evidence_reports_empty_sqlite_spool() -> Result<()> {
	let root = tempfile::tempdir()?;
	let init = run(root.path(), "init")?;
	assert!(init.status.success(), "{init:?}");

	assert_eq!(
		status(root.path())?,
		vec![
			json!({"scope":null,"coverage":"scope unconfigured"}),
			json!({
				"pending_schema_sample_limit":1000,"pending_by_schema":{},
				"wire_rejected_retained":0,"projector_quarantine_files_including_sidecars":0
			}),
			json!({
				"format":"sqlite-wal-v2","queue_records":0,"queue_bytes":0,"ack":0,
				"pending":0,"quarantine_records":0,"loss":LOSS
			}),
		]
	);
	Ok(())
}

#[test]
fn status_with_optional_evidence_preserves_legacy_reports() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ack = u64::MAX - 2;
	let queue = root.join("queue");
	fs::create_dir(&queue)?;
	fs::write(queue.join(format!("{ack:020}.json")), b"{}")?;
	let pending =
		br#"{"$schemaRef":"fixture/journal","message":{"SystemAddress":18446744073709551615}}"#;
	fs::write(queue.join(format!("{:020}.json", ack + 1)), pending)?;
	fs::write(queue.join(format!("{:020}.json", u64::MAX)), b"{}")?;
	fs::write(root.join("ack.json"), ack.to_string())?;

	let state = json!({"sequence":ack,"report":{"address":u64::MAX,"outside":0}});
	let scope = json!({"all":true});
	fs::write(root.join("worker-state.json"), state.to_string())?;
	fs::write(root.join("maintenance.json"), b"null")?;
	fs::write(root.join("catch-up-state.json"), b"{}")?;
	fs::write(root.join("scope.json"), scope.to_string())?;
	// A ledger binding is consumed by storage-report, independently of status.
	let ledger = root.join("fixture-ledger.json");
	fs::write(&ledger, b"{}")?;
	fs::write(
		root.join("allocation-ledger.json"),
		json!({"version":1,"path":ledger}).to_string(),
	)?;
	for name in ["rejected", "quarantine"] {
		fs::create_dir(root.join(name))?;
		fs::write(root.join(name).join("ignored.tmp"), b"")?;
	}
	fs::write(root.join("rejected/frame.zlib"), b"fixture")?;
	fs::write(root.join("quarantine/record.json"), b"{}")?;
	fs::write(root.join("quarantine/record.error.json"), b"{}")?;

	assert_eq!(
		status(root)?,
		vec![
			json!({"state_file":"worker-state.json","state":state}),
			json!({"state_file":"maintenance.json","state":null}),
			json!({"state_file":"catch-up-state.json","state":{}}),
			json!({"scope":scope,"coverage":COVERAGE}),
			json!({
				"pending_schema_sample_limit":1000,
				"pending_by_schema":{"fixture/journal":1,"malformed/missing":1},
				"wire_rejected_retained":1,"projector_quarantine_files_including_sidecars":2
			}),
			json!({
				"format":"legacy-files","queue_records":3,"queue_bytes":pending.len()+4,
				"ack":ack,"pending":2,"loss":LOSS
			}),
		]
	);
	Ok(())
}

#[test]
fn status_malformed_checkpoint_preserves_prior_output_and_error() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	fs::create_dir(root.join("queue"))?;
	fs::write(root.join("worker-state.json"), b"{}")?;
	fs::write(root.join("maintenance.json"), b"")?;
	let output = run(root, "status")?;
	assert_eq!(output.status.code(), Some(1));
	assert_eq!(
		output.stdout,
		b"{\"state\":{},\"state_file\":\"worker-state.json\"}\n"
	);
	assert_eq!(
		output.stderr,
		b"Error: EOF while parsing a value at line 1 column 0\n"
	);
	Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn listen_drains_on_sigint_and_sigterm() -> Result<()> {
	use std::time::Duration;
	use tokio::{process::Command, time};
	use zeromq::{PubSocket, Socket};

	let mut publisher = PubSocket::new();
	let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
	for (signal, selection) in [
		(libc::SIGINT, "env"),
		(libc::SIGTERM, "explicit"),
		(libc::SIGTERM, "none"),
	] {
		let directory = tempfile::tempdir()?;
		let root = directory.path().join("spool");
		fs::create_dir(&root)?;
		edd_eddn::spool::initialize(&root)?;
		let config = directory.path().join("eddington.toml");
		fs::write(
			&config,
			"[edd-galaxy-sync.eddn]\nspool_root = 'spool'\nreserve_bytes = 0\n",
		)?;
		let mut command = Command::from(eddington::command("galaxy"));
		match selection {
			"explicit" => {
				command
					.arg("--config")
					.arg(&config)
					.env("EDDINGTON_CONFIG", directory.path().join("missing.toml"));
			}
			"none" => {
				command
					.arg("--no-config")
					.arg("--root")
					.arg(&root)
					.env("EDDINGTON_CONFIG", directory.path().join("missing.toml"));
			}
			_ => {
				command.env("EDDINGTON_CONFIG", config);
			}
		}
		let mut listener = command
			.arg("listen")
			.arg("--endpoint")
			.arg(endpoint.to_string())
			.args(["--reserve-bytes", "0"])
			.current_dir(directory.path())
			.env_remove("DATABASE_URL")
			.kill_on_drop(true)
			.spawn()?;
		time::timeout(Duration::from_secs(15), async {
			while !root.join("listener.json").is_file() {
				anyhow::ensure!(
					listener.try_wait()?.is_none(),
					"listener exited before connecting"
				);
				time::sleep(Duration::from_millis(10)).await;
			}
			Ok::<_, anyhow::Error>(())
		})
		.await??;
		edd_test_support::signal(listener.id(), signal)?;
		assert!(
			time::timeout(Duration::from_secs(15), listener.wait())
				.await??
				.success()
		);
		let events = fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert!(events.contains("\"kind\":\"capture_stop\""));
		edd_eddn::spool::Queue::open(&root, edd_eddn::spool::Limits::quota(1_048_576))?;
	}
	Ok(())
}
