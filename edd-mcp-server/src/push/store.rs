//! Subscriptions, pending deliveries and companion context in one `SQLite` file.
//! The schema is shared with earlier event servers and must stay readable.
use super::{Filter, companion, invalid, iso, refused, webhook::Target};
use anyhow::{Context, Result, ensure};
use edd_events::{JournalEvent, STREAM_SCHEMA_VERSION, StreamMessage};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

const MAX_SUBSCRIPTIONS: i64 = 8;
pub(super) const MAX_PENDING: i64 = 64;
const MAX_ATTEMPTS: i64 = 4;

pub(super) struct Store {
	db: Connection,
	connected: bool,
	latest: Option<u64>,
	last_kind: Option<String>,
	last_observed_at: Option<String>,
	errors: u64,
	dropped: u64,
}

pub(super) struct Due {
	pub(super) target: Target,
	pub(super) event_id: String,
	pub(super) body: Vec<u8>,
	pub(super) attempts: i64,
}

fn write(db: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
	db.transaction_with_behavior(TransactionBehavior::Immediate)
}

fn read_context(db: &Connection) -> Result<Value> {
	let document: String = db.query_row(
		"SELECT document FROM companion_state WHERE id=1",
		[],
		|row| row.get(0),
	)?;
	Ok(serde_json::from_str(&document)?)
}

/// Keep the newest 100 finished deliveries.
fn prune(db: &Connection) -> rusqlite::Result<usize> {
	db.execute(
		"DELETE FROM delivery_evidence WHERE rowid IN (SELECT rowid FROM delivery_evidence
			WHERE state IN ('accepted','failed','cancelled')
			ORDER BY captured_at DESC,rowid DESC LIMIT -1 OFFSET 100)",
		[],
	)
}

fn cancel(db: &Connection, id: &str) -> rusqlite::Result<usize> {
	db.execute(
		"UPDATE delivery_evidence SET state='cancelled'
			WHERE subscription_id=? AND state IN ('pending','retry')",
		[id],
	)?;
	db.execute("DELETE FROM subscriptions WHERE id=?", [id])
}

/// The delivered form of an event. Raw payloads and free text stay out.
fn project(event: &JournalEvent) -> Option<Value> {
	let observed_at = event.observed_at.as_deref()?;
	if event.replay
		|| !edd_events::valid_event_type(&event.kind)
		|| !(1..=256).contains(&event.id.len())
		|| event.payload["event"] != *event.kind
		|| companion::time(observed_at).is_none()
	{
		return None;
	}
	Some(json!({
		"eventId": format!("evt_{}", event.id),
		"name": super::NAME,
		"timestamp": observed_at,
		"data": {
			"kind": event.kind,
			"sequence": event.sequence,
			"observed_at": observed_at,
			"summary": format!("Journal event {} received.", event.kind),
		},
		"cursor": null,
	}))
}

impl Store {
	pub(super) fn open(file: &Path) -> Result<Self> {
		let db = Connection::open(file).context("cannot open the event store")?;
		db.execute_batch(
			"PRAGMA foreign_keys=ON;
			CREATE TABLE IF NOT EXISTS subscriptions (
				id TEXT PRIMARY KEY, url TEXT NOT NULL, secret TEXT NOT NULL,
				old_secret TEXT, rotation_until REAL NOT NULL DEFAULT 0,
				arguments TEXT NOT NULL, expires REAL NOT NULL,
				after_sequence INTEGER NOT NULL, captured INTEGER NOT NULL DEFAULT 0,
				delivered INTEGER NOT NULL DEFAULT 0, failed INTEGER NOT NULL DEFAULT 0,
				backlog_dropped INTEGER NOT NULL DEFAULT 0);
			CREATE TABLE IF NOT EXISTS outbox (
				subscription_id TEXT NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
				event_id TEXT NOT NULL, body BLOB NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
				due REAL NOT NULL, PRIMARY KEY(subscription_id,event_id));
			CREATE TABLE IF NOT EXISTS delivery_evidence (
				subscription_id TEXT NOT NULL, event_id TEXT NOT NULL,
				event TEXT NOT NULL, captured_at REAL NOT NULL,
				attempted_at REAL, state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
				http_status INTEGER, PRIMARY KEY(subscription_id,event_id));
			CREATE TABLE IF NOT EXISTS companion_state (
				id INTEGER PRIMARY KEY CHECK(id=1), document TEXT NOT NULL);
			CREATE TABLE IF NOT EXISTS followed_commander (
				id INTEGER PRIMARY KEY CHECK(id=1), commander TEXT NOT NULL);",
		)?;
		let has_dropped: bool = db.query_row(
			"SELECT EXISTS(SELECT 1 FROM pragma_table_info('subscriptions') WHERE \
			name='backlog_dropped')",
			[],
			|row| row.get(0),
		)?;
		if !has_dropped {
			db.execute_batch(
				"ALTER TABLE subscriptions ADD COLUMN backlog_dropped INTEGER NOT NULL \
				DEFAULT 0",
			)?;
		}
		db.execute(
			"INSERT OR IGNORE INTO companion_state(id,document) VALUES(1,?)",
			[companion::empty().to_string()],
		)?;
		Ok(Self {
			db,
			connected: false,
			latest: None,
			last_kind: None,
			last_observed_at: None,
			errors: 0,
			dropped: 0,
		})
	}

