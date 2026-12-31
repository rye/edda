//! The capture event log and retained wire payloads.
use crate::{
	retry::{Gate, Step},
	storage::{self, atomic},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
	collections::VecDeque,
	fmt, fs,
	io::{Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
	sync::{Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant},
};

const FILE: &str = "capture-events.jsonl";
/// Event records kept in memory while the log cannot be written.
const MAX_PENDING: usize = 1_024;
const LOG_INTERVAL: Duration = Duration::from_secs(30);

/// What a line of the capture log `capture-events.jsonl` records.
///
/// Each line is a JSON object with these fields:
///
/// - `at`: the time of the event, as RFC 3339 text in UTC.
/// - `kind`: one of the values below, in the form `capture_start`.
/// - `detail` and `coverage`: text for people.
/// - `last_durable_at`: only for a start, the time of the last message stored before it, if that
///   is known.
///
/// The lines can be slightly out of order, so sort them by `at`. The last line can be incomplete
/// while the listener writes it. After a crash, an incomplete line can also stay in the middle, so
/// skip lines that are not valid JSON.
///
/// # Finding the gaps
///
/// The log shows where messages can be missing. A gap begins with a
/// [start](Self::CaptureStart), a [stop](Self::CaptureStop), a [failure](Self::CaptureFailed),
/// a [loss](Self::CaptureLoss) or a [lost connection](Self::Reconnect). It ends with the next
/// [`CaptureReceipt`](Self::CaptureReceipt), and other lines before that do not change it. If a
/// start opens the gap, the gap reaches back to `last_durable_at` or to the last receipt,
/// whichever is later.
///
/// The times are not exact. After two minutes without a message, for example, `at` is the time
/// when the listener noticed the silence. Add a few minutes on both sides of a gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureEventKind {
	/// A message was stored after an interruption, so capture works again.
	CaptureReceipt,
	/// A listener has started. Messages between the last stored one and this start can be missing.
	CaptureStart,
	/// A listener has ended because it was told to.
	CaptureStop,
	/// A listener has ended with an error.
	CaptureFailed,
	/// Messages arrived but were not stored.
	CaptureLoss,
	/// The connection to EDDN was lost or could not be made, or nothing arrived for two minutes.
	///
	/// One line can stand for several attempts.
	Reconnect,
	/// The listener could not read one message, or it was too large. This opens no gap.
	Rejected,
	/// Some earlier lines are missing, because the log could not be written. This opens no gap.
	EventsOmitted,
	/// For readers: later versions may record more.
	#[serde(other)]
	Other,
}

/// The name in the log.
impl fmt::Display for CaptureEventKind {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.serialize(f)
	}
}

struct Event {
	kind: CaptureEventKind,
	line: String,
}

#[derive(Default)]
struct Pending {
	/// Oldest first.
	events: VecDeque<Event>,
	/// Length of the file before an append whose result is unknown.
	doubt: Option<u64>,
	omitted: u64,
	failing: bool,
	logged: Option<Instant>,
}

impl Pending {
	/// Make room for one more event. The gaps derived from the log may widen
	/// but never shrink: a receipt ends a gap, so losing one extends it, and
	/// without receipts in between the oldest interruption covers later ones.
	fn make_room(&mut self) {
		if self.events.len() < MAX_PENDING {
			return;
		}
		let first = |kind| self.events.iter().position(|event| event.kind == kind);
		let index = first(CaptureEventKind::Rejected)
			.or_else(|| first(CaptureEventKind::CaptureReceipt))
			.unwrap_or(1);
		self.events.remove(index);
		self.omitted += 1;
	}
}

/// Appends events in order. An event that cannot be written stays in memory
/// with its original time until the log accepts it, so a log failure never
/// stops capture. Only the holder of the capture lock may append.
pub(crate) struct EventLog {
	path: PathBuf,
	gate: Gate,
	pending: Mutex<Pending>,
}

impl EventLog {
	pub(crate) fn new(root: &Path, gate: Gate) -> Self {
		Self {
			path: root.join(FILE),
			gate,
			pending: Mutex::default(),
		}
	}

