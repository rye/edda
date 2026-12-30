//! Small helpers for the files of a spool: safe replacement, locks and the acknowledgment.
//!
//! A worker needs [`ack`] and [`atomic`] for its acknowledgment. The other functions serve the
//! rest of this crate and its command-line tools.
//!
//! A file that another program can read at any time is never changed in place. [`atomic`] writes
//! a new file beside it and then renames it, so a reader finds either the old or the new
//! content, also after a crash.
//!
//! The locks are locks of the operating system on files that are otherwise empty. They end with
//! the process that holds them. The file stays, so its existence says nothing.

use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
	ffi::OsStr,
	fs::{self, File, OpenOptions},
	io::Write,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

/// Makes sure that changes to the entries of a directory are on the disk.
///
/// # Errors
/// Returns an error if the directory cannot be opened or synchronized.
pub fn sync_dir(p: &Path) -> Result<()> {
	File::open(p)?.sync_all()?;
	Ok(())
}
/// Replaces a file with a value as JSON, so that readers see the old or the new file.
///
/// # Errors
/// Returns an error if the path has no parent, or if the JSON cannot be serialized,
/// written, or synchronized.
pub fn atomic<T: Serialize>(p: &Path, value: &T) -> Result<()> {
	let tmp = p.with_extension("tmp");
	let mut f = File::create(&tmp)?;
	// An I/O error keeps its system error code this way.
	serde_json::to_writer(&mut f, value).map_err(std::io::Error::from)?;
	f.write_all(b"\n")?;
	f.sync_all()?;
	fs::rename(tmp, p)?;
	sync_dir(p.parent().context("the target path has no parent")?)
}
/// Replaces a file, so that readers see the old or the new one.
///
/// # Errors
/// Returns an error if the path has no parent, or if the bytes cannot be written or
/// synchronized.
pub fn atomic_raw(p: &Path, bytes: &[u8]) -> Result<()> {
	let tmp = p.with_extension("tmp");
	let mut f = File::create(&tmp)?;
	f.write_all(bytes)?;
	f.sync_all()?;
	fs::rename(tmp, p)?;
	sync_dir(p.parent().context("the target path has no parent")?)
}
/// Reads a value from a JSON file.
///
/// A file written with [`atomic`] is always complete.
///
/// # Errors
/// Returns an error if the file cannot be opened or decoded.
pub fn load<T: DeserializeOwned>(p: &Path) -> Result<T> {
	Ok(serde_json::from_reader(File::open(p)?).map_err(std::io::Error::from)?)
}
/// Locks a file of the spool, or fails at once if another process holds the lock.
///
/// The file is created if it does not exist. The lock lasts until the returned file is dropped.
///
/// # Errors
/// Returns an error if the lock file cannot be opened or is already locked.
pub fn lock(root: &Path, name: &str) -> Result<File> {
	let f = OpenOptions::new()
		.create(true)
		.truncate(false)
		.read(true)
		.write(true)
		.open(root.join(name))?;
	f.try_lock_exclusive()?;
	Ok(f)
}
/// Whether [`lock`] failed because another holder has the lock.
#[must_use]
pub fn contended(error: &anyhow::Error) -> bool {
	error.downcast_ref::<std::io::Error>().is_some_and(|error| {
		error.kind() == std::io::ErrorKind::WouldBlock
			|| error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
	})
}
/// Like [`lock`], but tries again for up to `patience` while another holder has the lock.
///
/// # Errors
/// Returns an error if the lock file cannot be opened or stays locked.
pub fn lock_waiting(root: &Path, name: &str, patience: Duration) -> Result<File> {
	let deadline = Instant::now() + patience;
	loop {
		match lock(root, name) {
			Err(error) if contended(&error) && Instant::now() < deadline => {
				std::thread::sleep(Duration::from_millis(50));
			}
			result => return result,
		}
	}
}
/// The SHA-256 checksum of a file, in hexadecimal digits.
///
/// # Errors
/// Returns an error if the file cannot be read.
pub fn hash(p: &Path) -> Result<String> {
	let mut f = File::open(p)?;
	let mut h = Sha256::new();
	std::io::copy(&mut f, &mut h)?;
	Ok(format!("{:x}", h.finalize()))
}
// Ignore non-record files (for example, atomic-write .tmp files). A
// malformed .json candidate is an error rather than an invisible queue gap.
fn record_sequence(name: &OsStr) -> Result<Option<u64>> {
	if !name.as_encoded_bytes().ends_with(b".json") {
		return Ok(None);
	}
	let stem = name
		.to_str()
		.and_then(|name| name.strip_suffix(".json"))
		.context("queue record name is not UTF-8")?;
	ensure!(
		stem.len() == 20 && stem.bytes().all(|digit| digit.is_ascii_digit()),
		"expected a 20-digit queue sequence"
	);
	let sequence = stem
		.parse::<u64>()
		.context("queue sequence is out of range")?;
	ensure!(sequence > 0, "queue sequence must be positive");
	Ok(Some(sequence))
}

