//! Host-independent EDDN capture and its durable local spool.
mod connections;
mod events;
mod executable;
mod listener;
mod locks;
mod wire;
mod writer;

pub mod outcomes;
pub mod reservation;
pub mod retention;
pub mod retry;
pub mod spool;
pub mod storage;

pub use connections::Connections;
pub use listener::{
	Admission, CaptureController, CaptureState, CaptureStatus, ControlError, Listener, Sink,
	Snapshot,
};
pub use wire::decompress;
pub use writer::Quarantine;

use std::path::{Path, PathBuf};

pub const DEFAULT_ENDPOINT: &str = "tcp://eddn.edcd.io:9500";
pub const DEFAULT_QUEUE_BYTES: u64 = 10_737_418_240;
pub const DEFAULT_RESERVE_BYTES: u64 = 1_073_741_824;
pub const DEFAULT_MAX_RECORD_BYTES: usize = 16_777_216;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
	pub spool_root: PathBuf,
	pub endpoint: String,
	pub queue_bytes: u64,
	pub reserve_bytes: u64,
	pub max_record_bytes: usize,
	/// How long storage may keep refusing writes before capture exits.
	pub storage_retry_seconds: u64,
}

impl Default for Config {
	fn default() -> Self {
		Self {
			spool_root: PathBuf::new(),
			endpoint: DEFAULT_ENDPOINT.into(),
			queue_bytes: DEFAULT_QUEUE_BYTES,
			reserve_bytes: DEFAULT_RESERVE_BYTES,
			max_record_bytes: DEFAULT_MAX_RECORD_BYTES,
			storage_retry_seconds: retry::DEFAULT_PATIENCE_SECONDS,
		}
	}
}

impl Config {
	/// What capture may store.
	#[must_use]
	pub fn limits(&self) -> spool::Limits {
		spool::Limits {
			quota: self.queue_bytes,
			reserve: self.reserve_bytes,
		}
	}

	/// How long to repeat storage operations that fail before giving up.
	#[must_use]
	pub fn storage_patience(&self) -> std::time::Duration {
		std::time::Duration::from_secs(self.storage_retry_seconds)
	}

	/// Resolve a configured spool root relative to its TOML file.
	#[must_use]
	pub fn rebased(mut self, directory: &Path) -> Self {
		if !self.spool_root.as_os_str().is_empty() {
			self.spool_root = directory.join(&self.spool_root);
		}
		self
	}
}

/// Register the process shutdown signals before starting capture.
#[derive(Debug)]
pub struct ShutdownSignals {
	#[cfg(unix)]
	interrupt: tokio::signal::unix::Signal,
	#[cfg(unix)]
	terminate: tokio::signal::unix::Signal,
}

impl ShutdownSignals {
	/// Listens for interrupts, and on Unix also for the signal to terminate.
	///
	/// # Errors
	/// Returns an error if the signal handlers cannot be registered.
	pub fn new() -> std::io::Result<Self> {
		#[cfg(unix)]
		use tokio::signal::unix::{SignalKind, signal};
		Ok(Self {
			#[cfg(unix)]
			interrupt: signal(SignalKind::interrupt())?,
			#[cfg(unix)]
			terminate: signal(SignalKind::terminate())?,
		})
	}

	/// Waits for the next signal to shut down.
	///
	/// # Errors
	/// Returns an error if the platform cannot receive the shutdown signal.
	pub async fn recv(&mut self) -> std::io::Result<()> {
		#[cfg(unix)]
		{
			tokio::select! {
				_ = self.interrupt.recv() => {},
				_ = self.terminate.recv() => {},
			}
			Ok(())
		}
		#[cfg(not(unix))]
		tokio::signal::ctrl_c().await
	}
}
