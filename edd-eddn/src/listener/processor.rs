//! Decodes and stores what was received, on its own thread.
use super::{
	FINAL_EVENTS, Sink, Timestamp,
	handoff::{Frame, Input, Shared},
	status::Stats,
};
use crate::{
	decompress,
	events::{CaptureEventKind, EventLog, Rejected},
	executable,
	retry::{self, Gate, Outage, Step},
	spool::{CaptureLock, Record, Usage},
	storage::atomic,
};
use anyhow::Result;
use serde_json::json;
use std::{
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::Ordering::Relaxed,
		mpsc::{self, RecvTimeoutError},
	},
	time::{Duration, Instant, SystemTime},
};

pub(super) const BATCH_RECORDS: usize = 128;
const BATCH_BYTES: usize = 16 * 1024 * 1024;
const BATCH_WAIT: Duration = Duration::from_millis(25);
pub(super) const DRAIN_LIMIT: Duration = Duration::from_secs(30);
/// The part of [`DRAIN_LIMIT`] left for an attempt that is already running and
/// for the final event records. SQLite itself repeats a refused read lock for up
/// to ten seconds, and nothing can interrupt it.
const DRAIN_RESERVE: Duration = Duration::from_secs(12);
/// Percentage of the receive buffer at which an outage ends capture.
pub(super) const FULL_PERCENT: usize = 75;
/// How often a pause looks for shutdown and a full buffer.
const PAUSE_SLICE: Duration = Duration::from_millis(20);
/// How long an unreadable status file may delay the start.
const STATUS_PATIENCE: Duration = Duration::from_secs(5);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
const STATUS_LOG_INTERVAL: Duration = Duration::from_secs(30);

/// Whether a message uses one of EDDN's `*/test` schemas. Nothing projects
/// those, so capture discards them instead of spooling them.
fn is_test(envelope: &serde_json::Value) -> bool {
	envelope["$schemaRef"].as_str().is_some_and(|schema| {
		schema
			.trim_end_matches('#')
			.strip_prefix("https://eddn.edcd.io/schemas/")
			.is_some_and(|schema| schema.ends_with("/test"))
	})
}

/// Received messages that will not be stored.
#[derive(Default)]
struct Abandoned {
	queued: usize,
	bytes: usize,
	oldest: Option<Timestamp>,
}

impl Abandoned {
	fn add(&mut self, charge: usize, received_at: SystemTime) {
		self.queued += 1;
		self.bytes += charge;
		self.received(received_at.into());
	}
	fn received(&mut self, at: Timestamp) {
		self.oldest = Some(self.oldest.map_or(at, |oldest| oldest.min(at)));
	}
}

pub(super) struct Processor {
	root: PathBuf,
	endpoint: String,
	reserve: u64,
	pub(super) bound: usize,
	pub(super) byte_limit: usize,
	pub(super) started_at: Option<chrono::DateTime<chrono::Utc>>,
	recovery_after: Option<Timestamp>,
	pub(super) last_durable_at: Option<Timestamp>,
	reported_drops: usize,
	last_batch_size: usize,
	max_batch_size: usize,
	pub(super) max_durable_ms: u128,
	pub(super) events: Arc<EventLog>,
	gate: Gate,
	pub(super) outage: Outage,
	pub(super) usage: Option<Usage>,
	/// Input is flowing, so a closed channel means drain rather than stop.
	capturing: bool,
	report_at: Instant,
	status_failure: Option<Instant>,
	last_rejected: i64,
	pub(super) drain_limit: Duration,
}

impl Processor {
	pub(super) fn new(
		root: &Path,
		endpoint: &str,
		reserve: u64,
		bound: usize,
		byte_limit: usize,
	) -> Self {
		Self {
			root: root.to_owned(),
			endpoint: endpoint.to_owned(),
			reserve,
			bound,
			byte_limit,
			started_at: None,
			recovery_after: None,
			last_durable_at: None,
			reported_drops: 0,
			last_batch_size: 0,
			max_batch_size: 0,
			max_durable_ms: 0,
			events: Arc::new(EventLog::new(root, Gate::default())),
			gate: Gate::default(),
			outage: Outage::new(
				"EDDN capture",
				Duration::from_secs(retry::DEFAULT_PATIENCE_SECONDS),
			),
			usage: None,
			capturing: false,
			report_at: Instant::now() + STATUS_INTERVAL,
			status_failure: None,
			last_rejected: 0,
			drain_limit: DRAIN_LIMIT.saturating_sub(DRAIN_RESERVE),
		}
	}

