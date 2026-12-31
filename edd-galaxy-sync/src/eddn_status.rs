//! How the worker that merges live EDDN messages shows its state in the database.
//!
//! A *worker* takes captured messages from the spool and merges them. Its progress is in
//! files beside the spool, which other hosts cannot see. So it also writes its position to a
//! row of the table `edda_galaxy.eddn_worker_status`, and its latest outcomes to
//! `edda_galaxy.eddn_recent_outcome`.
//!
//! In both tables, the columns `host` and `root` say which worker it is: [`worker_host`], and
//! the path of its root without symbolic links. A reader can tell from `updated_at`
//! of the status row and [`HEARTBEAT`] whether the worker still runs: a row that is much older
//! belongs to a worker that stopped or cannot reach the database.
//!
//! The status is for information only. The worker writes it after it has published its
//! position in the spool. If the write fails, it logs that, tries again later and goes on
//! merging.
use crate::database::{
	self, Cause, Connection,
	worker_status::{Status, save},
};
use chrono::{DateTime, Utc};
use serde_json::{Map, Number, Value, json};
use std::{
	collections::VecDeque,
	io::Read,
	path::Path,
	time::{Duration, Instant},
};

/// Newest outcomes retained per worker, in memory and in the database.
pub(crate) const RECENT_OUTCOMES: u64 = 256;
/// How often a worker without new messages refreshes its status row: every 15 seconds.
///
/// This lets a reader tell a worker that has nothing to do from one that stopped.
pub const HEARTBEAT: Duration = Duration::from_secs(15);
/// A failed write is retried after one heartbeat, well inside the readers'
/// stale threshold, so one transient failure does not report a stale worker.
const RETRY_AFTER: Duration = HEARTBEAT;
const TEXT_BYTES: usize = 256;
const KEY_BYTES: usize = 64;
const HOST_BYTES: usize = 255;
/// Longest serialized number kept. PostgreSQL stores JSON numbers as
/// `numeric` and prints them positionally, so `1e300` would grow to hundreds
/// of digits; numbers with an exponent or this many bytes are dropped.
const NUMBER_BYTES: usize = 32;
const EXCERPT_BYTES: usize = 6 * 1024;
const REPORT_BYTES: usize = 4 * 1024;
const LISTENER_BYTES: usize = 4 * 1024;

/// The name of this host, as in the status row of a worker that runs here.
///
/// Two hosts may use the same path for their spool, so a worker is identified by both.
///
/// It is the part of the host name before the first dot, in lowercase. On some systems the
/// rest follows the current network, for example `.local` or `.lan`, and one worker would get
/// several rows. If the name cannot be read, the result is `unknown-host`.
#[must_use]
pub fn worker_host() -> String {
	let name = whoami::fallible::hostname().unwrap_or_default();
	host_label(&name)
}

fn host_label(name: &str) -> String {
	let label = name.split('.').next().unwrap_or_default().to_lowercase();
	let name = truncate(&strip_nul(&label), HOST_BYTES).to_owned();
	if name.is_empty() {
		"unknown-host".into()
	} else {
		name
	}
}

/// Bounded fields of one captured envelope, taken before projection.
pub(crate) struct Observed {
	pub(crate) schema: Option<String>,
	pub(crate) system: Option<String>,
	pub(crate) gateway_at: Option<DateTime<Utc>>,
	pub(crate) excerpt: Value,
}

/// What became of one message.
pub(crate) struct Outcome {
	pub(crate) sequence: u64,
	pub(crate) recorded_at: DateTime<Utc>,
	pub(crate) classification: String,
	pub(crate) report: Value,
	pub(crate) observed: Observed,
}

pub(crate) struct Publisher {
	host: String,
	root: Option<String>,
	listener: crate::capture_history::ListenerReader,
	scope_hash: String,
	started_at: DateTime<Utc>,
	recent: VecDeque<Outcome>,
	written: Option<(u64, Instant)>,
	retry_at: Option<Instant>,
}

impl Publisher {
	pub(crate) fn new(root: &Path, scope_hash: String) -> Self {
		let canonical = root
			.canonicalize()
			.ok()
			.and_then(|path| path.into_os_string().into_string().ok())
			.filter(|path| (1..=4096).contains(&path.len()) && !path.contains('\0'));
		if canonical.is_none() {
			eprintln!(
				"warning: the dashboard does not get the status of the EDDN worker, because the path of its root cannot be resolved, is too long or is not UTF-8"
			);
		}
		Self {
			host: worker_host(),
			root: canonical,
			listener: crate::capture_history::ListenerReader::new(root),
			scope_hash,
			started_at: Utc::now(),
			recent: VecDeque::new(),
			written: None,
			retry_at: None,
		}
	}