	/// The commander whose objective, notes and events are in this file.
	pub(super) fn commander(&self) -> Result<Option<String>> {
		let sql = "SELECT commander FROM followed_commander WHERE id=1";
		Ok(self.db.query_row(sql, [], |row| row.get(0)).optional()?)
	}

	/// Follow this commander, and from then on no other.
	pub(super) fn follow(&self, commander: &str) -> Result<()> {
		self.db.execute(
			"INSERT OR IGNORE INTO followed_commander(id,commander) VALUES(1,?)",
			[commander],
		)?;
		let followed = self.commander()?;
		ensure!(
			followed.as_deref() == Some(commander),
			"this event state directory belongs to commander {}; use another --event-state-dir",
			followed.unwrap_or_default()
		);
		Ok(())
	}

	/// Record that the event stream ended, with an error if it `failed`.
	pub(super) fn disconnected(&mut self, failed: bool) {
		self.connected = false;
		self.errors += u64::from(failed);
	}

	/// Check that a subscription may start and return its current secret.
	pub(super) fn admit(&self, id: &str, now: f64) -> Result<Option<String>> {
		ensure!(
			self.connected && self.latest.is_some(),
			refused("Live Eddington stream is not connected")
		);
		let secret: Option<String> = self
			.db
			.query_row("SELECT secret FROM subscriptions WHERE id=?", [id], |row| {
				row.get(0)
			})
			.optional()?;
		let active: i64 = self.db.query_row(
			"SELECT COUNT(*) FROM subscriptions WHERE expires>?",
			[now],
			|row| row.get(0),
		)?;
		ensure!(
			secret.is_some() || active < MAX_SUBSCRIPTIONS,
			refused("Subscription capacity reached")
		);
		Ok(secret)
	}