	pub(super) fn with_patience(mut self, patience: Duration) -> Self {
		self.outage = Outage::new("EDDN capture", patience);
		self
	}

	#[cfg(test)]
	pub(super) fn with_faults(mut self, gate: Gate) -> Self {
		self.events = Arc::new(EventLog::new(&self.root, gate.clone()));
		self.gate = gate;
		self
	}

	/// Take the capture lock, or `None` if shutdown comes first. Another owner
	/// refuses at once; only a failure to look is retried.
	pub(super) async fn acquire(
		&mut self,
		shutdown: &mut impl AsyncFnMut() -> std::io::Result<()>,
	) -> Result<Option<CaptureLock>> {
		const WHAT: &str = "taking the capture lock";
		loop {
			let attempt = self
				.gate
				.pass(Step::Lock)
				.map_err(Into::into)
				.and_then(|()| CaptureLock::acquire(&self.root));
			let error = match attempt {
				Ok(lock) => {
					self.outage.recovered();
					return Ok(Some(lock));
				}
				Err(error) => error,
			};
			let Some(delay) = self.outage.failed(WHAT, &error) else {
				return Err(self.outage.explain(WHAT, error));
			};
			tokio::select! {
				biased;
				result = shutdown() => {
					result?;
					return Ok(None);
				}
				() = tokio::time::sleep(delay) => {}
			}
		}
	}

	/// Open the sink and record the start, or `None` if capture was told to
	/// stop first. Nothing has been received yet, so nothing is abandoned.
	pub(super) fn start<S: Sink>(
		&mut self,
		lock: &CaptureLock,
		mut open_sink: impl FnMut(&CaptureLock) -> Result<S>,
		shared: &Shared,
	) -> Result<Option<S>> {
		let opened = self.persist(shared, "opening the spool", |this| {
			let queue = open_sink(lock)?;
			this.record_start(&queue)?;
			Ok(queue)
		});
		match opened {
			Ok(queue) => {
				self.usage = queue.usage();
				Ok(Some(queue))
			}
			Err(_) if !shared.stats.cancelled.load(Relaxed) && self.stopping(shared) => Ok(None),
			Err(error) => Err(error),
		}
	}

	fn stopping(&self, shared: &Shared) -> bool {
		shared.stats.cancelled.load(Relaxed)
			|| (!self.capturing && shared.handoff().sender.is_none())
	}

	fn buffer_full(&self, shared: &Shared) -> bool {
		shared.stats.queued_bytes.load(Relaxed) >= self.byte_limit / 100 * FULL_PERCENT
	}

	/// Repeat a storage operation while its failures may pass. Reception goes
	/// on meanwhile and fills the receive buffer.
	///
	/// Exiting discards that buffer, and only helps when a new process would
	/// fare better, so it waits for the configured patience. It comes earlier
	/// if the buffer is nearly full: the messages lost by then would soon be
	/// lost to overflow anyway.
	pub(super) fn persist<T>(
		&mut self,
		shared: &Shared,
		what: &str,
		mut attempt: impl FnMut(&mut Self) -> Result<T>,
	) -> Result<T> {
		loop {
			let error = match attempt(self) {
				Ok(value) => {
					self.outage.recovered();
					return Ok(value);
				}
				Err(error) => error,
			};
			let Some(delay) = self.outage.failed(what, &error) else {
				return Err(self.outage.explain(what, error));
			};
			if self.outage.attempts() == 1 {
				self.report_at = Instant::now();
			}
			let until = Instant::now() + delay;
			loop {
				if self.stopping(shared) {
					return Err(error.context(format!("stopped while {what} was failing")));
				}
				// One quick retry comes first, whatever the buffer holds.
				if self.outage.attempts() > 1 && self.buffer_full(shared) {
					return Err(self.outage.explain(what, error).context(format!(
						"receive buffer reached {FULL_PERCENT}% of its limit during a storage outage"
					)));
				}
				self.report_if_due(shared);
				let left = until.saturating_duration_since(Instant::now());
				if left.is_zero() {
					break;
				}
				std::thread::sleep(left.min(PAUSE_SLICE));
			}
		}
	}

