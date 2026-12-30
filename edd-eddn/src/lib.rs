//! Listens to EDDN and keeps what it sends in a queue on disk until it has been handled.
//!
//! EDDN (the Elite Dangerous Data Network) is a public service. Programs of many players send it
//! reports about what they see in the game, and it sends each report on to everyone who is
//! listening at that moment. It does not repeat anything, and its messages have no numbers. A
//! program that is not listening misses reports and cannot tell which ones.
//!
//! This crate therefore stores the messages first, in one process or thread that does little
//! else. Another program reads them from the disk and does the slow work. It is called the
//! **worker** here. In Eddington it is part of `edd-galaxy-sync`, which puts the reports into
//! the galaxy database.
//!
//! # The way of a message
//!
//! 1. [`Listener`] receives the compressed message and puts it into a buffer in memory.
//! 2. A second thread decompresses it, reads its JSON and collects a batch of messages.
//! 3. The batch goes to a [`Sink`]. Usually that is a [`spool::Queue`], which gives each message
//!    the next **sequence** number and writes the batch to the disk. From here on a message
//!    survives a crash.
//! 4. The worker reads messages with [`spool::Reader`] in the order of their sequences.
//! 5. For each message it records an **outcome** in the [`outcomes::Ledger`], for example that
//!    the message was applied or that it could not be used.
//! 6. It then writes the last sequence it has finished to `ack.json`, see [`storage::ack`]. All
//!    messages up to that one are **acknowledged**.
//! 7. [`retention`] deletes acknowledged messages after a while. It leaves those that the ledger
//!    marks as **held**: the worker could not use them, but a later version may.
//!
//! Some messages never get into the queue. The listener drops messages with a test schema
//! without a trace. A message that it cannot decompress or parse goes to the folder `rejected/`.
//!
//! That folder is not the same as the outcome [`Rejected`](outcomes::Classification::Rejected).
//! A message with this outcome is in the queue and is valid JSON, but the worker could not use
//! its content. It is held, and a [`Quarantine`] can keep an extra copy of it with the error.
//!
//! # What is stored where
//!
//! The directory of one queue is called the **spool**. Its main files are:
//!
//! - `queue.sqlite`: the messages, until retention deletes them. By default that is a day after
//!   they were received, or earlier if space runs short.
//! - `outcomes.sqlite`: the ledger.
//! - `ack.json`: the last acknowledged sequence.
//! - `capture-events.jsonl`: starts, stops, lost connections and other things that can mean
//!   missing messages. It is not shortened.
//! - `listener.json`: the state of the listener. It is written about once a second after the
//!   first connection. If the file does not change for longer, the listener has stopped, hangs or
//!   cannot write the file.
//! - `rejected/`: messages that the listener could not read, at most 64 MiB. If that is full,
//!   capture stops. You can delete files in it to make room.
//!
//! Some of the files belong to a lock. Only one listener at a time can write to a spool.
//!
//! # Gaps
//!
//! If the connection fails or nothing arrives for two minutes, the listener connects again after
//! 1 second. It waits longer after each failure, up to a minute. Messages from the time in
//! between are lost. The same is true for the time in which no listener runs. EDDN can also drop
//! messages for a slow receiver without telling it, which nobody can see here.
//!
//! This crate only records where a gap can be. A program can fill it from a public archive of
//! EDDN, as `edd-galaxy-sync` does. [`spool::CaptureEventKind`] says how the log marks the
//! beginning and the end of a gap.
//!
//! # If the queue cannot be written
//!
//! Some failures can pass, for example a lock of another process or a refused permission. The
//! listener then keeps receiving and tries the batch again. It gives up when that has lasted for
//! [`Config::storage_retry_seconds`], or earlier if the buffer in memory is three quarters full.
//! A queue at its quota is treated in the same way, because retention can free space.
//!
//! Other failures end capture at once, for example a full disk or a damaged file.
//!
//! # After a restart
//!
//! Messages in the queue are still there. The worker continues after `ack.json`. It can meet a
//! message a second time if it was stopped between its work and the acknowledgment, so its work
//! must allow that. Messages that were only in the memory of the listener are lost if it
//! crashes. After an orderly stop they are stored.
//!
//! # Example: a listener
//!
//! This program listens until it is told to stop.
//!
//! ```no_run
//! use edd_eddn::{Config, Listener, ShutdownSignals, spool};
//!
//! # async fn example() -> anyhow::Result<()> {
//! let config = Config {
//!     spool_root: "/var/lib/example/eddn".into(),
//!     ..Config::default()
//! };
//! // Creates the queue once. The directory must exist.
//! spool::initialize(&config.spool_root)?;
//!
//! let mut signals = ShutdownSignals::new()?;
//! let limits = config.limits();
//! let listener = Listener::new(config)?;
//! listener
//!     .controller()
//!     .until_shutdown(
//!         listener.run(move |lock| spool::Queue::open_locked(lock, limits)),
//!         async move || signals.recv().await,
//!     )
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Example: a worker
//!
//! A worker handles the next messages like this, and repeats it for example every second. Beside
//! that it runs [`Connections::watch`] and a [`Retention`](retention::Retention).
//!
//! ```
//! use edd_eddn::outcomes::{Classification, Entry, Ledger};
//! use edd_eddn::{Connections, storage};
//!
//! # use edd_eddn::spool::{self, Limits, Queue, Record};
//! # let directory = tempfile::tempdir()?;
//! # let root = directory.path();
//! # spool::initialize(root)?;
//! # let report = serde_json::json!({"$schemaRef": "https://example.test/schema/1"});
//! # let record = Record::encode(&report, std::time::SystemTime::now())?;
//! # Queue::open(root, Limits::quota(1024 * 1024))?.push_batch(&[record])?;
//! let connections = Connections::new(root);
//! let mut ledger = Ledger::open(root)?;
//! let ack = storage::ack(root)?;
//! connections.read(|queue| ledger.check_queue(queue, ack))?;
//!
//! // Up to 1,000 messages or about 8 MiB after the last acknowledged one.
//! let messages = connections.read(|queue| {
//!     queue.page(ack + 1..=queue.latest()?, 1_000, 8 * 1024 * 1024)
//! })?;
//! let mut entries = Vec::new();
//! for message in &messages {
//!     message.verify()?;
//!     // Here the worker reads the JSON in `message.payload` and stores what it needs.
//!     entries.push(Entry {
//!         sequence: message.sequence,
//!         schema: None,
//!         event: None,
//!         classification: Classification::Applied,
//!         reason: None,
//!         bytes: message.payload.len() as u64,
//!         captured_at: message.captured_at,
//!         checksum: message.checksum,
//!     });
//! }
//! // First the outcomes, then the acknowledgment.
//! ledger.commit(&entries)?;
//! if let Some(last) = messages.last() {
//!     storage::atomic(&root.join("ack.json"), &last.sequence)?;
//! }
//! # assert_eq!(storage::ack(root)?, 1);
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! # What it does not do
//!
//! It does not send anything to EDDN, does not interpret the reports and does not use
//! PostgreSQL. A listener makes one attempt: the program that runs it decides whether to start
//! another one after a failure.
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

