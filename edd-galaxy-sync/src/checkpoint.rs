//! Projection checkpoints may lag committed records: raw input remains durable
//! and canonical database deduplication makes replay safe. Capture does NOT use
//! this batching; every captured frame keeps its original durable publication.
//!
//! The EDDN worker commits each message asynchronously (`synchronous_commit =
//! off`) and defers the WAL flush to ACK publication: [`Worker::publish`] first
//! runs one synchronous commit on the projection connection, whose flush covers
//! every earlier commit on that server, then commits the batch to the outcome
//! ledger, and only then renames the ACK. A crash in between leaves a recorded
//! outcome without an ACK, which replay repeats harmlessly; an ACK without a
//! recorded outcome would make a message look untracked.
use crate::{patience::Patience, refusal, storage};
use anyhow::{Context, Result, ensure};
use edd_eddn::{
	Connections,
	outcomes::{Classification, Entry, Ledger},
	retry::{Gate, Step},
};
use edd_galaxy::write_timing::{Phase, record};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

/// EDDN worker ACK publication thresholds: whichever is reached first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
	pub records: u64,
	pub interval: Duration,
}
impl Policy {
	pub(crate) const DEFAULT_RECORDS: u64 = 2_000;
	pub(crate) const DEFAULT_INTERVAL_SECONDS: u64 = 10;
	fn describe(self) -> String {
		format!(
			"after {} completed records or {} seconds of processing; projection commits are asynchronous and one synchronous commit flushes WAL before each ACK; uncheckpointed commits replay safely",
			self.records,
			self.interval.as_secs_f64()
		)
	}
}
impl Default for Policy {
	fn default() -> Self {
		Self {
			records: Self::DEFAULT_RECORDS,
			interval: Duration::from_secs(Self::DEFAULT_INTERVAL_SECONDS),
		}
	}
}

/// Evidence that one synchronous commit flushed WAL through `lsn`, a position
/// after every commit issued earlier on the same connection. Only
/// [`flush_wal`] constructs it, so an ACK cannot be published without it.
#[must_use]
pub(crate) struct WalFlushed {
	lsn: String,
}

/// Commit one transaction with `synchronous_commit = on`. PostgreSQL commits
/// a transaction that wrote no WAL asynchronously regardless of the setting,
/// so the transaction emits one transactional logical message: its commit
/// record then waits until WAL is flushed through it, which covers every
/// earlier asynchronous commit on the server.
pub(crate) async fn flush_wal(db: &mut PgConnection) -> Result<WalFlushed> {
	let start = Instant::now();
	let result = async {
		let mut tx = db.begin().await?;
		let (setting, lsn): (String, String) = sqlx::query_as(
			"SELECT pg_catalog.set_config('synchronous_commit', 'on', true), \
			 pg_catalog.pg_logical_emit_message(true, 'edd-galaxy-sync', 'ack')::text",
		)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			setting == "on",
			"WAL flush requires synchronous_commit = on"
		);
		tx.commit().await?;
		Ok(WalFlushed { lsn })
	}
	.await;
	record(Phase::Commit, start, &result, |_| 0);
	result
}