	fn report_losses(&mut self, shared: &Shared) {
		if shared.stats.dropped_messages.load(Relaxed) > self.reported_drops {
			let mut handoff = shared.handoff();
			let total = shared.stats.dropped_messages.load(Relaxed);
			let now = chrono::Utc::now();
			let (first, last) = handoff.drop_times.take().unwrap_or((now, now));
			drop(handoff);
			shared.stats.loss_events.fetch_add(1, Relaxed);
			self.events.record_at(
				CaptureEventKind::CaptureLoss,
				&format!(
					"receive buffer overflow; messages lost: {}, and {total} since capture started",
					total - self.reported_drops,
				),
				first,
				None,
			);
			self.reported_drops = total;
			self.recovery_after = Some(self.recovery_after.map_or(last, |at| at.max(last)));
		}
	}

	fn report_if_due(&mut self, shared: &Shared) {
		if Instant::now() >= self.report_at {
			self.report(shared);
		}
	}

	/// Publish losses, pending events and the status file. None of them can
	/// stop capture: failures are logged and retried at the next interval.
	pub(super) fn report(&mut self, shared: &Shared) {
		self.report_at = Instant::now() + STATUS_INTERVAL;
		self.report_losses(shared);
		if let Err(error) = self.events.flush() {
			self.outage.note("writing capture-events.jsonl", &error);
		}
		shared.stats.retry().storage_retrying_since = self.outage.since();
		let Some(started_at) = self.started_at else {
			return;
		};
		let written = self
			.gate
			.pass(Step::Status)
			.map_err(Into::into)
			.and_then(|()| {
				atomic(
					&self.root.join("listener.json"),
					&self.status(&shared.stats, started_at),
				)
			});
		match written {
			Ok(()) => {
				if self.status_failure.take().is_some() {
					eprintln!("listener.json can be written again");
				}
			}
			Err(error) => {
				self.outage.note("writing listener.json", &error);
				if self
					.status_failure
					.is_none_or(|at| at.elapsed() >= STATUS_LOG_INTERVAL)
				{
					self.status_failure = Some(Instant::now());
					eprintln!(
						"warning: listener.json cannot be written, so it shows an old state; capture goes on: {error:#}{}",
						if retry::is_refusal(&error) && executable::is_gone() {
							"; the running executable was removed or replaced, so this process has to be restarted"
						} else {
							""
						}
					);
				}
			}
		}
	}

	pub(super) fn status(&self, stats: &Stats, started_at: Timestamp) -> serde_json::Value {
		let last = self.outage.last();
		json!({
			"started_at": started_at, "endpoint": self.endpoint,
			"channel_byte_limit": self.byte_limit,
			"channel_depth_bytes": stats.queued_bytes.load(Relaxed),
			"channel_high_water_bytes": stats.high_water_bytes.load(Relaxed),
			"channel_dropped_messages": self.reported_drops,
			"last_batch_records": self.last_batch_size,
			"max_batch_records": self.max_batch_size,
			"max_receive_to_durable_ms": self.max_durable_ms,
			"last_durable_at": self.last_durable_at,
			"queue_bytes": self.usage.map(|usage| usage.quota),
			"spool_bytes": self.usage.map(|usage| usage.bytes),
			"storage_retries": self.outage.retries(),
			"storage_retrying_since": self.outage.since(),
			"last_storage_error": last.map(|(text, _)| text),
			"last_storage_error_at": last.map(|(_, at)| at),
		})
	}

	// Queue cleanup can remove the spool tail before an unclean restart. The
	// status file carries the newest durable receipt time forward instead.
	pub(super) fn record_start(&mut self, queue: &impl Sink) -> Result<()> {
		let at = chrono::Utc::now();
		let retained = queue.last_capture_before(at)?;
		let reported = match std::fs::read(self.root.join("listener.json")) {
			Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
				.ok()
				.and_then(|status| serde_json::from_value(status["last_durable_at"].clone()).ok())
				.filter(|&time: &Timestamp| time < at),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
			Err(error) => {
				let error = anyhow::Error::from(error).context("read listener.json");
				if retry::is_transient(&error) && self.outage.elapsed() < STATUS_PATIENCE {
					return Err(error);
				}
				eprintln!(
					"warning: the recorded time of the last stored message may be too early: {error:#}"
				);
				None
			}
		};
		self.last_durable_at = retained.max(reported);
		self.events.record_at(
			CaptureEventKind::CaptureStart,
			"messages may be missing since the last stored one; `eddington galaxy fill-gaps` can import them later",
			at,
			self.last_durable_at,
		);
		self.recovery_after = Some(at);
		Ok(())
	}

