//! Database copy of the EDDN worker's published checkpoint and its recent
//! outcomes, for readers that cannot see the spool.
//!
//! Writes happen only after the ACK file is published, on the worker's own
//! connection, once per checkpoint (plus an idle heartbeat). The status is
//! diagnostic: a failed write is logged and retried later, and never stops
//! projection. The ACK file is already published when the write starts; the
//! next record waits for the status transaction, whose statements are bounded
//! by `statement_timeout`.
use chrono::{DateTime, Utc};
use serde_json::{Map, Number, Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	collections::VecDeque,
	io::Read,
	path::Path,
	time::{Duration, Instant},
};

/// Newest outcomes retained per worker, in memory and in the database.
pub(crate) const RECENT_OUTCOMES: u64 = 256;
/// An idle worker refreshes `updated_at` this often so readers can tell an
/// idle queue from a stopped worker.
pub const HEARTBEAT: Duration = Duration::from_secs(15);
/// A failed write is retried after one heartbeat, well inside the readers'
/// stale threshold, so one transient failure does not report a stale worker.
const RETRY_AFTER: Duration = HEARTBEAT;
/// How often a worker that started before migration 0061 looks for its column.
const COLUMN_RETRY: Duration = Duration::from_secs(60);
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

/// This host's name, which identifies a worker together with its spool root:
/// two hosts may use the same spool path. Only the first DNS label is kept,
/// lowercased: on some systems the full name follows the current network
/// (`.local`, `.lan`, a VPN domain), which would split one worker's history
/// across rows.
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
	schema: Option<String>,
	system: Option<String>,
	gateway_at: Option<DateTime<Utc>>,
	excerpt: Value,
}

struct Outcome {
	sequence: u64,
	recorded_at: DateTime<Utc>,
	classification: String,
	report: Value,
	observed: Observed,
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
	/// When to try the `outcomes` column again after finding it missing.
	outcomes_retry_at: Option<Instant>,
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
				"warning: EDDN worker status: root has no canonical UTF-8 path; not published"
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
			outcomes_retry_at: None,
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
		db: &mut PgConnection,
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
		db: &mut PgConnection,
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
			totals: self
				.outcomes_retry_at
				.is_none_or(|at| now >= at)
				.then_some(outcome_totals.as_ref().unwrap_or(&Value::Null)),
		};
		// The buffer never exceeds RECENT_OUTCOMES, so neither does one write.
		let outcomes: Vec<&Outcome> = self.recent.iter().filter(|o| o.sequence <= ack).collect();
		let mut result = write(db, &status, &outcomes).await;
		if status.totals.is_some() {
			if result.as_ref().is_err_and(missing_column) {
				if self.outcomes_retry_at.is_none() {
					eprintln!(
						"warning: EDDN worker status: outcome totals are not published; run migrate (migration 0061)"
					);
				}
				self.outcomes_retry_at = Some(now + COLUMN_RETRY);
				status.totals = None;
				result = write(db, &status, &outcomes).await;
			} else if result.is_ok() {
				self.outcomes_retry_at = None;
			}
		}
		let optional =
			!outcomes.is_empty() || status.totals.is_some_and(|totals| !totals.is_null());
		if result.as_ref().is_err_and(rejected_row) && optional {
			// One unstorable value must not hold the status row hostage.
			status.totals = status.totals.map(|_| &Value::Null);
			result = write(db, &status, &[]).await;
		}
		// Attempted outcomes are dropped either way, so a failing row is
		// never retried.
		while self.recent.front().is_some_and(|o| o.sequence <= ack) {
			self.recent.pop_front();
		}
		match result {
			Ok(()) => {
				if self.retry_at.take().is_some() {
					eprintln!("EDDN worker status: publication resumed");
				}
				self.written = Some((ack, now));
			}
			Err(error) => {
				// Send the queued rollback now, not with the next message.
				let _ = db.ping().await;
				if self.retry_at.is_none() {
					if missing_table(&error) {
						eprintln!(
							"warning: EDDN worker status: table missing; run migrate (migration 0058). Projection continues"
						);
					} else {
						eprintln!(
							"warning: EDDN worker status: publication failed; projection continues and the write is retried: {error}"
						);
					}
				}
				self.retry_at = Some(now + RETRY_AFTER);
			}
		}
	}
}