pub(crate) struct Cadence {
	pending: u64,
	limit: Option<u64>,
	interval: Duration,
	published_at: Instant,
}
impl Cadence {
	fn policy(policy: Policy) -> Self {
		Self::with_limit(Some(policy.records), policy.interval)
	}
	pub(crate) fn time_only(interval: Duration) -> Self {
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
	pub(crate) fn completed(&mut self) {
		self.pending += 1;
	}
	pub(crate) fn due(&self) -> bool {
		self.remaining()
			.is_some_and(|remaining| remaining.is_zero())
	}
	pub(crate) fn remaining(&self) -> Option<Duration> {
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
	pub(crate) fn published(&mut self) {
		self.pending = 0;
		self.published_at = Instant::now();
	}
}

pub(crate) struct Worker {
	root: PathBuf,
	scope_hash: String,
	durable: u64,
	latest: Option<(u64, Value)>,
	cadence: Cadence,
	policy: Policy,
	/// Opened again after a failure.
	ledger: Option<Ledger>,
	/// An earlier commit may have taken effect without being durable: this
	/// process saw an error, or a previous one stopped in between.
	doubtful: bool,
	entries: Vec<Entry>,
	/// Messages the database refused since it last accepted one.
	refusals: u32,
	gate: Gate,
	connections: Option<Connections>,
}
impl Worker {
	pub(crate) fn open(
		root: &Path,
		scope_hash: String,
		durable: u64,
		policy: Policy,
	) -> Result<Self> {
		Ok(Self {
			root: root.into(),
			scope_hash,
			durable,
			latest: None,
			cadence: Cadence::policy(policy),
			policy,
			ledger: Some(Ledger::open(root)?),
			doubtful: true,
			entries: Vec::new(),
			refusals: 0,
			gate: Gate::default(),
			connections: None,
		})
	}
	pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
		self.gate = gate;
		self
	}
	/// Close `connections` together with the ledger after a failure. One of them
	/// is another connection to the ledger.
	pub(crate) fn closing(mut self, connections: &Connections) -> Self {
		self.connections = Some(connections.clone());
		self
	}
	/// Use the ledger, opening it again if an earlier use failed.
	fn ledger<T>(
		&mut self,
		operation: impl FnOnce(&mut Self, &mut Ledger) -> Result<T>,
	) -> Result<T> {
		self.gate.pass(Step::Outcomes)?;
		let mut ledger = match self.ledger.take() {
			Some(ledger) => ledger,
			None => Ledger::open(&self.root)?,
		};
		let result = operation(self, &mut ledger).map_err(|error| ledger.name_refusal(error));
		if result.is_ok() {
			self.ledger = Some(ledger);
		} else {
			drop(ledger);
			if let Some(connections) = &self.connections {
				connections.release()?;
			}
		}
		result
	}
	/// The sequence covered by the last published ACK.
	pub(crate) fn durable(&self) -> u64 {
		self.durable
	}
	/// Call only after a database commit, a durable quarantine publication, or
	/// completion of an outside/deferred/unsupported classification. The commit
	/// may be asynchronous: publication flushes WAL first.
	pub(crate) fn completed(&mut self, entry: Entry, report: Value) -> Result<()> {
		let sequence = entry.sequence;
		let previous = self.latest.as_ref().map_or(self.durable, |(n, _)| *n);
		ensure!(
			previous.checked_add(1) == Some(sequence),
			"checkpoint requires a contiguous completed prefix"
		);
		if refusal::is_accepted(&report) {
			self.refusals = 0;
		}
		self.latest = Some((sequence, report));
		self.entries.push(entry);
		self.cadence.completed();
		Ok(())
	}
	/// Call with each report before [`Self::completed`]. The first refusal
	/// publishes everything before it. From there on the ACK waits until the
	/// database accepts a message, so a database that refuses everything stops
	/// the worker with the whole run unrecorded.
	pub(crate) async fn watch_refusals(
		&mut self,
		db: &mut PgConnection,
		patience: &mut Patience,
		report: &Value,
	) -> Result<()> {
		if !refusal::is_refused(report) {
			return Ok(());
		}
		// A rewound worker meets refusals that were decided before.
		if let Some(n) = report["sequence"].as_u64() {
			let held = patience
				.run("reading an earlier outcome", async || {
					self.ledger(|_, ledger| ledger.held(n, n, 1))
				})
				.await?;
			if let [held] = held.as_slice()
				&& Classification::parse(&held.classification) == Some(Classification::Rejected)
			{
				return Ok(());
			}
		}
		if self.refusals == 0 {
			self.publish(db, patience).await?;
		}
		self.refusals += 1;
		ensure!(
			self.refusals < refusal::MAX_RUN,
			"the database refused {} messages without accepting one, so the fault is probably not in the messages; they stay unacknowledged after sequence {}. Last refusal: {}",
			self.refusals,
			self.durable,
			report["error"].as_str().unwrap_or_default()
		);
		Ok(())
	}
	/// A finite run ends here, so an open run of refusals is recorded as it is.
	pub(crate) fn settle(&mut self) {
		self.refusals = 0;
	}
	fn held_back(&self) -> bool {
		self.refusals > 0 && self.entries.len() < refusal::MAX_HELD_BACK
	}
	/// A rewound worker meets messages that retention already deleted. Only
	/// handled messages are ever deleted, so a missing sequence with a recorded
	/// outcome needs no work. Returns the last sequence of the hole starting at
	/// `sequence`, or `None` if the ledger does not explain it. May be repeated
	/// after an error.
	pub(crate) fn skip_deleted(
		&mut self,
		sequence: u64,
		next_retained: Option<u64>,
		through: u64,
	) -> Result<Option<u64>> {
		let Some(recorded) = self.ledger(|_, ledger| ledger.recorded_through(sequence))? else {
			return Ok(None);
		};
		let last = next_retained
			.map_or(through, |next| next - 1)
			.min(recorded)
			.min(through);
		self.latest = Some((
			last,
			json!({"skipped":"handled messages already deleted","from":sequence,"through":last}),
		));
		self.cadence.completed();
		Ok(Some(last))
	}
	pub(crate) async fn publish_if_due(
		&mut self,
		db: &mut PgConnection,
		patience: &mut Patience,
	) -> Result<()> {
		if self.cadence.due() {
			self.publish(db, patience).await?;
		}
		Ok(())
	}
	/// Flush WAL on the projection connection, then publish any completed tail,
	/// unless it is part of an undecided run of refusals. The flush commits its
	/// transaction first, so none is open while storage refuses the publication.
	pub(crate) async fn publish(
		&mut self,
		db: &mut PgConnection,
		patience: &mut Patience,
	) -> Result<()> {
		if self.latest.is_some() && !self.held_back() {
			let wal = flush_wal(db).await?;
			patience
				.run("publishing the ACK", async || self.flush(&wal))
				.await?;
		}
		Ok(())
	}
	/// Every step replaces what an earlier attempt left, so a failed call may
	/// be repeated.
	fn flush(&mut self, wal: &WalFlushed) -> Result<()> {
		if let Some((sequence, report)) = self.latest.clone() {
			// ACK is authoritative; diagnostic state may lag it if its publication
			// fails. Both files retain atomic rename + file/directory fsync.
			let start = Instant::now();
			let publication = (|| {
				self.record_outcomes()
					.context("record outcomes before the ACK")?;
				self.gate.pass(Step::Ack)?;
				storage::atomic(&self.root.join("ack.json"), &sequence)?;
				storage::atomic(
					&self.root.join("worker-state.json"),
					&json!({
						"processed_through": sequence, "scope_hash": self.scope_hash,
						"last_outcome": report,
						"checkpoint_policy": self.policy.describe(),
						"wal_flushed_lsn": wal.lsn,
						"retention": "unsupported, deferred and rejected messages stay in the queue until they are projected or discarded; handled messages expire"
					}),
				)
			})();
			record(Phase::Checkpoint, start, &publication, |()| 0);
			publication?;
			self.durable = sequence;
			self.latest = None;
			self.entries.clear();
			self.cadence.published();
		}
		Ok(())
	}
	fn record_outcomes(&mut self) -> Result<()> {
		let confirm = std::mem::replace(&mut self.doubtful, true);
		self.ledger(|this, ledger| {
			ledger.commit(&this.entries)?;
			if confirm {
				// Repeating a commit that took effect writes and syncs nothing.
				ledger.confirm()?;
			}
			Ok(())
		})?;
		self.doubtful = false;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::{
		Arc,
		atomic::{AtomicU64, Ordering::Relaxed},
	};

	const LEGACY: Policy = Policy {
		records: 100,
		interval: INTERVAL,
	};

	fn entry(sequence: u64) -> Entry {
		Entry {
			sequence,
			schema: None,
			event: None,
			classification: edd_eddn::outcomes::Classification::Applied,
			reason: None,
			bytes: 1,
			captured_at: 0,
			checksum: [0; 32],
		}
	}

	impl Worker {
		/// Database-free stand-in for the worker loop: record completion, then
		/// publish when due as if the synchronous WAL flush had succeeded.
		fn complete(&mut self, sequence: u64, report: Value) -> Result<()> {
			self.completed(entry(sequence), report)?;
			if self.cadence.due() {
				self.flush_tail()?;
			}
			Ok(())
		}
		fn flush_tail(&mut self) -> Result<()> {
			self.flush(&WalFlushed { lsn: "0/0".into() })
		}
	}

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
	fn worker_policy_defaults_to_two_thousand_records_or_ten_seconds() {
		let policy = Policy::default();
		assert_eq!(
			(policy.records, policy.interval),
			(2_000, Duration::from_secs(10))
		);
		let mut cadence = Cadence::policy(policy);
		let started = cadence.published_at;
		for _ in 0..1_999 {
			cadence.completed();
		}
		assert_eq!(
			cadence.remaining_at(started + Duration::from_secs(9)),
			Some(Duration::from_secs(1))
		);
		assert_eq!(
			cadence.remaining_at(started + Duration::from_secs(10)),
			Some(Duration::ZERO)
		);
		cadence.completed();
		assert_eq!(cadence.remaining_at(started), Some(Duration::ZERO));
		assert!(policy.describe().starts_with(
			"after 2000 completed records or 10 seconds of processing; projection commits are asynchronous"
		));
	}

	#[test]
	fn custom_policy_thresholds_publish_and_are_recorded() -> Result<()> {
		let d = tempfile::tempdir()?;
		let policy = Policy {
			records: 3,
			interval: Duration::from_secs(3_600),
		};
		let mut writer = Worker::open(d.path(), "scope".into(), 0, policy)?;
		let publications = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
		let counted = publications.clone();
		edd_galaxy::write_timing::observe_blocking(
			Box::new(move |sample| {
				if let Some((Phase::Checkpoint, ..)) = sample {
					counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
				}
			}),
			|| -> Result<()> {
				for n in 1..=7 {
					writer.complete(n, json!({"sequence":n}))?;
				}
				Ok(())
			},
		)?;
		assert_eq!(publications.load(std::sync::atomic::Ordering::Relaxed), 2);
		assert_eq!(storage::ack(d.path())?, 6);
		let state: Value = storage::load(&d.path().join("worker-state.json"))?;
		assert_eq!(state["checkpoint_policy"], json!(policy.describe()));
		assert!(
			state["checkpoint_policy"]
				.as_str()
				.unwrap()
				.starts_with("after 3 completed records or 3600 seconds")
		);
		assert_eq!(state["wal_flushed_lsn"], "0/0");
		// Time alone publishes a short tail once the interval elapses.
		writer.cadence.published_at = Instant::now()
			.checked_sub(policy.interval)
			.expect("fixture interval");
		assert!(writer.cadence.due());
		writer.flush_tail()?;
		assert_eq!(storage::ack(d.path())?, 7);
		Ok(())
	}

	#[test]
	fn default_policy_publishes_once_per_two_thousand_records() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::open(d.path(), "scope".into(), 0, Policy::default())?;
		for n in 1..2_000 {
			writer.complete(n, json!({"sequence":n}))?;
		}
		assert_eq!(storage::ack(d.path())?, 0);
		writer.complete(2_000, json!({"sequence":2_000}))?;
		assert_eq!(storage::ack(d.path())?, 2_000);
		Ok(())
	}

	#[test]
	fn crash_replays_only_the_unpublished_contiguous_suffix() -> Result<()> {
		let d = tempfile::tempdir()?;
		storage::atomic(&d.path().join("ack.json"), &10u64)?;
		let mut writer = Worker::open(d.path(), "scope".into(), 10, LEGACY)?;
		for n in 11..110 {
			writer.complete(n, json!({"sequence":n}))?;
		}
		assert_eq!(storage::ack(d.path())?, 10);
		assert!(writer.complete(111, json!({})).is_err());
		// The 100th record has committed when publication starts. A publication
		// failure/crash before ACK rename can therefore replay all 100 records.
		std::fs::create_dir(d.path().join("ack.tmp"))?;
		assert!(writer.complete(110, json!({"sequence":110})).is_err());
		assert_eq!(storage::ack(d.path())?, 10);
		drop(writer);
		std::fs::remove_dir(d.path().join("ack.tmp"))?;
		let mut resumed = Worker::open(d.path(), "scope".into(), storage::ack(d.path())?, LEGACY)?;
		for n in 11..=110 {
			resumed.complete(n, json!({"sequence":n}))?;
		}
		assert_eq!(storage::ack(d.path())?, 110);
		resumed.complete(111, json!({"sequence":111}))?;
		resumed.flush_tail()?; // Finite drain / graceful shutdown must publish the tail.
		assert_eq!(storage::ack(d.path())?, 111);
		let state: Value = storage::load(&d.path().join("worker-state.json"))?;
		assert_eq!(state["processed_through"], 111);
		assert_eq!(state["last_outcome"]["sequence"], 111);
		Ok(())
	}

	#[test]
	fn diagnostic_failure_can_lag_but_never_invalidates_a_completed_ack() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::open(d.path(), "scope".into(), 0, LEGACY)?;
		writer.complete(1, json!({"sequence":1}))?;
		std::fs::create_dir(d.path().join("worker-state.tmp"))?;
		assert!(writer.flush_tail().is_err());
		assert_eq!(storage::ack(d.path())?, 1);
		assert!(!d.path().join("worker-state.json").exists());
		drop(writer);
		std::fs::remove_dir(d.path().join("worker-state.tmp"))?;
		let mut resumed = Worker::open(d.path(), "scope".into(), storage::ack(d.path())?, LEGACY)?;
		resumed.complete(2, json!({"sequence":2}))?;
		resumed.flush_tail()?;
		let state: Value = storage::load(&d.path().join("worker-state.json"))?;
		assert_eq!(state["processed_through"], 2);
		assert_eq!(storage::ack(d.path())?, 2);
		Ok(())
	}