	fn confirm_recovery(&mut self, shared: &Shared, batch: &[Record]) {
		self.report_losses(shared);
		if let Some(after) = self.recovery_after
			&& let Some(record) = batch.iter().find(|record| record.captured_at >= after)
		{
			self.events.record_at(
				CaptureEventKind::CaptureReceipt,
				"the first message after the interruption is stored",
				record.captured_at,
				None,
			);
			self.recovery_after = None;
		}
	}

	fn retain_rejected(&mut self, shared: &Shared, data: &[u8], error: &str) -> Result<()> {
		let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
		self.last_rejected = now.max(self.last_rejected + 1);
		let rejected = Rejected {
			name: self.last_rejected,
			data,
			error,
		};
		let path = self.persist(shared, "retaining a rejected payload", |this| {
			rejected.retain(&this.root, this.reserve, &this.gate)
		})?;
		self.events.record(
			CaptureEventKind::Rejected,
			&format!("{error}; kept in {}", path.display()),
		);
		Ok(())
	}

	fn decode(&mut self, frame: &Frame, shared: &Shared) -> Result<Option<Record>> {
		let first = frame.message.get(0);
		let whole = first.filter(|part| {
			!frame.oversized && frame.message.len() == 1 && part.len() <= self.bound
		});
		let Some(part) = whole else {
			shared.stats.loss_events.fetch_add(1, Relaxed);
			if let Some(part) = first {
				self.retain_rejected(
					shared,
					&part[..part.len().min(self.bound)],
					"the message came in several parts or was too large, so only the beginning of its first part is kept",
				)?;
			}
			self.events.record(
				CaptureEventKind::Rejected,
				"a message came in several parts or was too large; it is lost",
			);
			return Ok(None);
		};
		match decompress(part, self.bound) {
			Ok(value) if is_test(&value) => Ok(None),
			Ok(value) => Ok(Some(Record::encode(&value, frame.received_at)?)),
			Err(error) => {
				shared.stats.loss_events.fetch_add(1, Relaxed);
				self.retain_rejected(shared, part, &format!("{error:#}"))?;
				Ok(None)
			}
		}
	}

	pub(super) fn publish_transitions(&mut self, shared: &Shared) {
		let lifecycle = std::mem::take(&mut shared.handoff().lifecycle);
		if let Some((last, reason)) = lifecycle.reconnect {
			let (first, first_reason) = lifecycle.first_reconnect.unwrap_or((last, reason));
			let detail = format!(
				"{reason}. Attempts to reconnect: {}, the last at {}. First reason: {first_reason}",
				lifecycle.reconnects,
				last.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
			);
			self.events
				.record_at(CaptureEventKind::Reconnect, &detail, first, None);
			self.recovery_after = Some(self.recovery_after.map_or(last, |at| at.max(last)));
		}
		if let Some(at) = lifecycle.connected {
			self.started_at = Some(at);
			self.report(shared);
		}
	}

