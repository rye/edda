//! Projection checkpoints may lag committed records: raw input remains durable
//! and canonical database deduplication makes replay safe. Capture does NOT use
//! this batching; every captured frame keeps its original durable publication.
use crate::storage;
use anyhow::{Result, ensure};
use edda_galaxy::write_timing::{Phase, record};
use serde_json::{Value, json};
use std::{
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

const RECORDS: u64 = 100;
pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

pub struct Cadence {
	pending: u64,
	limit: Option<u64>,
	interval: Duration,
	published_at: Instant,
}
impl Cadence {
	pub fn new() -> Self {
		Self::with_limit(Some(RECORDS), INTERVAL)
	}
	pub fn time_only(interval: Duration) -> Self {
		Self::with_limit(None, interval)
	}
	fn with_limit(limit: Option<u64>, interval: Duration) -> Self {
		Self {
			pending: 0,
			limit,
			interval,
			published_at: Instant::now(),
		}
	}
	pub fn completed(&mut self) {
		self.pending += 1;
	}
	pub fn due(&self) -> bool {
		self.remaining()
			.is_some_and(|remaining| remaining.is_zero())
	}
	pub fn remaining(&self) -> Option<Duration> {
		self.remaining_at(Instant::now())
	}
	fn remaining_at(&self, now: Instant) -> Option<Duration> {
		(self.pending > 0).then(|| {
			if self.limit.is_some_and(|limit| self.pending >= limit) {
				Duration::ZERO
			} else {
				self.interval
					.saturating_sub(now.saturating_duration_since(self.published_at))
			}
		})
	}
	pub fn published(&mut self) {
		self.pending = 0;
		self.published_at = Instant::now();
	}
}

pub struct Worker {
	root: PathBuf,
	scope_hash: String,
	durable: u64,
	latest: Option<(u64, Value)>,
	cadence: Cadence,
}
impl Worker {
	pub fn new(root: &Path, scope_hash: String, durable: u64) -> Self {
		Self {
			root: root.into(),
			scope_hash,
			durable,
			latest: None,
			cadence: Cadence::new(),
		}
	}
	/// Call only after a database commit, a durable quarantine publication, or
	/// completion of an outside/deferred/unsupported classification.
	pub fn completed(&mut self, sequence: u64, report: Value) -> Result<()> {
		let previous = self.latest.as_ref().map_or(self.durable, |(n, _)| *n);
		ensure!(
			previous.checked_add(1) == Some(sequence),
			"checkpoint requires a contiguous completed prefix"
		);
		self.latest = Some((sequence, report));
		self.cadence.completed();
		self.flush_if_due()
	}
	pub fn flush_if_due(&mut self) -> Result<()> {
		if self.cadence.due() {
			self.flush()?;
		}
		Ok(())
	}
	pub fn flush(&mut self) -> Result<()> {
		if let Some((sequence, report)) = &self.latest {
			// ACK is authoritative; diagnostic state may lag it if its publication
			// fails. Both files retain atomic rename + file/directory fsync.
			let start = Instant::now();
			let publication = (|| {
				storage::atomic(&self.root.join("ack.json"), sequence)?;
				storage::atomic(
					&self.root.join("worker-state.json"),
					&json!({
						"processed_through": sequence, "scope_hash": self.scope_hash,
						"last_outcome": report,
						"checkpoint_policy": "after 100 completed records or 1 second of processing; uncheckpointed commits replay safely",
						"retention": "deferred/outside messages remain replayable only until explicit queue cleanup"
					}),
				)
			})();
			record(Phase::Checkpoint, start, &publication, |()| 0);
			publication?;
			self.durable = *sequence;
			self.latest = None;
			self.cadence.published();
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn time_only_cadence_waits_a_full_interval_after_each_publication() {
		let mut cadence = Cadence::time_only(INTERVAL);
		for _ in 0..2 {
			let started = cadence.published_at;
			for _ in 0..320 {
				cadence.completed();
				assert_eq!(
					cadence.remaining_at(
						(started + INTERVAL)
							.checked_sub(Duration::from_millis(1))
							.unwrap()
					),
					Some(Duration::from_millis(1))
				);
			}
			assert_eq!(
				cadence.remaining_at(started + INTERVAL),
				Some(Duration::ZERO)
			);
			cadence.published();
			assert_eq!(cadence.remaining(), None);
		}
	}

	#[test]
	fn crash_replays_only_the_unpublished_contiguous_suffix() -> Result<()> {
		let d = tempfile::tempdir()?;
		storage::atomic(&d.path().join("ack.json"), &10u64)?;
		let mut writer = Worker::new(d.path(), "scope".into(), 10);
		for n in 11..110 {
			writer.completed(n, json!({"sequence":n}))?;
		}
		assert_eq!(storage::ack(d.path())?, 10);
		assert!(writer.completed(111, json!({})).is_err());
		// The 100th record has committed when publication starts. A publication
		// failure/crash before ACK rename can therefore replay all 100 records.
		std::fs::create_dir(d.path().join("ack.tmp"))?;
		assert!(writer.completed(110, json!({"sequence":110})).is_err());
		assert_eq!(storage::ack(d.path())?, 10);
		drop(writer);
		std::fs::remove_dir(d.path().join("ack.tmp"))?;
		let mut resumed = Worker::new(d.path(), "scope".into(), storage::ack(d.path())?);
		for n in 11..=110 {
			resumed.completed(n, json!({"sequence":n}))?;
		}
		assert_eq!(storage::ack(d.path())?, 110);
		resumed.completed(111, json!({"sequence":111}))?;
		resumed.flush()?; // Finite drain / graceful shutdown must publish the tail.
		assert_eq!(storage::ack(d.path())?, 111);
		let state: Value = storage::load(&d.path().join("worker-state.json"))?;
		assert_eq!(state["processed_through"], 111);
		assert_eq!(state["last_outcome"]["sequence"], 111);
		Ok(())
	}

	#[test]
	fn diagnostic_failure_can_lag_but_never_invalidates_a_completed_ack() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::new(d.path(), "scope".into(), 0);
		writer.completed(1, json!({"sequence":1}))?;
		std::fs::create_dir(d.path().join("worker-state.tmp"))?;
		assert!(writer.flush().is_err());
		assert_eq!(storage::ack(d.path())?, 1);
		assert!(!d.path().join("worker-state.json").exists());
		drop(writer);
		std::fs::remove_dir(d.path().join("worker-state.tmp"))?;
		let mut resumed = Worker::new(d.path(), "scope".into(), storage::ack(d.path())?);
		resumed.completed(2, json!({"sequence":2}))?;
		resumed.flush()?;
		let state: Value = storage::load(&d.path().join("worker-state.json"))?;
		assert_eq!(state["processed_through"], 2);
		assert_eq!(storage::ack(d.path())?, 2);
		Ok(())
	}

	#[test]
	fn elapsed_processing_publishes_a_short_batch_and_write_errors_do_not_skip() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::new(d.path(), "scope".into(), 0);
		writer.completed(1, json!({"sequence":1}))?;
		assert_eq!(storage::ack(d.path())?, 0);
		writer.cadence.published_at = Instant::now()
			.checked_sub(INTERVAL)
			.expect("fixture interval");
		writer.flush_if_due()?;
		assert_eq!(storage::ack(d.path())?, 1);
		writer.completed(2, json!({"sequence":2}))?;
		std::fs::create_dir(d.path().join("ack.tmp"))?;
		assert!(writer.flush().is_err());
		assert_eq!(storage::ack(d.path())?, 1);
		std::fs::remove_dir(d.path().join("ack.tmp"))?;
		writer.flush()?;
		assert_eq!(storage::ack(d.path())?, 2);
		Ok(())
	}
}
