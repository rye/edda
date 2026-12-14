//! Storage operations of the EDDN worker that wait out a refusing volume.
//!
//! Each call site repeats one operation that is safe to repeat. Nothing is
//! acknowledged meanwhile, and no PostgreSQL transaction is open.
use anyhow::Result;
use edda_eddn::{
	retry::{Gate, Outage, Step, is_transient},
	spool::Reader,
};
use std::{
	io,
	path::{Path, PathBuf},
	pin::Pin,
	time::Duration,
};

/// How long an interrupted worker still tries to publish its tail.
const INTERRUPTED: Duration = Duration::from_secs(10);

/// Database errors stop the worker even if their cause is an I/O error.
fn storage_only(error: &anyhow::Error) -> bool {
	!error
		.chain()
		.any(<dyn std::error::Error>::is::<sqlx::Error>)
		&& is_transient(error)
}

pub(crate) struct Patience {
	outage: Outage,
	/// `None` once it was delivered.
	interrupt: Option<Pin<Box<dyn Future<Output = io::Result<()>>>>>,
	pub(crate) gate: Gate,
}

impl Patience {
	pub(crate) fn new(
		limit: Duration,
		interrupt: impl Future<Output = io::Result<()>> + 'static,
	) -> Self {
		Self {
			outage: Outage::new("EDDN worker", limit).classify(storage_only),
			interrupt: Some(Box::pin(interrupt)),
			gate: Gate::default(),
		}
	}

	#[cfg(test)]
	pub(crate) fn standard() -> Self {
		Self::new(
			Duration::from_secs(edda_eddn::retry::DEFAULT_PATIENCE_SECONDS),
			tokio::signal::ctrl_c(),
		)
	}

	/// Completes once, when the worker is interrupted.
	pub(crate) async fn interrupted(&mut self) {
		let Some(interrupt) = &mut self.interrupt else {
			return std::future::pending().await;
		};
		let _ = interrupt.await;
		self.interrupt = None;
	}

	/// Repeat `attempt` while storage refuses it, up to the limit.
	pub(crate) async fn run<T>(
		&mut self,
		what: &str,
		attempt: impl AsyncFnMut() -> Result<T>,
	) -> Result<T> {
		let interrupt = &mut self.interrupt;
		let stop = async {
			if let Some(signal) = interrupt {
				let _ = signal.await;
				*interrupt = None;
			} else {
				tokio::time::sleep(INTERRUPTED).await;
			}
		};
		self.outage.retry(what, stop, attempt).await
	}
}

/// The queue, opened again after a failed read.
pub(crate) struct Queue {
	root: PathBuf,
	reader: Option<Reader>,
	gate: Gate,
}

impl Queue {
	pub(crate) fn new(root: &Path, gate: Gate) -> Self {
		Self {
			root: root.to_owned(),
			reader: None,
			gate,
		}
	}

	pub(crate) fn read<T>(&mut self, read: impl FnOnce(&Reader) -> Result<T>) -> Result<T> {
		self.gate.pass(Step::Read)?;
		let reader = match self.reader.take() {
			Some(reader) => reader,
			None => Reader::open(&self.root)?,
		};
		let value = read(&reader)?;
		self.reader = Some(reader);
		Ok(value)
	}

	pub(crate) fn latest(&mut self) -> Result<u64> {
		self.read(Reader::latest)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::{Context, ensure};

	fn refusal() -> anyhow::Error {
		io::Error::from_raw_os_error(libc::EPERM).into()
	}

	#[tokio::test]
	async fn an_interrupt_ends_a_retry_and_bounds_later_ones() {
		tokio::time::pause();
		let mut patience = Patience::new(Duration::from_hours(1), async {
			tokio::time::sleep(Duration::from_secs(5)).await;
			Ok(())
		});
		let started = tokio::time::Instant::now();
		let error = patience
			.run("reading", async || Err::<(), _>(refusal()))
			.await
			.unwrap_err();
		assert!(format!("{error:#}").contains("interrupted while reading"));
		assert_eq!(started.elapsed().as_secs(), 5);
		let error = patience
			.run("publishing", async || Err::<(), _>(refusal()))
			.await
			.unwrap_err();
		assert!(format!("{error:#}").contains("interrupted while publishing"));
		assert_eq!(started.elapsed().as_secs(), 15);
	}

	#[tokio::test]
	async fn database_errors_are_not_storage_errors() {
		let mut patience = Patience::new(Duration::from_hours(1), std::future::pending());
		let mut attempts = 0;
		let error = patience
			.run("checking", async || {
				attempts += 1;
				Err::<(), _>(sqlx::Error::Io(io::Error::from_raw_os_error(libc::EPERM)))
					.context("query")
			})
			.await
			.unwrap_err();
		assert!(error.downcast_ref::<sqlx::Error>().is_some(), "{error:#}");
		assert_eq!(attempts, 1);
	}

	#[test]
	fn a_failed_read_reopens_the_queue() -> Result<()> {
		let d = tempfile::tempdir()?;
		edda_eddn::spool::initialize(d.path())?;
		let mut queue = Queue::new(d.path(), Gate::default());
		assert_eq!(queue.latest()?, 0);
		assert!(queue.reader.is_some());
		assert!(queue.read(|_| Err::<(), _>(refusal())).is_err());
		assert!(queue.reader.is_none());
		ensure!(queue.latest()? == 0);
		Ok(())
	}
}
