//! Storage operations of the EDDN worker, repeated while they fail.
//!
//! Each call site repeats one operation that is safe to repeat. Nothing is
//! acknowledged meanwhile, and no PostgreSQL transaction is open.
use crate::database::Cause;
use anyhow::Result;
use edd_eddn::{
	Connections,
	retry::{Gate, Outage, Step, is_transient},
	spool::Reader,
};
use std::{io, pin::Pin, time::Duration};

/// How long an interrupted worker still tries to publish its tail.
const INTERRUPTED: Duration = Duration::from_secs(10);

/// Database errors stop the worker even if their cause is an I/O error.
fn storage_only(error: &anyhow::Error) -> bool {
	Cause::of(error).is_none() && is_transient(error)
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
	pub(crate) fn looking_for_executable(mut self, gone: fn() -> bool) -> Self {
		self.outage = self.outage.looking_for_executable(gone);
		self
	}

	#[cfg(test)]
	pub(crate) fn standard() -> Self {
		Self::new(
			Duration::from_secs(edd_eddn::retry::DEFAULT_PATIENCE_SECONDS),
			tokio::signal::ctrl_c(),
		)
	}

	/// An error if only a restart helps against refused file access, although
	/// the work so far is complete.
	pub(crate) fn check_executable(&self) -> Result<()> {
		match self.outage.executable_gone() {
			Some(gone) => Err(gone.into()),
			None => Ok(()),
		}
	}

	/// Completes once, when the worker is interrupted, or at any time if it must
	/// end for [`Self::check_executable`].
	pub(crate) async fn interrupted(&mut self) {
		if self.outage.executable_gone().is_some() {
			return;
		}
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

/// The queue, opened again together with the worker's other connections after a
/// failed read.
pub(crate) struct Queue {
	connections: Connections,
	gate: Gate,
}

impl Queue {
	pub(crate) fn new(connections: &Connections, gate: Gate) -> Self {
		Self {
			connections: connections.clone(),
			gate,
		}
	}

	pub(crate) fn read<T>(&self, read: impl FnOnce(&Reader) -> Result<T>) -> Result<T> {
		self.gate.pass(Step::Read)?;
		self.connections.read(read)
	}

	pub(crate) fn latest(&self) -> Result<u64> {
		self.read(Reader::latest)
	}
}

#[cfg(test)]
mod tests;