/// The public address of EDDN, a `ZeroMQ` publisher.
pub const DEFAULT_ENDPOINT: &str = "tcp://eddn.edcd.io:9500";
/// The default for [`Config::queue_bytes`]: 10 GiB.
pub const DEFAULT_QUEUE_BYTES: u64 = 10_737_418_240;
/// The default for [`Config::reserve_bytes`]: 1 GiB.
pub const DEFAULT_RESERVE_BYTES: u64 = 1_073_741_824;
/// The default for [`Config::max_record_bytes`]: 16 MiB.
pub const DEFAULT_MAX_RECORD_BYTES: usize = 16_777_216;

/// Settings of a [`Listener`], usually read from a configuration file.
///
/// A setting that is left out has its default. Only [`spool_root`](Self::spool_root) must be
/// given.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
	/// The directory of the spool. In a configuration file it can be relative to that file, see
	/// [`rebased`](Self::rebased).
	///
	/// It must exist, and it needs a queue made with [`spool::initialize`].
	pub spool_root: PathBuf,
	/// The address to listen to, [`DEFAULT_ENDPOINT`] if it is left out.
	pub endpoint: String,
	/// How many bytes of messages the queue can hold, including handled ones that are still kept.
	///
	/// If a batch does not fit, the listener waits for space and then fails.
	pub queue_bytes: u64,
	/// How many bytes must stay free on the disk. The listener fails before it goes below that.
	pub reserve_bytes: u64,
	/// The largest message to accept, in bytes, up to 256 MiB.
	///
	/// The limit applies to the compressed message and again to its decompressed form. A larger
	/// message does not get into the queue, but capture goes on.
	pub max_record_bytes: usize,
	/// How long storage may keep refusing writes before capture exits, at most 86400 seconds.
	///
	/// 0 means that the first failure ends capture.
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
	/// How much a [`spool::Queue`] with these settings can store.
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

	/// Makes a relative spool root relative to `directory`, which holds the configuration file.
	#[must_use]
	pub fn rebased(mut self, directory: &Path) -> Self {
		if !self.spool_root.as_os_str().is_empty() {
			self.spool_root = directory.join(&self.spool_root);
		}
		self
	}
}

/// Waits for the operating system to tell the process to stop.
///
/// Create it before capture starts, so that no signal is missed.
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
