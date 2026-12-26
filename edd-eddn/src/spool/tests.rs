use super::{
	CaptureLock, Limits, Queue, QueueSummary, Reader, connection, exists, initialize, name_refusal,
};
use crate::{retry::Refused, storage};
use anyhow::{Context, Result, ensure};
use rusqlite::ffi;
use serde_json::{Value, json};
use std::{fs, path::Path};

#[test]
fn committed_rows_are_visible_and_files_do_not_grow_per_message() -> Result<()> {
	let d = tempfile::tempdir()?;
	initialize(d.path())?;
	let mut capture = Queue::open(d.path(), Limits::quota(1_000_000))?;
	let reader = Reader::open(d.path())?;
	for n in 1..=250 {
		assert_eq!(capture.push(&json!({"n":n,"id":u64::MAX}))?, n);
	}
	assert_eq!(reader.latest()?, 250);
	assert_eq!(
		serde_json::from_slice::<Value>(&reader.raw(250)?)?["id"],
		json!(u64::MAX)
	);
	assert!(d.path().join("queue").is_file());
	assert!(fs::read_dir(d.path())?.count() <= 5);
	if let Reader::Sqlite(db) = &reader {
		assert_eq!(
			db.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))?,
			2
		);
		assert_eq!(
			db.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))?,
			"wal"
		);
		#[cfg(target_os = "macos")]
		assert_eq!(
			db.pragma_query_value(None, "fullfsync", |r| r.get::<_, i64>(0))?,
			1
		);
	}
	Ok(())
}

#[cfg(unix)]
#[test]
fn a_refused_lookup_never_reads_as_a_missing_file() -> Result<()> {
	use std::os::unix::fs::PermissionsExt;
	let dir = tempfile::tempdir()?;
	let root = dir.path().join("spool");
	fs::create_dir(&root)?;
	initialize(&root)?;
	storage::atomic(&root.join("ack.json"), &7u64)?;
	fs::set_permissions(&root, fs::Permissions::from_mode(0o000))?;
	// A privileged user is not refused.
	let refused = fs::metadata(root.join("ack.json")).is_err();
	let ack = storage::ack(&root);
	let found = exists(&root);
	let reader = Reader::open(&root);
	let lock = CaptureLock::acquire(&root);
	fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
	if refused {
		for error in [
			ack.unwrap_err(),
			found.unwrap_err(),
			reader.err().context("opened")?,
			lock.err().context("locked")?,
		] {
			assert!(crate::retry::is_transient(&error), "{error:#}");
		}
	}
	assert_eq!(storage::ack(&root)?, 7);
	Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_search_for_a_file_says_whether_it_was_refused() -> Result<()> {
	use std::os::unix::fs::PermissionsExt;
	let dir = tempfile::tempdir()?;
	let root = dir.path().join("spool");
	fs::create_dir(&root)?;
	initialize(&root)?;
	let db = connection(&root.join("queue.sqlite"), false)?;
	let failed = || {
		let error = ffi::Error::new(ffi::SQLITE_IOERR_ACCESS);
		name_refusal(&db, rusqlite::Error::SqliteFailure(error, None).into())
	};
	// For example a timeout of the volume.
	assert!(!failed().is::<Refused>());
	fs::set_permissions(&root, fs::Permissions::from_mode(0o000))?;
	// A privileged user is not refused.
	let refused = fs::metadata(root.join("queue.sqlite")).is_err();
	let error = failed();
	fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
	assert_eq!(error.is::<Refused>(), refused);
	Ok(())
}

#[test]
fn incomplete_conversion_fences_clients_and_real_converter_preserves_bytes() -> Result<()> {
	let d = tempfile::tempdir()?;
	fs::create_dir(d.path().join("queue"))?;
	storage::atomic(&d.path().join("ack.json"), &2u64)?;
	let raw = b"{\"id\":18446744073709551615, \"untouched\": true}\n";
	for n in 1..=4 {
		fs::write(d.path().join("queue").join(format!("{n:020}.json")), raw)?;
	}
	Queue::open(d.path(), Limits::quota(10000)).unwrap_err();
	let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/galaxy-queue-migrate.py");
	let output = std::process::Command::new("python3")
		.arg(&tool)
		.args([
			"--root",
			d.path().to_str().unwrap(),
			"--apply",
			"--reserve-bytes",
			"0",
			"--keep-originals",
		])
		.output()?;
	ensure!(
		output.status.success(),
		"converter failed: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Reader::open(d.path()).unwrap_err();
	Queue::open(d.path(), Limits::quota(10000)).unwrap_err();
	let output = std::process::Command::new("python3")
		.arg(tool)
		.args([
			"--root",
			d.path().to_str().unwrap(),
			"--apply",
			"--reserve-bytes",
			"0",
		])
		.output()?;
	ensure!(
		output.status.success(),
		"converter failed: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	let reader = Reader::open(d.path())?;
	assert_eq!(reader.raw(4)?, raw);
	assert_eq!(storage::ack(d.path())?, 2);
	assert!(matches!(
		reader.summary(2)?,
		QueueSummary::Sqlite { pending: 2, .. }
	));
	assert_eq!(
		Queue::open(d.path(), Limits::quota(10000))?.push(&json!({"next":true}))?,
		5
	);
	Ok(())
}