#[expect(
	clippy::unnecessary_debug_formatting,
	reason = "quoted and escaped paths are part of the existing operator-facing diagnostic"
)]
/// Lists the messages of a queue in the earlier format, in the order of their sequences.
///
/// That format had one file per message in the folder `queue`.
///
/// # Errors
/// Returns an error if the folder cannot be read or a file has an invalid name.
pub fn records(root: &Path) -> Result<Vec<(u64, PathBuf)>> {
	let mut out = Vec::new();
	for entry in fs::read_dir(root.join("queue"))? {
		let entry = entry?;
		let path = entry.path();
		if let Some(sequence) = record_sequence(&entry.file_name())
			.with_context(|| format!("invalid legacy queue filename {path:?}"))?
		{
			ensure!(
				entry.file_type()?.is_file(),
				"not a regular queue file: {path:?}"
			);
			out.push((sequence, path));
		}
	}
	out.sort_by_key(|x| x.0);
	Ok(out)
}
/// Reads the last sequence that the worker has acknowledged, or 0 if there is none.
///
/// It is the only content of `ack.json`: one JSON number, for example `41`. All messages up to it
/// have been handled. The worker writes it with [`atomic`], after it has recorded the outcomes:
///
/// ```
/// use edd_eddn::storage;
///
/// # let directory = tempfile::tempdir()?;
/// # let root = directory.path();
/// assert_eq!(storage::ack(root)?, 0);
/// let last_finished: u64 = 41;
/// storage::atomic(&root.join("ack.json"), &last_finished)?;
/// assert_eq!(storage::ack(root)?, 41);
/// # Ok::<(), anyhow::Error>(())
/// ```
///
/// # Errors
/// Returns an error if the acknowledgment exists and cannot be read.
pub fn ack(root: &Path) -> Result<u64> {
	let p = root.join("ack.json");
	// Only a missing file means nothing is acknowledged.
	match File::open(p) {
		Ok(file) => Ok(serde_json::from_reader(file).map_err(std::io::Error::from)?),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
		Err(error) => Err(error).context("read ack.json"),
	}
}
/// Like [`Path::is_file`], but a lookup the system refuses is an error.
pub(crate) fn is_file(p: &Path) -> std::io::Result<bool> {
	found(p).map(|metadata| metadata.is_some_and(|m| m.is_file()))
}
/// Like [`Path::is_dir`], but a lookup the system refuses is an error.
pub(crate) fn is_dir(p: &Path) -> std::io::Result<bool> {
	found(p).map(|metadata| metadata.is_some_and(|m| m.is_dir()))
}
fn found(p: &Path) -> std::io::Result<Option<fs::Metadata>> {
	match fs::metadata(p) {
		Ok(metadata) => Ok(Some(metadata)),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
		Err(error) => Err(error),
	}
}
#[cfg(test)]
use crate::spool::{Limits, Queue};

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn legacy_records_require_canonical_positive_sequences() -> Result<()> {
		let d = tempfile::tempdir()?;
		let queue = d.path().join("queue");
		fs::create_dir(&queue)?;
		let canonical = queue.join("00000000000000000001.json");
		fs::write(&canonical, b"{}")?;
		fs::write(queue.join("00000000000000000002.tmp"), b"{}")?;
		assert_eq!(records(d.path())?, vec![(1, canonical)]);
		for name in [
			"1.json",
			"+0000000000000000001.json",
			"00000000000000000000.json",
			"18446744073709551616.json",
		] {
			let path = queue.join(name);
			fs::write(&path, b"{}")?;
			assert!(records(d.path()).is_err(), "accepted {name}");
			fs::remove_file(path)?;
		}
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn legacy_records_reject_non_utf8_names() {
		use std::os::unix::ffi::OsStrExt;
		record_sequence(OsStr::from_bytes(b"bad-\xff.json")).unwrap_err();
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn legacy_records_reject_non_utf8_directory_entries() -> Result<()> {
		use std::os::unix::ffi::OsStrExt;
		let d = tempfile::tempdir()?;
		let queue = d.path().join("queue");
		fs::create_dir(&queue)?;
		fs::write(queue.join(OsStr::from_bytes(b"bad-\xff.json")), b"{}")?;
		records(d.path()).unwrap_err();
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn legacy_records_reject_symlinks() -> Result<()> {
		use std::os::unix::fs::symlink;
		let d = tempfile::tempdir()?;
		let queue = d.path().join("queue");
		fs::create_dir(&queue)?;
		let target = d.path().join("must-not-be-read");
		fs::write(&target, b"{}")?;
		symlink(&target, queue.join("00000000000000000001.json"))?;
		records(d.path()).unwrap_err();
		Ok(())
	}

	#[test]
	fn durable_reopen_ack_and_quota() -> Result<()> {
		let d = tempfile::tempdir()?;
		crate::spool::initialize(d.path())?;
		{
			let mut q = Queue::open(d.path(), Limits::quota(100))?;
			assert_eq!(q.push(&serde_json::json!({"x":1}))?, 1);
			Queue::open(d.path(), Limits::quota(100)).unwrap_err();
		}
		atomic(&d.path().join("ack.json"), &1u64)?;
		let mut entry = crate::outcomes::tests::entry(1, crate::outcomes::Classification::Applied);
		entry.checksum = crate::spool::Reader::open(d.path())?
			.message(1)?
			.unwrap()
			.checksum;
		crate::outcomes::Ledger::open(d.path())?.commit(&[entry])?;
		let removed = crate::retention::cleanup(
			d.path(),
			&crate::retention::Cleanup {
				older_than_seconds: 0,
				limit: 100,
				apply: true,
				discard_held: false,
			},
		)?;
		assert_eq!(removed.deleted, 1);
		let mut q = Queue::open(d.path(), Limits::quota(10))?;
		assert_eq!(q.push(&serde_json::json!({"x":2}))?, 2);
		q.push(&serde_json::json!({"x":3})).unwrap_err();
		Ok(())
	}
}

/// Whether nobody wrote to a file for at least a duration. A future timestamp is never
/// eligible; metadata failures fail closed.
///
/// # Errors
/// Returns an error if the file metadata cannot be read.
pub fn old_enough(path: &Path, least: Duration, now: std::time::SystemTime) -> Result<bool> {
	Ok(now
		.duration_since(path.metadata()?.modified()?)
		.is_ok_and(|age| age >= least))
}

#[cfg(test)]
mod retention_tests {
	use super::*;
	#[test]
	fn retention_boundary_and_future_file() -> Result<()> {
		const DAY: Duration = Duration::from_hours(24);
		let d = tempfile::tempdir()?;
		let p = d.path().join("row");
		let f = File::create(&p)?;
		let stamp = std::time::UNIX_EPOCH + Duration::from_secs(100_000);
		f.set_modified(stamp)?;
		assert!(!old_enough(&p, DAY, stamp + Duration::from_secs(86399))?);
		assert!(old_enough(&p, DAY, stamp + DAY)?);
		assert!(!old_enough(&p, DAY, stamp - Duration::from_secs(1))?);
		old_enough(&d.path().join("missing"), DAY, stamp).unwrap_err();
		Ok(())
	}
}