struct Status<'a> {
	host: &'a str,
	root: &'a str,
	scope_hash: &'a str,
	ack: u64,
	captured: u64,
	listener: Option<&'a Value>,
	started_at: DateTime<Utc>,
	/// JSON null when unknown. `None` leaves the column alone, because the
	/// database may lack it.
	totals: Option<&'a Value>,
}

async fn write(
	db: &mut PgConnection,
	status: &Status<'_>,
	outcomes: &[&Outcome],
) -> sqlx::Result<()> {
	let ack = i64::try_from(status.ack).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
	let captured = i64::try_from(status.captured).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
	let mut tx = db.begin().await?;
	// Diagnostic rows: a short wait bound, and no synchronous WAL flush.
	sqlx::raw_sql(
		"SET LOCAL statement_timeout = '2s'; SET LOCAL lock_timeout = '1s'; SET LOCAL synchronous_commit = off",
	)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.eddn_worker_status
			(host, root, scope_hash, ack, captured_through, listener, started_at, updated_at)
		VALUES ($1, $2, $3, $4, $5, $6, $7, now())
		ON CONFLICT (host, root) DO UPDATE SET scope_hash = excluded.scope_hash, ack = excluded.ack,
			captured_through = excluded.captured_through, listener = excluded.listener,
			started_at = excluded.started_at, updated_at = excluded.updated_at",
	)
	.bind(status.host)
	.bind(status.root)
	.bind(status.scope_hash)
	.bind(ack)
	.bind(captured)
	.bind(status.listener.map(sqlx::types::Json))
	.bind(status.started_at)
	.execute(&mut *tx)
	.await?;
	if let Some(totals) = status.totals {
		sqlx::query(
			"UPDATE edda_galaxy.eddn_worker_status SET outcomes = nullif($3, 'null'::jsonb) WHERE host = $1 AND root = $2",
		)
		.bind(status.host)
		.bind(status.root)
		.bind(sqlx::types::Json(totals))
		.execute(&mut *tx)
		.await?;
	}
	if !outcomes.is_empty() {
		let mut sequences = Vec::with_capacity(outcomes.len());
		let mut recorded = Vec::with_capacity(outcomes.len());
		let mut gateway = Vec::with_capacity(outcomes.len());
		let mut schemas = Vec::with_capacity(outcomes.len());
		let mut classifications = Vec::with_capacity(outcomes.len());
		let mut systems = Vec::with_capacity(outcomes.len());
		let mut reports = Vec::with_capacity(outcomes.len());
		let mut excerpts = Vec::with_capacity(outcomes.len());
		for outcome in outcomes {
			sequences.push(
				i64::try_from(outcome.sequence).map_err(|e| sqlx::Error::Encode(Box::new(e)))?,
			);
			recorded.push(outcome.recorded_at);
			gateway.push(outcome.observed.gateway_at);
			schemas.push(outcome.observed.schema.as_deref());
			classifications.push(outcome.classification.as_str());
			systems.push(outcome.observed.system.as_deref());
			reports.push(sqlx::types::Json(&outcome.report));
			excerpts.push(sqlx::types::Json(&outcome.observed.excerpt));
		}
		sqlx::query(
			"INSERT INTO edda_galaxy.eddn_recent_outcome
				(host, root, sequence, recorded_at, gateway_at, schema_ref, classification, system_name, report, excerpt)
			SELECT $1, $2, * FROM unnest($3::bigint[], $4::timestamptz[], $5::timestamptz[], $6::text[],
				$7::text[], $8::text[], $9::jsonb[], $10::jsonb[])
			ON CONFLICT (host, root, sequence) DO UPDATE SET recorded_at = excluded.recorded_at,
				gateway_at = excluded.gateway_at, schema_ref = excluded.schema_ref,
				classification = excluded.classification, system_name = excluded.system_name,
				report = excluded.report, excerpt = excluded.excerpt",
		)
		.bind(status.host)
		.bind(status.root)
		.bind(sequences)
		.bind(recorded)
		.bind(gateway)
		.bind(schemas)
		.bind(classifications)
		.bind(systems)
		.bind(reports)
		.bind(excerpts)
		.execute(&mut *tx)
		.await?;
	}
	// Sequences are contiguous, so this keeps at most RECENT_OUTCOMES rows per
	// worker. Rows above the ACK are left over from before a replay.
	sqlx::query(
		"DELETE FROM edda_galaxy.eddn_recent_outcome
		WHERE host = $1 AND root = $2 AND (sequence <= $3 - $4 OR sequence > $3)",
	)
	.bind(status.host)
	.bind(status.root)
	.bind(ack)
	.bind(i64::try_from(RECENT_OUTCOMES).unwrap_or(i64::MAX))
	.execute(&mut *tx)
	.await?;
	tx.commit().await
}

