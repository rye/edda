//! What `eddington galaxy` checks before a command starts, and which error comes first if
//! several things are wrong.

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::Result;
use std::path::Path;

const TWO_DETAILS: [&str; 8] = [
	"--coverage-detail",
	"1",
	"2",
	"3",
	"--coverage-detail",
	"1",
	"2",
	"3",
];
const DETAIL_ERROR: &str = "--coverage-detail needs three values and can be given only once";
const NO_DATABASE: &str = "DATABASE_URL required";

/// Runs a command that has to fail, and returns its error output.
fn failure(root: &Path, arguments: &[&str]) -> Result<String> {
	let output = eddington::command("galaxy")
		.arg("--root")
		.arg(root)
		.args(arguments)
		.env_remove("DATABASE_URL")
		.output()?;
	assert_eq!(output.status.code(), Some(1), "{arguments:?}: {output:?}");
	assert!(output.stdout.is_empty(), "{arguments:?}: {output:?}");
	Ok(String::from_utf8(output.stderr)?)
}

#[test]
fn a_missing_spool_is_reported_before_errors_of_the_command() -> Result<()> {
	let root = tempfile::tempdir()?;
	let missing = format!(
		"there is no EDDN spool in {}; run `eddington galaxy init` for this root first",
		root.path().display()
	);
	for command in [
		&["cleanup", "--limit", "0"][..],
		&["verify", "--manifest", "missing.json"],
		&["import", "--manifest", "missing.json"],
		&["configure-budget", "--manifest", "missing.json"],
		&["import-hold", "show"],
		&["maintain", "--interval-seconds", "1"],
		&["migrate"],
		&["replay"],
		&["status"],
		&["listen", "--no-config", "--storage-retry-seconds", "0"],
		&["worker", "--once", "--storage-retry-seconds", "0"],
	] {
		let error = failure(root.path(), command)?;
		assert!(error.contains(&missing), "{command:?}: {error}");
	}
	Ok(())
}

#[test]
fn some_commands_need_no_spool() -> Result<()> {
	let root = tempfile::tempdir()?;
	for command in [
		&["import-progress", "prune"][..],
		&["performance", "report"],
		&["performance", "collect"],
		&["full-sync"],
		&["handoff", "--verified-batches", "1"],
	] {
		let error = failure(root.path(), command)?;
		assert!(error.contains(NO_DATABASE), "{command:?}: {error}");
	}
	assert_eq!(root.path().read_dir()?.count(), 0);
	Ok(())
}

#[test]
fn a_wrong_coverage_detail_stops_everything_but_capture() -> Result<()> {
	let root = tempfile::tempdir()?;
	for command in [
		&["init"][..],
		&["status"],
		&["import-progress", "prune"],
		&["performance", "report"],
		&["full-sync"],
		&["worker", "--once", "--storage-retry-seconds", "0"],
	] {
		let error = failure(root.path(), &[&TWO_DETAILS, command].concat())?;
		assert!(error.contains(DETAIL_ERROR), "{command:?}: {error}");
	}
	let listen = ["listen", "--no-config", "--storage-retry-seconds", "0"];
	let error = failure(root.path(), &[&TWO_DETAILS[..], &listen].concat())?;
	assert!(error.contains("there is no EDDN spool"), "{error}");
	assert_eq!(root.path().read_dir()?.count(), 0);
	Ok(())
}