	fn pending(&self) -> MutexGuard<'_, Pending> {
		self.pending.lock().unwrap_or_else(PoisonError::into_inner)
	}

	pub(crate) fn record(&self, kind: CaptureEventKind, detail: &str) {
		self.record_at(kind, detail, Utc::now(), None);
	}

	/// Print an event and write it, or keep it for the next [`Self::flush`].
	pub(crate) fn record_at(
		&self,
		kind: CaptureEventKind,
		detail: &str,
		at: DateTime<Utc>,
		last_durable_at: Option<DateTime<Utc>>,
	) {
		eprintln!("{kind}: {detail}");
		let mut pending = self.pending();
		pending.make_room();
		pending.events.push_back(Event {
			kind,
			line: line(kind, detail, at, last_durable_at),
		});
		// While the log is failing, only the regular flushes try again.
		if !pending.failing {
			let _ = self.write(&mut pending);
		}
	}

	/// Write every pending event.
	pub(crate) fn flush(&self) -> Result<()> {
		self.write(&mut self.pending())
	}

	/// Keep trying for up to `patience` before the process gives up its lock.
	pub(crate) fn finish(&self, patience: Duration) {
		let deadline = Instant::now() + patience;
		while self.flush().is_err() {
			if Instant::now() >= deadline {
				eprintln!(
					"warning: {} capture events could not be written to {FILE}, so only this output has them",
					self.pending().events.len()
				);
				return;
			}
			std::thread::sleep(Duration::from_millis(50));
		}
	}

	fn write(&self, pending: &mut Pending) -> Result<()> {
		let result = self.append(pending);
		match &result {
			Ok(()) if pending.failing => {
				pending.failing = false;
				eprintln!("{FILE} can be written again");
			}
			Err(error) => {
				pending.failing = true;
				if pending.logged.is_none_or(|at| at.elapsed() >= LOG_INTERVAL) {
					pending.logged = Some(Instant::now());
					eprintln!(
						"warning: {FILE} cannot be written; capture goes on and keeps {} events in memory until it can: {error:#}",
						pending.events.len()
					);
				}
			}
			Ok(()) => {}
		}
		result
	}

	fn append(&self, pending: &mut Pending) -> Result<()> {
		if pending.events.is_empty() {
			return Ok(());
		}
		self.gate.pass(Step::Events)?;
		let mut file = fs::OpenOptions::new()
			.create(true)
			.read(true)
			.append(true)
			.open(&self.path)?;
		let length = file.metadata()?.len();
		if let Some(start) = pending.doubt {
			if length > start {
				file.seek(SeekFrom::Start(start))?;
				let mut written = Vec::new();
				(&mut file).take(length - start).read_to_end(&mut written)?;
				file.sync_all()?;
				// What a failed append left behind is a prefix of the queue.
				for line in written.split_inclusive(|byte| *byte == b'\n') {
					if pending
						.events
						.front()
						.is_some_and(|event| event.line.as_bytes() == line)
					{
						pending.events.pop_front();
					}
				}
			}
			pending.doubt = None;
		}
		if pending.omitted > 0 && !pending.events.is_empty() {
			let detail = format!(
				"{} event records were dropped while the log could not be written; gaps may be reported longer than they were",
				pending.omitted
			);
			eprintln!("{}: {detail}", CaptureEventKind::EventsOmitted);
			pending.omitted = 0;
			let kind = CaptureEventKind::EventsOmitted;
			pending.events.push_back(Event {
				kind,
				line: line(kind, &detail, Utc::now(), None),
			});
		}
		if pending.events.is_empty() {
			return Ok(());
		}
		// Preserve the next event if a process died partway through an append.
		let mut last = *b"\n";
		if length > 0 {
			file.seek(SeekFrom::End(-1))?;
			file.read_exact(&mut last)?;
		}
		let mut text = String::new();
		if last != *b"\n" {
			text.push('\n');
		}
		text.extend(pending.events.iter().map(|event| event.line.as_str()));
		pending.doubt = Some(length);
		file.write_all(text.as_bytes())?;
		file.sync_all()?;
		self.gate.pass(Step::EventsWritten)?;
		pending.doubt = None;
		pending.events.clear();
		Ok(())
	}
}

fn line(
	kind: CaptureEventKind,
	detail: &str,
	at: DateTime<Utc>,
	last_durable_at: Option<DateTime<Utc>>,
) -> String {
	let mut event = json!({"at":at,"kind":kind,"detail":detail,"coverage":"EDDN PUB/SUB has no replay or sequence guarantee; loss may be unmeasurable"});
	if let Some(last_durable_at) = last_durable_at {
		event["last_durable_at"] = json!(last_durable_at);
	}
	format!("{event}\n")
}