	/// Records one completed outcome in memory. No I/O.
	pub(crate) fn observe(&mut self, sequence: u64, observed: Observed, report: &Value) {
		if self.root.is_none() {
			return;
		}
		if self.recent.back().is_some_and(|o| o.sequence >= sequence) {
			self.recent.clear();
		}
		self.recent.push_back(Outcome {
			sequence,
			recorded_at: Utc::now(),
			classification: classification(report),
			report: bounded_report(report),
			observed,
		});
		while self.recent.len() as u64 > RECENT_OUTCOMES {
			self.recent.pop_front();
		}
	}

	/// Publishes the final status of a drain or interrupt, ignoring the retry
	/// backoff so a recent failure cannot leave the database row behind the
	/// file ACK when the worker exits.
	pub(crate) async fn publish_final(
		&mut self,
		db: &mut Connection,
		ack: u64,
		captured: impl FnOnce(u64) -> (u64, Option<Value>),
	) {
		self.retry_at = None;
		self.publish(db, ack, captured).await;
	}

	/// Publishes the status when the published ACK advanced or the heartbeat
	/// is due. `captured` reads the queue's newest sequence and the outcome
	/// totals, and runs only when a write is due. Never fails: errors are
	/// logged and retried later.
	pub(crate) async fn publish(
		&mut self,
		db: &mut Connection,
		ack: u64,
		captured: impl FnOnce(u64) -> (u64, Option<Value>),
	) {
		let Some(root) = self.root.as_deref() else {
			return;
		};
		let now = Instant::now();
		if self.retry_at.is_some_and(|at| now < at) {
			return;
		}
		let due = self
			.written
			.is_none_or(|(written, at)| written != ack || now.duration_since(at) >= HEARTBEAT);
		if !due {
			return;
		}
		let listener = self.listener.read();
		let (captured, outcome_totals) = captured(ack);
		let mut status = Status {
			host: &self.host,
			root,
			scope_hash: &self.scope_hash,
			ack,
			captured: captured.max(ack),
			listener: listener.as_ref(),
			started_at: self.started_at,
			totals: outcome_totals.as_ref(),
		};
		// The buffer never exceeds RECENT_OUTCOMES, so neither does one write.
		let outcomes: Vec<&Outcome> = self.recent.iter().filter(|o| o.sequence <= ack).collect();
		let mut result = save(db, &status, &outcomes, RECENT_OUTCOMES).await;
		let optional = !outcomes.is_empty() || status.totals.is_some();
		let rejected = |error: &anyhow::Error| Cause::of(error) == Some(Cause::RejectedValue);
		if result.as_ref().is_err_and(rejected) && optional {
			// One unstorable value must not hold the status row hostage.
			status.totals = None;
			result = save(db, &status, &[], RECENT_OUTCOMES).await;
		}
		// Attempted outcomes are dropped either way, so a failing row is
		// never retried.
		while self.recent.front().is_some_and(|o| o.sequence <= ack) {
			self.recent.pop_front();
		}
		match result {
			Ok(()) => {
				if self.retry_at.take().is_some() {
					eprintln!("The dashboard gets the status of the EDDN worker again");
				}
				self.written = Some((ack, now));
			}
			Err(error) => {
				database::settle(db).await;
				if self.retry_at.is_none() {
					if Cause::of(&error) == Some(Cause::MissingTable) {
						eprintln!(
							"warning: the dashboard does not get the status of the EDDN worker, because its table is missing; run `eddington galaxy migrate`. Messages are still merged"
						);
					} else {
						eprintln!(
							"warning: the dashboard does not get the status of the EDDN worker; messages are still merged, and this is tried again: {error}"
						);
					}
				}
				self.retry_at = Some(now + RETRY_AFTER);
			}
		}
	}
}

pub(crate) fn read_listener(path: &Path) -> Option<Value> {
	let mut bytes = Vec::new();
	std::fs::File::open(path)
		.ok()?
		.take(LISTENER_BYTES as u64 + 1)
		.read_to_end(&mut bytes)
		.ok()?;
	if bytes.len() > LISTENER_BYTES {
		return None;
	}
	serde_json::from_slice::<Value>(&bytes)
		.ok()
		.map(|value| storable(&value))
		.filter(Value::is_object)
}

fn truncate(text: &str, limit: usize) -> &str {
	if text.len() <= limit {
		return text;
	}
	let mut end = limit;
	while !text.is_char_boundary(end) {
		end -= 1;
	}
	&text[..end]
}

/// PostgreSQL text and jsonb reject U+0000.
fn strip_nul(text: &str) -> std::borrow::Cow<'_, str> {
	if text.contains('\0') {
		text.replace('\0', "").into()
	} else {
		text.into()
	}
}

fn storable_number(number: &Number) -> bool {
	let text = number.to_string();
	text.len() <= NUMBER_BYTES && !text.contains(['e', 'E'])
}

