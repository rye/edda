//! Keeps automatic deletion away from messages that a replay has yet to read.
//!
//! Retention deletes from the oldest message on, which is also where a replay
//! starts, so it could overtake one. A replay therefore publishes the sequence
//! it has reached, and retention deletes only below it. That needs no lock
//! while the replay works, and a replay that dies reserves nothing.
use crate::{retention, storage};
use anyhow::{Context, Result};
use std::{
	fs,
	io::ErrorKind,
	path::{Path, PathBuf},
	time::Duration,
};

/// The file whose lock is held for as long as a replay runs.
pub const LOCK: &str = "replay.lock";
const FILE: &str = "replay.json";

/// The right to replay messages of one spool, held by one process at a time.
#[derive(Debug)]
pub struct Reservation {
	root: PathBuf,
	_lock: fs::File,
}

impl Reservation {
	/// Takes the right to replay a spool, and removes what an earlier replay left behind.
	///
	/// It keeps no messages until [`keep_from`](Self::keep_from).
	///
	/// # Errors
	/// Returns an error if another replay is running or the lock is unavailable.
	pub fn acquire(root: &Path) -> Result<Self> {
		// Retention takes the lock for a moment to see whether it is free.
		let lock = storage::lock_waiting(root, LOCK, Duration::from_secs(2))
			.context("another replay is running, or the replay lock is unavailable")?;
		remove(root)?;
		Ok(Self {
			root: root.to_owned(),
			_lock: lock,
		})
	}

	/// Keep every message from `sequence` on, except near the quota: a stopped
	/// capture would lose more than the messages this replay then misses.
	///
	/// # Errors
	/// Returns an error if the sequence cannot be published, or a running
	/// deletion does not end in time.
	pub fn keep_from(&self, sequence: u64) -> Result<()> {
		let first = !self.root.join(FILE).exists();
		storage::atomic(&self.root.join(FILE), &sequence)?;
		if first {
			// A pass that started earlier has not seen it. Later calls only
			// raise the sequence, so an old value is merely too careful.
			drop(retention::exclude(&self.root)?);
		}
		Ok(())
	}
}

impl Drop for Reservation {
	fn drop(&mut self) {
		if let Err(error) = remove(&self.root) {
			eprintln!(
				"warning: {FILE} of the replay that ended was not removed; the next replay does that: {error:#}"
			);
		}
	}
}

fn remove(root: &Path) -> Result<()> {
	match fs::remove_file(root.join(FILE)) {
		Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
		_ => Ok(()),
	}
}

/// The first sequence a running replay still needs.
pub(crate) fn kept_from(root: &Path) -> Result<Option<u64>> {
	if !root.join(FILE).try_exists()? {
		return Ok(None);
	}
	match storage::lock(root, LOCK) {
		// Left behind by a replay that was killed.
		Ok(_) => return Ok(None),
		Err(error) if storage::contended(&error) => {}
		Err(error) => return Err(error),
	}
	match fs::read(root.join(FILE)) {
		Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
		Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
		Err(error) => Err(error.into()),
	}
}