pub(crate) fn write_capture_event(
	root: &Path,
	kind: CaptureEventKind,
	detail: &str,
	at: DateTime<Utc>,
	last_durable_at: Option<DateTime<Utc>>,
) -> Result<()> {
	let log = EventLog::new(root, Gate::default());
	log.record_at(kind, detail, at, last_durable_at);
	log.flush()
}

/// A wire payload that could not be decoded, and the reason.
pub(crate) struct Rejected<'a> {
	/// File name stem, unique to this payload. Repeating a failed write under
	/// the same name replaces whatever the first attempt left.
	pub(crate) name: i64,
	pub(crate) data: &'a [u8],
	pub(crate) error: &'a str,
}

impl Rejected<'_> {
	pub(crate) fn retain(&self, root: &Path, reserve: u64, gate: &Gate) -> Result<PathBuf> {
		let Self { name, data, error } = self;
		gate.pass(Step::Rejected)?;
		let dir = root.join("rejected");
		fs::create_dir_all(&dir)?;
		let own = format!("{name}.");
		let mut bytes = 0u64;
		for entry in fs::read_dir(&dir)? {
			let entry = entry?;
			if !entry
				.file_name()
				.as_encoded_bytes()
				.starts_with(own.as_bytes())
			{
				bytes += entry.metadata()?.len();
			}
		}
		ensure!(
			bytes.saturating_add(data.len() as u64) < 64 * 1024 * 1024,
			"LOSS RISK: wire rejection quarantine full; capture stopped"
		);
		ensure!(
			fs2::available_space(root)?
				>= reserve
					.saturating_add(data.len() as u64)
					.saturating_add(4096),
			"LOSS RISK: rejection disk reserve reached"
		);
		let path = dir.join(format!("{name}.zlib"));
		let mut file = fs::File::create(&path)?;
		file.write_all(data)?;
		file.sync_all()?;
		storage::sync_dir(&dir)?;
		atomic(
			&path.with_extension("error.json"),
			&json!({"at":Utc::now(),"error":error,"compressed_bytes":data.len(),"schema":"unknown (decompression/JSON rejected)","retained":path}),
		)?;
		gate.pass(Step::RejectedWritten)?;
		Ok(path)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::Value;
	use std::sync::{
		Arc,
		atomic::{AtomicBool, Ordering::Relaxed},
	};

	#[test]
	fn rejected_wire_is_durable_bounded_and_repeatable() -> Result<()> {
		let d = tempfile::tempdir()?;
		let gate = Gate::default();
		let rejected = |name| Rejected {
			name,
			data: b"broken",
			error: "fixture",
		};
		let path = rejected(1).retain(d.path(), 0, &gate)?;
		// A partial first attempt is replaced, not duplicated.
		fs::write(&path, b"bro")?;
		assert_eq!(rejected(1).retain(d.path(), 0, &gate)?, path);
		assert_eq!(fs::read(&path)?, b"broken");
		assert_eq!(fs::read_dir(d.path().join("rejected"))?.count(), 2);
		rejected(12).retain(d.path(), 0, &gate)?;
		assert_eq!(fs::read_dir(d.path().join("rejected"))?.count(), 4);
		rejected(3)
			.retain(d.path(), u64::MAX - 4096, &gate)
			.unwrap_err();
		Ok(())
	}

	fn events(root: &Path) -> Result<Vec<Value>> {
		Ok(fs::read_to_string(root.join(FILE))?
			.lines()
			.map(serde_json::from_str)
			.collect::<serde_json::Result<_>>()?)
	}

	#[test]
	fn kinds_are_shown_and_stored_with_the_same_names() -> Result<()> {
		for (kind, name) in [
			(CaptureEventKind::CaptureReceipt, "capture_receipt"),
			(CaptureEventKind::EventsOmitted, "events_omitted"),
			(CaptureEventKind::Reconnect, "reconnect"),
		] {
			assert_eq!(kind.to_string(), name);
			assert_eq!(serde_json::to_value(kind)?, name);
			assert_eq!(
				serde_json::from_value::<CaptureEventKind>(name.into())?,
				kind
			);
		}
		let newer: CaptureEventKind = serde_json::from_value("capture_paused".into())?;
		assert_eq!(newer, CaptureEventKind::Other);
		Ok(())
	}

	fn second(n: i64) -> DateTime<Utc> {
		DateTime::from_timestamp(1_700_000_000 + n, 0).unwrap()
	}

	/// A log whose `step` fails while the returned flag is set.
	fn failing(root: &Path, step: Step) -> (EventLog, Arc<AtomicBool>) {
		let refuse = Arc::new(AtomicBool::new(true));
		let seen = Arc::clone(&refuse);
		let gate = Gate::new(move |at| {
			if at == step && seen.load(Relaxed) {
				return Err(std::io::ErrorKind::PermissionDenied.into());
			}
			Ok(())
		});
		(EventLog::new(root, gate), refuse)
	}

	#[test]
	fn unwritable_events_keep_their_order_and_times() -> Result<()> {
		let d = tempfile::tempdir()?;
		let (log, refuse) = failing(d.path(), Step::Events);
		for n in 0..5 {
			log.record_at(
				CaptureEventKind::CaptureLoss,
				&format!("loss {n}"),
				second(n),
				None,
			);
		}
		assert!(log.flush().is_err());
		assert!(!d.path().join(FILE).exists());
		refuse.store(false, Relaxed);
		log.flush()?;
		log.record_at(
			CaptureEventKind::CaptureReceipt,
			"later",
			second(9),
			Some(second(8)),
		);
		let events = events(d.path())?;
		let times: Vec<_> = events.iter().map(|event| event["at"].clone()).collect();
		assert_eq!(times, [0, 1, 2, 3, 4, 9].map(|n| json!(second(n))));
		assert_eq!(events[5]["last_durable_at"], json!(second(8)));
		Ok(())
	}

	#[test]
	fn an_append_of_unknown_result_is_neither_repeated_nor_lost() -> Result<()> {
		let d = tempfile::tempdir()?;
		let (log, refuse) = failing(d.path(), Step::EventsWritten);
		// The append succeeds, but its result is an error.
		log.record_at(CaptureEventKind::CaptureLoss, "first", second(1), None);
		log.record_at(CaptureEventKind::CaptureLoss, "second", second(2), None);
		assert_eq!(events(d.path())?.len(), 1);
		assert!(log.flush().is_err());
		refuse.store(false, Relaxed);
		log.flush()?;
		log.flush()?;
		let details: Vec<_> = events(d.path())?
			.iter()
			.map(|event| event["detail"].clone())
			.collect();
		assert_eq!(details, ["first", "second"]);

		// Only part of a line arrived.
		refuse.store(true, Relaxed);
		let length = fs::metadata(d.path().join(FILE))?.len();
		log.record_at(CaptureEventKind::CaptureLoss, "third", second(3), None);
		fs::OpenOptions::new()
			.write(true)
			.open(d.path().join(FILE))?
			.set_len(length + 10)?;
		refuse.store(false, Relaxed);
		log.flush()?;
		let text = fs::read_to_string(d.path().join(FILE))?;
		assert_eq!(text.lines().count(), 4);
		assert_eq!(text.matches("third").count(), 1);
		let last: Value = serde_json::from_str(text.lines().last().unwrap())?;
		assert_eq!(last["detail"], "third");
		Ok(())
	}

	#[test]
	fn a_full_queue_keeps_the_first_interruption_and_the_newest_state() -> Result<()> {
		let d = tempfile::tempdir()?;
		let (log, refuse) = failing(d.path(), Step::Events);
		let mut at = 0;
		let mut record = |kind| {
			at += 1;
			log.record_at(kind, "fixture", second(at), None);
		};
		record(CaptureEventKind::CaptureStart);
		for _ in 0..MAX_PENDING {
			record(CaptureEventKind::Rejected);
			record(CaptureEventKind::CaptureReceipt);
			record(CaptureEventKind::CaptureLoss);
		}
		record(CaptureEventKind::CaptureReceipt);
		assert_eq!(log.pending().events.len(), MAX_PENDING);
		refuse.store(false, Relaxed);
		log.flush()?;
		let events = events(d.path())?;
		assert_eq!(events[0]["kind"], "capture_start");
		let newest = &events[events.len() - 2];
		assert_eq!(newest["kind"], "capture_receipt");
		assert_eq!(newest["at"], json!(second(at)));
		// No receipt closes the interval before the newest one does.
		assert_eq!(
			events
				.iter()
				.filter(|event| event["kind"] == "capture_receipt")
				.count(),
			1
		);
		let omitted = events.last().unwrap();
		assert_eq!(omitted["kind"], "events_omitted");
		let dropped = 3 * MAX_PENDING + 2 - MAX_PENDING;
		assert!(
			omitted["detail"]
				.as_str()
				.unwrap()
				.starts_with(&dropped.to_string()),
			"{omitted}"
		);
		Ok(())
	}
}