	#[test]
	fn elapsed_processing_publishes_a_short_batch_and_write_errors_do_not_skip() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::open(d.path(), "scope".into(), 0, LEGACY)?;
		writer.complete(1, json!({"sequence":1}))?;
		assert_eq!(storage::ack(d.path())?, 0);
		writer.cadence.published_at = Instant::now()
			.checked_sub(INTERVAL)
			.expect("fixture interval");
		assert!(writer.cadence.due());
		writer.flush_tail()?;
		assert_eq!(storage::ack(d.path())?, 1);
		writer.complete(2, json!({"sequence":2}))?;
		std::fs::create_dir(d.path().join("ack.tmp"))?;
		assert!(writer.flush_tail().is_err());
		assert_eq!(storage::ack(d.path())?, 1);
		std::fs::remove_dir(d.path().join("ack.tmp"))?;
		writer.flush_tail()?;
		assert_eq!(storage::ack(d.path())?, 2);
		Ok(())
	}

	#[test]
	fn outcomes_are_recorded_before_the_ack_and_explain_deleted_messages() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::open(d.path(), "scope".into(), 0, LEGACY)?;
		for n in 1..=3 {
			writer.complete(n, json!({"sequence":n}))?;
		}
		// The process dies between the ledger commit and the ACK rename.
		std::fs::create_dir(d.path().join("ack.tmp"))?;
		assert!(writer.flush_tail().is_err());
		std::fs::remove_dir(d.path().join("ack.tmp"))?;
		drop(writer);
		assert_eq!(storage::ack(d.path())?, 0);
		let ledger = Ledger::open(d.path())?;
		assert_eq!(ledger.recorded_through(1)?, Some(3));
		// Replaying the batch counts nothing twice.
		let mut resumed = Worker::open(d.path(), "scope".into(), 0, LEGACY)?;
		for n in 1..=3 {
			resumed.complete(n, json!({"sequence":n}))?;
		}
		resumed.flush_tail()?;
		assert_eq!(storage::ack(d.path())?, 3);
		assert_eq!(ledger.totals()?.counts["applied"], 3);
		drop(resumed);

		// After a rewind, recorded messages may be gone; unrecorded ones may not.
		let mut rewound = Worker::open(d.path(), "scope".into(), 0, LEGACY)?;
		assert_eq!(rewound.skip_deleted(1, Some(3), 9)?, Some(2));
		rewound.complete(3, json!({"sequence":3}))?;
		assert_eq!(rewound.skip_deleted(4, Some(6), 9)?, None);
		rewound.flush_tail()?;
		assert_eq!(storage::ack(d.path())?, 3);
		Ok(())
	}

	/// A worker with one completed message whose step `failing` is refused the
	/// first `refusals` times.
	fn refused(root: &Path, failing: Step, refusals: u64) -> Result<(Worker, Arc<AtomicU64>)> {
		let calls = Arc::new(AtomicU64::new(0));
		let counted = calls.clone();
		let mut writer =
			Worker::open(root, "scope".into(), 0, LEGACY)?.with_gate(Gate::new(move |step| {
				if step == failing && counted.fetch_add(1, Relaxed) < refusals {
					return Err(std::io::ErrorKind::PermissionDenied.into());
				}
				Ok(())
			}));
		writer.completed(entry(1), json!({"sequence":1}))?;
		Ok((writer, calls))
	}

	async fn publish(writer: &mut Worker, limit: Duration) -> Result<()> {
		let wal = WalFlushed { lsn: "0/0".into() };
		Patience::new(limit, std::future::pending())
			.run("publishing the ACK", async || writer.flush(&wal))
			.await
	}

	#[tokio::test]
	async fn a_refused_publication_is_repeated_and_counts_once() -> Result<()> {
		tokio::time::pause();
		for failing in [Step::Outcomes, Step::Ack] {
			let d = tempfile::tempdir()?;
			let (mut writer, calls) = refused(d.path(), failing, 5)?;
			publish(&mut writer, Duration::from_secs(300)).await?;
			assert_eq!(calls.load(Relaxed), 6);
			assert_eq!(storage::ack(d.path())?, 1);
			assert_eq!(writer.durable(), 1);
			let ledger = Ledger::open(d.path())?;
			assert_eq!(ledger.totals()?.counts["applied"], 1);
			writer.complete(2, json!({"sequence":2}))?;
			writer.flush_tail()?;
			assert_eq!(storage::ack(d.path())?, 2);
			assert_eq!(ledger.totals()?.counts["applied"], 2);
		}
		Ok(())
	}

	#[tokio::test]
	async fn a_lasting_refusal_never_advances_the_ack() -> Result<()> {
		tokio::time::pause();
		for failing in [Step::Outcomes, Step::Ack] {
			let d = tempfile::tempdir()?;
			let (mut writer, calls) = refused(d.path(), failing, u64::MAX)?;
			let error = publish(&mut writer, Duration::from_millis(200))
				.await
				.unwrap_err();
			assert!(format!("{error:#}").contains("kept failing"), "{error:#}");
			assert!(calls.load(Relaxed) > 1);
			assert_eq!(writer.durable(), 0);
			assert_eq!(storage::ack(d.path())?, 0);
			assert!(!d.path().join("ack.json").exists());
		}
		Ok(())
	}

	#[test]
	fn an_unwritable_ledger_holds_back_the_ack() -> Result<()> {
		let d = tempfile::tempdir()?;
		let mut writer = Worker::open(d.path(), "scope".into(), 0, LEGACY)?;
		writer.complete(1, json!({"sequence":1}))?;
		rusqlite::Connection::open(d.path().join(edd_eddn::outcomes::FILE))?
			.execute("DROP TABLE recorded", [])?;
		assert!(writer.flush_tail().is_err());
		assert_eq!(storage::ack(d.path())?, 0);
		Ok(())
	}
}