fn sqlstate(error: &sqlx::Error) -> Option<String> {
	error
		.as_database_error()
		.and_then(sqlx::error::DatabaseError::code)
		.map(std::borrow::Cow::into_owned)
}

fn missing_table(error: &sqlx::Error) -> bool {
	sqlstate(error).as_deref() == Some("42P01")
}

fn missing_column(error: &sqlx::Error) -> bool {
	sqlstate(error).as_deref() == Some("42703")
}

/// The database refused a value (data exception or constraint violation), as
/// opposed to a connection, timeout or schema problem.
fn rejected_row(error: &sqlx::Error) -> bool {
	matches!(error, sqlx::Error::Encode(_))
		|| sqlstate(error).is_some_and(|code| code.starts_with("22") || code.starts_with("23"))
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
mod tests {
	use super::*;

	#[test]
	fn host_keeps_only_the_first_lowercased_label() {
		assert_eq!(host_label("Pasiphae.example.ts.net"), "pasiphae");
		assert_eq!(host_label("pasiphae.local"), "pasiphae");
		assert_eq!(host_label("db-host"), "db-host");
		assert_eq!(host_label(""), "unknown-host");
		assert_eq!(host_label(".local"), "unknown-host");
	}

	#[test]
	fn excerpts_keep_bounded_scalars_and_identity() {
		let long = "x".repeat(10_000);
		let mut message = Map::new();
		message.insert("event".into(), "FSDJump".into());
		message.insert("StarSystem".into(), long.clone().into());
		message.insert("StarPos".into(), json!([1.5, 2, -3]));
		message.insert("SystemAddress".into(), json!(10_477_373_803u64));
		message.insert("Factions".into(), json!([{"Name":"nested"}]));
		message.insert("k".repeat(80), "too long key".into());
		for n in 0..200 {
			message.insert(format!("Field{n}"), long.clone().into());
		}
		let envelope = json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
			"header":{"gameversion":"4.0.0.0","gatewayTimestamp":"2026-01-02T03:04:05.678Z","uploaderID":"private"},
			"message":message,
		});
		let observed = observe_envelope(Some(&envelope));
		let excerpt = &observed.excerpt;
		assert!(excerpt.to_string().len() <= EXCERPT_BYTES);
		assert_eq!(excerpt["message"]["StarPos"], json!([1.5, 2, -3]));
		assert_eq!(
			excerpt["message"]["SystemAddress"],
			json!(10_477_373_803u64)
		);
		assert_eq!(excerpt["message"]["event"], "FSDJump");
		assert!(excerpt["message"].get("Factions").is_none());
		assert!(excerpt["header"].get("uploaderID").is_none());
		assert_eq!(excerpt["header"]["gameversion"], "4.0.0.0");
		assert_eq!(observed.system.as_deref().map(str::len), Some(TEXT_BYTES));
		assert_eq!(
			observed.gateway_at.map(|at| at.timestamp()),
			Some(1_767_323_045)
		);
		assert_eq!(truncate("é", 1), "");
		let empty = observe_envelope(None);
		assert!(empty.schema.is_none() && empty.excerpt["message"] == json!({}));
	}

	/// Values PostgreSQL rejects (U+0000) or expands (exponent numbers).
	fn hostile_envelope() -> Value {
		let mut message = Map::new();
		message.insert("event".into(), "FSD\u{0}Jump".into());
		message.insert("StarSystem".into(), "Sol\u{0}".into());
		message.insert("Key\u{0}".into(), true.into());
		message.insert("StarPos".into(), json!([0.0, 1e300, 0.0]));
		message.insert("Huge".into(), json!(1e300));
		message.insert("Tiny".into(), json!(-1e-300));
		message.insert("SystemAddress".into(), json!(10_477_373_803u64));
		for n in 0..2_000 {
			message.insert(format!("N{n}"), json!(1.5e300));
		}
		json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1\u{0}",
			"header":{"softwareName":"\u{0}\u{0}","gameversion":"4.0\u{0}"},
			"message":message,
		})
	}

	#[test]
	fn excerpts_and_reports_strip_nul_and_drop_exponent_numbers() {
		let observed = observe_envelope(Some(&hostile_envelope()));
		let text = observed.excerpt.to_string();
		assert!(!text.contains("\\u0000"));
		assert!(!text.contains("e300") && !text.contains("e-300"));
		assert_eq!(observed.excerpt["message"]["event"], "FSDJump");
		assert_eq!(observed.excerpt["message"]["Key"], true);
		assert_eq!(observed.excerpt["header"]["gameversion"], "4.0");
		assert!(observed.excerpt["header"].get("softwareName").is_none());
		assert!(observed.excerpt["message"].get("StarPos").is_none());
		assert!(observed.excerpt["message"].get("Huge").is_none());
		assert_eq!(observed.system.as_deref(), Some("Sol"));
		assert_eq!(
			observed.schema.as_deref(),
			Some("https://eddn.edcd.io/schemas/journal/1")
		);
		let report = bounded_report(&json!({
			"sequence":1, "classification":"rej\u{0}ected", "value":1e300, "items":[1, 2e-300],
			"k\u{0}":"v\u{0}",
		}));
		assert_eq!(
			report,
			json!({"sequence":1,"classification":"rejected","value":null,"items":[1,null],"k":"v"})
		);
		assert_eq!(classification(&report), "rejected");
		assert_eq!(strip_nul(&worker_host()).len(), worker_host().len());
	}

	#[test]
	fn reports_classify_every_outcome_shape_and_stay_bounded() {
		let selected = json!({"sequence":1,"report":{"scope":"selected","report":{"classification":"applied"}}});
		let outside = json!({"sequence":2,"report":{"scope":"outside","classification":"ignored_outside_scope"}});
		let rejected = json!({"sequence":3,"classification":"rejected","error":"x".repeat(9000)});
		assert_eq!(classification(&selected), "applied");
		assert_eq!(classification(&outside), "ignored_outside_scope");
		assert_eq!(classification(&json!({})), "unknown");
		let bounded = bounded_report(&rejected);
		assert_eq!(bounded["truncated"], true);
		assert_eq!(bounded["classification"], "rejected");
		assert_eq!(bounded["sequence"], 3);
		assert_eq!(bounded_report(&selected), selected);
	}

	#[test]
	fn memory_keeps_the_newest_outcomes_and_restarts_after_a_replay() {
		let d = tempfile::tempdir().unwrap();
		let mut publisher = Publisher::new(d.path(), "scope".into());
		for n in 1..=RECENT_OUTCOMES + 10 {
			publisher.observe(n, observe_envelope(None), &json!({"sequence":n}));
		}
		assert_eq!(publisher.recent.len() as u64, RECENT_OUTCOMES);
		assert_eq!(publisher.recent.front().map(|o| o.sequence), Some(11));
		publisher.observe(5, observe_envelope(None), &json!({"sequence":5}));
		assert_eq!(publisher.recent.len(), 1);
	}

	/// Owns its disposable database lifecycle; never reads `DATABASE_URL`.
	#[cfg(unix)]
	#[tokio::test]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn hostile_outcomes_are_stored_or_dropped_without_blocking_status() -> anyhow::Result<()>
	{
		let pg = edda_test_support::IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		let spool = tempfile::tempdir()?;
		std::fs::write(
			spool.path().join("listener.json"),
			"{\"note\":\"a\\u0000b\",\"big\":1e300,\"dropped\":3}",
		)?;
		let mut publisher = Publisher::new(spool.path(), "scope".into());
		let host = publisher.host.clone();
		let root = publisher.root.clone().unwrap();
		// NUL strings and exponent numbers in envelopes and reports are stored.
		for n in 1..=3 {
			publisher.observe(
				n,
				observe_envelope(Some(&hostile_envelope())),
				&json!({"sequence":n,"classification":"rejected","error":"bad\u{0}","value":1e300}),
			);
		}
		publisher.publish(&mut db, 3, |_| (5, None)).await;
		assert!(publisher.retry_at.is_none() && publisher.recent.is_empty());
		let (ack, captured, listener): (i64, i64, Value) = sqlx::query_as(
			"SELECT ack, captured_through, listener FROM edda_galaxy.eddn_worker_status
			WHERE host = $1 AND root = $2",
		)
		.bind(&host)
		.bind(&root)
		.fetch_one(&mut db)
		.await?;
		assert_eq!((ack, captured), (3, 5));
		assert_eq!(listener, json!({"note":"ab","big":null,"dropped":3}));
		let stored: Vec<(i64, String, Option<String>, Value)> = sqlx::query_as(
			"SELECT sequence, classification, system_name, excerpt FROM edda_galaxy.eddn_recent_outcome
			WHERE host = $1 AND root = $2 ORDER BY sequence",
		)
		.bind(&host)
		.bind(&root)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(stored.len(), 3);
		assert_eq!(stored[0].1, "rejected");
		assert_eq!(stored[0].2.as_deref(), Some("Sol"));
		assert_eq!(stored[0].3["message"]["event"], "FSDJump");
		let longest: i32 = sqlx::query_scalar(
			"SELECT max(octet_length(excerpt::text)) FROM edda_galaxy.eddn_recent_outcome",
		)
		.fetch_one(&mut db)
		.await?;
		assert!(usize::try_from(longest)? < 16 * 1024);

		// An outcome the database still refuses is dropped once; the status
		// row is written without it and later outcomes are unaffected.
		let mut poisoned = observe_envelope(None);
		poisoned.excerpt = json!({"excerpt":true,"message":{"event":"a\u{0}b"}});
		publisher.recent.push_back(Outcome {
			sequence: 4,
			recorded_at: Utc::now(),
			classification: "applied".into(),
			report: json!({}),
			observed: poisoned,
		});
		publisher.observe(5, observe_envelope(None), &json!({"sequence":5}));
		publisher.publish(&mut db, 5, |_| (5, None)).await;
		assert!(publisher.retry_at.is_none() && publisher.recent.is_empty());
		let (ack, rows): (i64, i64) = sqlx::query_as(
			"SELECT s.ack, (SELECT count(*) FROM edda_galaxy.eddn_recent_outcome o
				WHERE o.host = s.host AND o.root = s.root)
			FROM edda_galaxy.eddn_worker_status s WHERE host = $1 AND root = $2",
		)
		.bind(&host)
		.bind(&root)
		.fetch_one(&mut db)
		.await?;
		assert_eq!((ack, rows), (5, 3));
		publisher.observe(6, observe_envelope(None), &json!({"sequence":6}));
		publisher.publish(&mut db, 6, |_| (6, None)).await;
		let newest: i64 = sqlx::query_scalar(
			"SELECT max(sequence) FROM edda_galaxy.eddn_recent_outcome WHERE host = $1 AND root = $2",
		)
		.bind(&host)
		.bind(&root)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(newest, 6);
		Ok(())
	}
}