	/// Save a verified subscription, or refresh it with its counters intact.
	pub(super) fn activate(
		&mut self,
		target: &Target,
		filter: &Filter,
		expires: f64,
		now: f64,
	) -> Result<()> {
		let latest = self
			.latest
			.filter(|_| self.connected && expires > now)
			.ok_or_else(|| {
				refused("Stream disconnected or subscription expired during verification")
			})?;
		let tx = write(&mut self.db)?;
		tx.execute("DELETE FROM subscriptions WHERE expires<=?", [now])?;
		tx.execute(
			"INSERT INTO subscriptions
				(id,url,secret,old_secret,rotation_until,arguments,expires,after_sequence)
				VALUES (?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET
				secret=excluded.secret,old_secret=excluded.old_secret,
				rotation_until=excluded.rotation_until,expires=excluded.expires",
			params![
				target.id,
				target.url,
				target.secret,
				target.old_secret,
				if target.old_secret.is_some() {
					now + 60.0
				} else {
					0.0
				},
				serde_json::to_string(filter)?,
				expires,
				i64::try_from(latest)?,
			],
		)?;
		tx.commit()?;
		Ok(())
	}

	pub(super) fn unsubscribe(&mut self, id: &str) -> Result<()> {
		let tx = write(&mut self.db)?;
		cancel(&tx, id)?;
		prune(&tx)?;
		tx.commit()?;
		Ok(())
	}

	pub(super) fn context(&self) -> Result<Value> {
		read_context(&self.db)
	}

	pub(super) fn edit_context(
		&mut self,
		edit: impl FnOnce(&mut Value, Option<u64>) -> Result<()>,
	) -> Result<Value> {
		let latest = self.latest;
		let tx = write(&mut self.db)?;
		let mut context = read_context(&tx)?;
		edit(&mut context, latest)?;
		tx.execute(
			"UPDATE companion_state SET document=? WHERE id=1",
			[context.to_string()],
		)?;
		tx.commit()?;
		Ok(context)
	}

	/// Apply one stream message.
	///
	/// # Errors
	/// Fails when the stream must be reopened: a contract mismatch or a gap.
	pub(super) fn message(&mut self, message: StreamMessage, now: f64) -> Result<()> {
		match message {
			StreamMessage::Ready {
				schema_version,
				live_only,
				latest_sequence,
			} => {
				ensure!(
					schema_version == STREAM_SCHEMA_VERSION && live_only,
					"event stream contract mismatch"
				);
				self.connected = true;
				self.latest = Some(latest_sequence);
			}
			StreamMessage::Lagged { dropped } => {
				self.dropped += dropped;
				anyhow::bail!("event stream lagged; missed events cannot be replayed");
			}
			StreamMessage::Event { event } => self.event(&event, now)?,
			StreamMessage::Snapshot { .. } => {}
		}
		Ok(())
	}

	fn event(&mut self, event: &JournalEvent, now: f64) -> Result<()> {
		let Some(mut projected) = project(event) else {
			return Ok(());
		};
		if !self.connected || self.latest.is_none_or(|latest| event.sequence <= latest) {
			return Ok(());
		}
		self.latest = Some(event.sequence);
		self.last_kind = Some(event.kind.clone());
		self.last_observed_at.clone_from(&event.observed_at);
		projected["data"]["context"] = self.edit_context(|context, _| {
			companion::observe(context, event);
			Ok(())
		})?;
		if let Some(commander) = self.commander()? {
			projected["data"]["commander"] = commander.into();
		}
		let event_id = projected["eventId"].as_str().unwrap_or_default().to_owned();
		let body = projected.to_string();
		let tx = write(&mut self.db)?;
		let subscriptions = tx
			.prepare(
				"SELECT id,arguments,captured FROM subscriptions \
				WHERE expires>? AND after_sequence<?",
			)?
			.query_map(params![now, i64::try_from(event.sequence)?], |row| {
				Ok((
					row.get::<_, String>(0)?,
					row.get::<_, String>(1)?,
					row.get::<_, u64>(2)?,
				))
			})?
			.collect::<rusqlite::Result<Vec<_>>>()?;
		for (id, arguments, captured) in subscriptions {
			let filter: Filter = serde_json::from_str(&arguments)?;
			if !filter.types.contains(&event.kind)
				|| filter.max_events.is_some_and(|limit| captured >= limit)
			{
				continue;
			}
			let pending: i64 = tx.query_row(
				"SELECT COUNT(*) FROM outbox WHERE subscription_id=?",
				[&id],
				|row| row.get(0),
			)?;
			if pending >= MAX_PENDING {
				tx.execute(
					"UPDATE subscriptions SET backlog_dropped=backlog_dropped+1 \
					WHERE id=?",
					[&id],
				)?;
				continue;
			}
			let inserted = tx.execute(
				"INSERT \
				OR IGNORE INTO outbox(subscription_id,event_id,body,due) \
				VALUES(?,?,?,?)",
				params![id, event_id, body.as_bytes(), now],
			)?;
			if inserted > 0 {
				tx.execute(
					"UPDATE subscriptions SET captured=captured+1 WHERE id=?",
					[&id],
				)?;
				tx.execute(
					"INSERT OR IGNORE INTO delivery_evidence
						(subscription_id,event_id,event,captured_at,state) VALUES(?,?,?,?,'pending')",
					params![id, event_id, body, now],
				)?;
			}
		}
		tx.commit()?;
		Ok(())
	}

	/// Drop expired subscriptions and take the oldest delivery that is due.
	pub(super) fn due(&mut self, now: f64) -> Result<Option<Due>> {
		let tx = write(&mut self.db)?;
		tx.execute(
			"UPDATE delivery_evidence SET state='cancelled' WHERE state IN ('pending','retry')
				AND subscription_id IN (SELECT id FROM subscriptions WHERE expires<=?)",
			[now],
		)?;
		tx.execute("DELETE FROM subscriptions WHERE expires<=?", [now])?;
		prune(&tx)?;
		let due = tx
			.query_row(
				"SELECT s.id,s.url,s.secret,CASE WHEN s.rotation_until>?1 THEN s.old_secret END,
						o.event_id,o.body,o.attempts
					FROM outbox o JOIN subscriptions s ON s.id=o.subscription_id
					WHERE o.due<=?1 ORDER BY o.due,o.rowid LIMIT 1",
				[now],
				|row| {
					Ok(Due {
						target: Target {
							id: row.get(0)?,
							url: row.get(1)?,
							secret: row.get(2)?,
							old_secret: row.get(3)?,
						},
						event_id: row.get(4)?,
						body: row.get(5)?,
						attempts: row.get(6)?,
					})
				},
			)
			.optional()?;
		tx.commit()?;
		Ok(due)
	}

	/// Record one attempt. `status` is 0 when the callback could not be reached.
	pub(super) fn delivered(&mut self, due: &Due, status: u16, now: f64) -> Result<&'static str> {
		let attempts = due.attempts + 1;
		let accepted = (200..300).contains(&status);
		let terminal = accepted
			|| ((400..500).contains(&status) && !matches!(status, 408 | 429))
			|| attempts >= MAX_ATTEMPTS;
		let state = match (accepted, terminal) {
			(true, _) => "accepted",
			(false, true) => "failed",
			(false, false) => "retry",
		};
		let id = &due.target.id;
		let tx = write(&mut self.db)?;
		tx.execute(
			"UPDATE delivery_evidence SET attempted_at=?,state=?,attempts=?,http_status=?
				WHERE subscription_id=? AND event_id=?",
			params![now, state, attempts, status, id, due.event_id],
		)?;
		if terminal {
			tx.execute(
				"DELETE FROM outbox WHERE subscription_id=? AND event_id=?",
				params![id, due.event_id],
			)?;
			tx.execute(
				if accepted {
					"UPDATE subscriptions SET delivered=delivered+1 WHERE id=?"
				} else {
					"UPDATE subscriptions SET failed=failed+1 WHERE id=?"
				},
				[id],
			)?;
			// Gone: the receiver no longer wants this subscription.
			if status == 410 {
				cancel(&tx, id)?;
			}
		} else {
			tx.execute(
				"UPDATE outbox SET attempts=?1,due=?2+(1<<?1) \
				WHERE subscription_id=?3 AND event_id=?4",
				params![attempts, now, id, due.event_id],
			)?;
		}
		prune(&tx)?;
		tx.commit()?;
		Ok(state)
	}