	#[expect(
		clippy::needless_pass_by_value,
		reason = "the processor owns and drops its receiver on exit"
	)]
	pub(super) fn run(
		mut self,
		mut queue: impl Sink,
		incoming: mpsc::Receiver<Input>,
		shared: &Shared,
	) -> Result<()> {
		let mut batch = Vec::with_capacity(BATCH_RECORDS);
		let mut abandoned = Abandoned::default();
		self.capturing = true;
		let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
			self.process(&mut queue, &incoming, shared, &mut batch, &mut abandoned)
		}))
		.unwrap_or_else(|_| Err(anyhow::anyhow!("capture processor panicked; possible loss")));
		// Close admission under the same lock used by senders before taking
		// the final count. No frame can join the backlog after this point.
		shared.close(None);
		while let Ok(input) = incoming.try_recv() {
			if let Input::Frame(frame) = input {
				shared.stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
				abandoned.add(frame.charge, frame.received_at);
			}
		}
		for record in &batch {
			abandoned.received(record.captured_at);
		}
		let pending = batch.len();
		let Abandoned {
			queued,
			bytes,
			oldest,
		} = abandoned;
		if let Some(oldest) = oldest {
			shared.stats.loss_events.fetch_add(1, Relaxed);
			// The loss began when the first of them arrived, which can be long
			// before now. Gap fill starts at this time.
			self.events.record_at(
				CaptureEventKind::CaptureLoss,
				&format!(
					"abandoned at shutdown: {queued} received messages ({bytes} bytes) and {pending} messages of an unfinished batch were not stored"
				),
				oldest,
				None,
			);
		}
		let (failure, orphaned) = {
			let mut handoff = shared.handoff();
			(handoff.failure.take(), handoff.orphaned)
		};
		let result = result.and_then(|()| match (failure, self.outage.unfinished()) {
			(Some(failure), Some(storage)) => Err(anyhow::anyhow!("{failure}; {storage}")),
			(Some(failure), None) => Err(anyhow::anyhow!(failure)),
			(None, _) => Ok(()),
		});
		self.report(shared);
		if orphaned {
			// No capture task remains to record the failure. The sink still
			// holds the spool lock until this function returns.
			if let Err(error) = &result {
				self.events
					.record(CaptureEventKind::CaptureFailed, &format!("{error:#}"));
			}
			self.events.finish(FINAL_EVENTS);
		}
		result
	}

	fn process(
		&mut self,
		queue: &mut impl Sink,
		incoming: &mpsc::Receiver<Input>,
		shared: &Shared,
		batch: &mut Vec<Record>,
		abandoned: &mut Abandoned,
	) -> Result<()> {
		let stats = &shared.stats;
		let mut bytes = 0;
		let mut oldest = None::<Instant>;
		let mut flush_at = None::<Instant>;
		self.report_at = Instant::now() + STATUS_INTERVAL;
		let mut finished = None::<Result<()>>;
		let mut leaving = None;
		loop {
			if stats.cancelled.load(Relaxed) {
				return Ok(());
			}
			if leaving.is_none()
				&& let Some(gone) = self.outage.executable_gone()
				&& shared.finish()
			{
				// The operation worked in the end, but later ones may not.
				leaving = Some(gone);
			}
			let now = Instant::now();
			if !batch.is_empty()
				&& (finished.is_some()
					|| batch.len() >= BATCH_RECORDS
					|| bytes >= BATCH_BYTES
					|| flush_at.is_some_and(|deadline| now >= deadline))
			{
				let written = self.persist(shared, "committing to the spool", |this| {
					let written = queue.write_batch(batch);
					this.usage = queue.usage();
					written
				});
				if let Err(error) = written {
					if stats.cancelled.load(Relaxed) {
						return Ok(());
					}
					return Err(error.context(format!(
						"batch of {} records did not commit; possible loss",
						batch.len()
					)));
				}
				self.last_durable_at = self
					.last_durable_at
					.max(batch.iter().map(|record| record.captured_at).max());
				self.confirm_recovery(shared, batch);
				self.last_batch_size = batch.len();
				self.max_batch_size = self.max_batch_size.max(batch.len());
				if let Some(oldest) = oldest.take() {
					self.max_durable_ms = self.max_durable_ms.max(oldest.elapsed().as_millis());
				}
				batch.clear();
				bytes = 0;
				flush_at = None;
			}
			if let Some(result) = finished {
				return result.and_then(|()| leaving.map_or(Ok(()), |gone| Err(gone.into())));
			}
			self.report_if_due(shared);
			let deadline = self.report_at.min(flush_at.unwrap_or(self.report_at));
			match incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
				Ok(Input::Frame(frame)) => {
					stats.queued_bytes.fetch_sub(frame.charge, Relaxed);
					if stats.cancelled.load(Relaxed) {
						abandoned.add(frame.charge, frame.received_at);
						return Ok(());
					}
					let (charge, received_at) = (frame.charge, frame.received_at);
					let received = frame.received;
					let processing_started = Instant::now();
					let record = self.decode(&frame, shared);
					drop(frame);
					match record {
						Ok(Some(record)) => {
							oldest.get_or_insert(received);
							flush_at.get_or_insert(processing_started + BATCH_WAIT);
							bytes += record.payload_len();
							batch.push(record);
						}
						Ok(None) => {}
						Err(error) => {
							abandoned.add(charge, received_at);
							finished = Some(Err(error));
						}
					}
				}
				Ok(Input::Lifecycle) => self.publish_transitions(shared),
				Err(RecvTimeoutError::Timeout) => {}
				Err(RecvTimeoutError::Disconnected) => finished = Some(Ok(())),
			}
		}
	}
}