/// A copy PostgreSQL accepts whose jsonb text stays within a small factor of
/// its serialized size: NULs are stripped from strings and keys, and numbers
/// that would print as long digit strings become null.
fn storable(value: &Value) -> Value {
	match value {
		Value::String(text) => Value::String(strip_nul(text).into_owned()),
		Value::Number(number) if !storable_number(number) => Value::Null,
		Value::Array(items) => Value::Array(items.iter().map(storable).collect()),
		Value::Object(fields) => Value::Object(
			fields
				.iter()
				.map(|(key, value)| (strip_nul(key).into_owned(), storable(value)))
				.collect(),
		),
		_ => value.clone(),
	}
}

fn bounded_text(value: &Value) -> Option<String> {
	value
		.as_str()
		.map(|text| truncate(&strip_nul(text), TEXT_BYTES).to_owned())
		.filter(|text| !text.is_empty())
}

fn serialized_len(value: &Value) -> usize {
	value.to_string().len()
}

/// Extracts bounded fields from a parsed envelope. Only scalar top-level
/// message fields and a three-number `StarPos` are kept, within a byte budget
/// for the whole excerpt.
pub(crate) fn observe_envelope(envelope: Option<&Value>) -> Observed {
	let Some(envelope) = envelope else {
		return Observed {
			schema: None,
			system: None,
			gateway_at: None,
			excerpt: json!({"excerpt":true,"message":{}}),
		};
	};
	let header = &envelope["header"];
	let message = &envelope["message"];
	let mut kept_header = Map::new();
	for key in [
		"gameversion",
		"gamebuild",
		"softwareName",
		"softwareVersion",
		"gatewayTimestamp",
	] {
		if let Some(text) = bounded_text(&header[key]) {
			kept_header.insert(key.into(), text.into());
		}
	}
	let schema = bounded_text(&envelope["$schemaRef"]);
	let mut excerpt = json!({"excerpt":true,"$schemaRef":schema,"header":kept_header,"message":{}});
	let mut budget = EXCERPT_BYTES.saturating_sub(serialized_len(&excerpt));
	let mut kept = Map::new();
	if let Some(fields) = message.as_object() {
		// Identity fields first: nearby filtering and system lookup use them.
		let identity = [
			"event",
			"timestamp",
			"StarSystem",
			"SystemName",
			"SystemAddress",
			"StarPos",
		];
		let ordered = identity
			.iter()
			.filter_map(|key| fields.get_key_value(*key))
			.chain(
				fields
					.iter()
					.filter(|(key, _)| !identity.contains(&key.as_str())),
			);
		for (key, value) in ordered {
			let key = strip_nul(key);
			if key.is_empty() || key.len() > KEY_BYTES {
				continue;
			}
			let value = match value {
				Value::String(text) => Value::from(truncate(&strip_nul(text), TEXT_BYTES)),
				Value::Number(number) if storable_number(number) => value.clone(),
				Value::Bool(_) => value.clone(),
				Value::Array(items)
					if key == "StarPos"
						&& items.len() == 3
						&& items
							.iter()
							.all(|item| item.as_number().is_some_and(storable_number)) =>
				{
					value.clone()
				}
				_ => continue,
			};
			let cost = serialized_len(&Value::from(key.as_ref())) + serialized_len(&value) + 2;
			if cost > budget {
				continue;
			}
			budget -= cost;
			kept.insert(key.into_owned(), value);
		}
	}
	excerpt["message"] = Value::Object(kept);
	let system = ["StarSystem", "systemName", "SystemName", "System"]
		.iter()
		.find_map(|key| bounded_text(&message[*key]));
	let gateway_at = header["gatewayTimestamp"]
		.as_str()
		.and_then(|text| DateTime::parse_from_rfc3339(text).ok())
		.map(|at| at.with_timezone(&Utc));
	Observed {
		schema,
		system,
		gateway_at,
		excerpt,
	}
}

pub(crate) fn classification(report: &Value) -> String {
	[
		&report["classification"],
		&report["report"]["classification"],
		&report["report"]["report"]["classification"],
	]
	.into_iter()
	.find_map(|value| {
		value
			.as_str()
			.map(strip_nul)
			.filter(|text| !text.is_empty())
	})
	.map_or_else(|| "unknown".into(), |text| truncate(&text, 64).to_owned())
}

/// The report as stored. Its serialized size bounds the jsonb text to well
/// under the column's limit because [`storable`] removes long numbers.
fn bounded_report(report: &Value) -> Value {
	let report = storable(report);
	let bytes = serialized_len(&report);
	if bytes <= REPORT_BYTES {
		return report;
	}
	json!({"truncated":true,"bytes":bytes,"sequence":report["sequence"],"classification":classification(&report)})
}

#[cfg(test)]
mod tests;