	pub(super) fn status(&self, now: f64) -> Result<Value> {
		let pending: i64 = self
			.db
			.query_row("SELECT COUNT(*) FROM outbox", [], |row| row.get(0))?;
		let json_column = |row: &rusqlite::Row<'_>, index: usize| -> rusqlite::Result<Value> {
			Ok(serde_json::from_str(&row.get::<_, String>(index)?).unwrap_or_default())
		};
		let subscriptions = self
			.db
			.prepare(
				"SELECT arguments,expires,captured,delivered,failed,backlog_dropped
					FROM subscriptions WHERE expires>?",
			)?
			.query_map([now], |row| {
				Ok(json!({
					"arguments": json_column(row, 0)?,
					"expires": iso(row.get(1)?),
					"captured": row.get::<_, i64>(2)?,
					"delivered": row.get::<_, i64>(3)?,
					"failed": row.get::<_, i64>(4)?,
					"backlog_dropped": row.get::<_, i64>(5)?,
				}))
			})?
			.collect::<rusqlite::Result<Vec<_>>>()?;
		let recent = self
			.db
			.prepare(
				"SELECT event,captured_at,attempted_at,state,attempts,http_status
					FROM delivery_evidence ORDER BY captured_at DESC,rowid DESC LIMIT 10",
			)?
			.query_map([], |row| {
				Ok(json!({
					"event": json_column(row, 0)?,
					"captured_at": iso(row.get(1)?),
					"attempted_at": row.get::<_, Option<f64>>(2)?.map(iso),
					"state": row.get::<_, String>(3)?,
					"attempts": row.get::<_, i64>(4)?,
					"http_status": row.get::<_, Option<i64>>(5)?,
				}))
			})?
			.collect::<rusqlite::Result<Vec<_>>>()?;
		Ok(json!({
			"stream_connected": self.connected,
			"latest_sequence": self.latest,
			"last_event_kind": self.last_kind,
			"last_event_observed_at": self.last_observed_at,
			"connection_errors": self.errors,
			"stream_dropped": self.dropped,
			"pending_deliveries": pending,
			"subscriptions": subscriptions,
			"companion_context": self.context()?,
			"recent_deliveries": recent,
			"delivery": "Webhook receipt is separate from chat task execution and voice playback; no historical replay.",
		}))
	}

	#[cfg(test)]
	pub(super) fn db(&self) -> &Connection {
		&self.db
	}
}

/// Validate and normalize subscription arguments.
pub(super) fn filter(mut filter: Filter) -> Result<Filter> {
	ensure!(
		(1..=64).contains(&filter.types.len())
			&& filter
				.types
				.iter()
				.all(|kind| edd_events::valid_event_type(kind))
			&& filter
				.max_events
				.is_none_or(|limit| (1..=20).contains(&limit)),
		invalid("Choose 1–64 journal types; max_events is 1–20 or null for ongoing monitoring")
	);
	filter.types.sort_unstable();
	filter.types.dedup();
	Ok(filter)
}
