//! The lock that makes one process the only writer of a spool.
use crate::{events::CaptureEventKind, storage};
use anyhow::Result;
use std::{
	fs,
	path::{Path, PathBuf},
	sync::Arc,
};

/// The right to write new messages and capture events to one spool.
///
/// One process at a time can have it. A clone shares the same lock, which ends when the last
/// clone is dropped. A [`Queue`](super::Queue) keeps one.
#[derive(Debug, Clone)]
pub struct CaptureLock {
	pub(super) root: PathBuf,
	_file: Arc<fs::File>,
}

impl CaptureLock {
	/// Acquire exclusive access to this spool's capture log and writer.
	///
	/// # Errors
	/// Returns an error if the lock is held or cannot be acquired.
	pub fn acquire(root: &Path) -> Result<Self> {
		let file = storage::lock(root, "capture.lock").map_err(|error| {
			if error.downcast_ref::<std::io::Error>().is_some_and(|io| {
				io.kind() == std::io::ErrorKind::WouldBlock
					|| io.raw_os_error() == fs2::lock_contended_error().raw_os_error()
			}) {
				anyhow::anyhow!("capture lock is held by another process")
			} else {
				error.context("acquire capture lock")
			}
		})?;
		Ok(Self {
			root: root.to_owned(),
			_file: Arc::new(file),
		})
	}

	/// Append an event to the capture log while holding the spool lock.
	///
	/// # Errors
	/// Returns an error if the event cannot be written and synchronized.
	pub fn record_event(
		&self,
		kind: CaptureEventKind,
		detail: &str,
		at: chrono::DateTime<chrono::Utc>,
		last_durable_at: Option<chrono::DateTime<chrono::Utc>>,
	) -> Result<()> {
		crate::events::write_capture_event(&self.root, kind, detail, at, last_durable_at)
	}
}
