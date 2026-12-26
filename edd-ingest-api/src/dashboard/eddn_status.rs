//! EDDN queue health and recent outcomes published to the database by a
//! worker whose spool this API host cannot read, and the choice between that
//! copy and a local spool.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgPool};
use std::{
	sync::Arc,
	time::{Duration, Instant},
};

/// A status sample older than this reports the worker as stale. The worker
/// refreshes its row at every checkpoint, every 15 seconds when idle, and
/// retries a failed write after 15 seconds.
pub(super) const STALE_AFTER_SECONDS: f64 = 90.0;
const PAGE: i64 = 128;
/// Worker rows considered per read; more live workers than this are unusual.
const ROWS: i64 = 32;
/// The status read shares a small pool with the write timing panel, so it
/// gives up quickly and its result is reused across polls.
const STATUS_DEADLINE: Duration = Duration::from_secs(1);
const BATCH_DEADLINE: Duration = Duration::from_secs(3);
const REUSE_FOR: Duration = Duration::from_secs(1);
const BACKOFF_AFTER_FAILURE: Duration = Duration::from_secs(5);

/// One worker's published status. `age_seconds` is measured by the database
/// clock against the database's own `updated_at`, so no clocks are compared
/// across hosts.
#[derive(Clone)]
pub(super) struct Row {
	pub(super) host: String,
	pub(super) root: String,
	pub(super) ack: i64,
	pub(super) age_seconds: f64,
	worker: Value,
}

#[derive(Clone)]
pub(super) enum Latest {
	/// Newest first, never empty.
	Found(Arc<Vec<Row>>),
	Empty,
	MigrationRequired,
	Unavailable,
}

/// Reads worker rows at most once per [`REUSE_FOR`], one read at a time, and
/// backs off after a failure so polls do not queue on an unreachable database.
pub(crate) struct Reader {
	pool: PgPool,
	cache: tokio::sync::Mutex<Option<(Instant, Latest)>>,
}

impl Reader {
	pub(crate) fn new(pool: PgPool) -> Self {
		Self {
			pool,
			cache: tokio::sync::Mutex::new(None),
		}
	}

	pub(super) fn pool(&self) -> &PgPool {
		&self.pool
	}

	/// Worker rows with ages advanced by the time since they were read.
	pub(super) async fn latest(&self) -> Latest {
		let mut cache = self.cache.lock().await;
		let reusable = cache.as_ref().is_some_and(|(at, latest)| {
			at.elapsed()
				< if matches!(latest, Latest::Unavailable) {
					BACKOFF_AFTER_FAILURE
				} else {
					REUSE_FOR
				}
		});
		if !reusable {
			*cache = Some((Instant::now(), read(&self.pool).await));
		}
		let (at, latest) = cache.as_ref().expect("cache filled above");
		match latest {
			Latest::Found(rows) => {
				let elapsed = at.elapsed().as_secs_f64();
				Latest::Found(Arc::new(
					rows.iter()
						.map(|row| Row {
							age_seconds: row.age_seconds + elapsed,
							..row.clone()
						})
						.collect(),
				))
			}
			other => other.clone(),
		}
	}
}

async fn read(pool: &PgPool) -> Latest {
	let work = async {
		let mut db = pool.acquire().await?;
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL statement_timeout = '1s'")
			.execute(&mut *tx)
			.await?;
		let exists: bool =
			sqlx::query_scalar("SELECT to_regclass('edda_galaxy.eddn_worker_status') IS NOT NULL")
				.fetch_one(&mut *tx)
				.await?;
		if !exists {
			return Ok(None);
		}
		let rows: Vec<(String, String, i64, f64, Value)> = sqlx::query_as(
			"SELECT host, root, ack,
				greatest(extract(epoch FROM clock_timestamp() - updated_at)::float8, 0),
				jsonb_build_object(
					'host', host, 'root', root, 'scope_hash', scope_hash, 'ack', ack::text,
					'captured_through', captured_through::text,
					'pending', (captured_through - ack)::text, 'listener', listener,
					'started_at', started_at, 'updated_at', updated_at)
			FROM edda_galaxy.eddn_worker_status ORDER BY updated_at DESC, host, root LIMIT $1",
		)
		.bind(ROWS)
		.fetch_all(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok::<_, sqlx::Error>(Some(rows))
	};
	match tokio::time::timeout(STATUS_DEADLINE, work).await {
		Ok(Ok(None)) => Latest::MigrationRequired,
		Ok(Ok(Some(rows))) if rows.is_empty() => Latest::Empty,
		Ok(Ok(Some(rows))) => Latest::Found(Arc::new(
			rows.into_iter()
				.map(|(host, root, ack, age_seconds, worker)| Row {
					host,
					root,
					ack,
					age_seconds,
					worker,
				})
				.collect(),
		)),
		_ => Latest::Unavailable,
	}
}

pub(super) fn liveness(age_seconds: f64) -> &'static str {
	if age_seconds <= STALE_AFTER_SECONDS {
		"live"
	} else {
		"stale"
	}
}

/// An opaque, stable name for one worker: its host and spool root. The spool
/// and the database copy of the same worker share it, because they share a
/// sequence space.
pub(super) fn source_id(host: &str, root: &str) -> String {
	let digest = Sha256::new()
		.chain_update(host)
		.chain_update([0])
		.chain_update(root)
		.finalize();
	format!("{digest:x}")[..16].to_owned()
}

/// The spool readable on this API host.
pub(super) struct Local {
	pub(super) host: String,
	pub(super) root: String,
	pub(super) ack: u64,
	/// Local clock: seconds since `ack.json` was last published.
	pub(super) age_seconds: f64,
}

impl Local {
	pub(super) fn id(&self) -> String {
		source_id(&self.host, &self.root)
	}
	fn same_worker(&self, row: &Row) -> bool {
		row.host == self.host && row.root == self.root
	}
}

/// Whether a live local spool can be served without reading the database.
pub(super) fn local_is_enough(local: &Local, requested: Option<&str>) -> bool {
	local.age_seconds <= STALE_AFTER_SECONDS && requested.is_none_or(|id| id == local.id())
}

pub(super) enum Choice<'a> {
	Spool,
	Database(&'a Row),
}

/// Picks one source and keeps it while it stays live, so polls from one
/// client never mix sequences from different workers.
///
/// 1. The client's current source, unless it went stale while another is live.
/// 2. The local spool when live. Its worker's own database row (same host and
///    root) counts toward liveness, since an idle worker leaves `ack.json`
///    unchanged but refreshes that row.
/// 3. Otherwise the most recently updated worker, by age.
///
/// A local spool whose `ack.json` is behind the database row of the same
/// worker is not that worker's current spool and is not used.
pub(super) fn choose<'a>(
	local: Option<&Local>,
	rows: &'a [Row],
	requested: Option<&str>,
) -> Option<(String, Choice<'a>, f64)> {
	let local = local.filter(|local| {
		!rows.iter().any(|row| {
			local.same_worker(row) && row.ack > i64::try_from(local.ack).unwrap_or(i64::MAX)
		})
	});
	let mut candidates: Vec<(String, Choice<'a>, f64)> = Vec::new();
	if let Some(local) = local {
		let age = rows
			.iter()
			.filter(|row| local.same_worker(row))
			.map(|row| row.age_seconds)
			.fold(local.age_seconds, f64::min);
		candidates.push((local.id(), Choice::Spool, age));
	}
	for row in rows {
		if local.is_some_and(|local| local.same_worker(row)) {
			continue;
		}
		candidates.push((
			source_id(&row.host, &row.root),
			Choice::Database(row),
			row.age_seconds,
		));
	}
	let live = |age: f64| age <= STALE_AFTER_SECONDS;
	let any_live = candidates.iter().any(|candidate| live(candidate.2));
	let keep = requested.and_then(|id| {
		candidates
			.iter()
			.position(|candidate| candidate.0 == id && (live(candidate.2) || !any_live))
	});
	let local_live = local
		.is_some()
		.then_some(0)
		.filter(|_| live(candidates[0].2));
	let index = keep.or(local_live).or_else(|| {
		candidates
			.iter()
			.enumerate()
			.min_by(|a, b| a.1.2.total_cmp(&b.1.2))
			.map(|(index, _)| index)
	})?;
	Some(candidates.swap_remove(index))
}

/// Builds an inspector batch from retained outcomes at or below the ACK. The
/// first page starts at the newest retained page instead of live, because the
/// database copy is already bounded.
pub(super) async fn batch(pool: &PgPool, row: &Row, after: Option<u64>) -> Option<Value> {
	let through = row.ack;
	let requested = after.and_then(|n| i64::try_from(n).ok());
	let reset = after.is_some_and(|n| i64::try_from(n).map_or(true, |n| n > through));
	let continuing = requested.filter(|n| *n <= through);
	let start = continuing.unwrap_or_else(|| (through - PAGE).max(0));
	let work = async {
		let mut db = pool.acquire().await?;
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION READ ONLY")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL statement_timeout = '2s'")
			.execute(&mut *tx)
			.await?;
		let rows: Vec<(i64, Option<String>, String, Value, Value, f64)> = sqlx::query_as(
			"SELECT sequence, schema_ref, classification, report, excerpt,
				extract(epoch FROM recorded_at)::float8
			FROM edda_galaxy.eddn_recent_outcome
			WHERE host = $1 AND root = $2 AND sequence > $3 AND sequence <= $4
			ORDER BY sequence LIMIT $5",
		)
		.bind(&row.host)
		.bind(&row.root)
		.bind(start)
		.bind(through)
		.bind(PAGE)
		.fetch_all(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok::<_, sqlx::Error>(rows)
	};
	let rows = tokio::time::timeout(BATCH_DEADLINE, work)
		.await
		.ok()?
		.map_err(|error| crate::failure::log_cause("eddn_inspector_unavailable", error))
		.ok()?;
	// Bounded by PAGE.
	let returned = i64::try_from(rows.len()).unwrap_or(PAGE);
	let next = if returned == PAGE {
		rows.last().map_or(through, |row| row.0)
	} else {
		through
	};
	let scanned = next - start;
	// Only a continuing cursor reports sequences the worker no longer retains.
	let skipped = if continuing.is_some() {
		scanned - returned
	} else {
		0
	};
	let events: Vec<Value> = rows
		.into_iter()
		.map(
			|(sequence, schema, classification, report, excerpt, recorded)| {
				let message = &excerpt["message"];
				let kind = message["event"]
					.as_str()
					.or(schema.as_deref())
					.unwrap_or("EDDN observation")
					.to_owned();
				json!({
					"source":"eddn", "sequence":sequence.to_string(), "id":format!("eddn:{sequence}"),
					"kind":kind, "observed_at":message["timestamp"], "received_at_unix":null,
					"projected_at_unix":recorded, "classification":classification,
					"payload":message, "envelope":excerpt, "excerpt":true,
					"processing":"worker_acknowledged", "outcome":report, "replay":null
				})
			},
		)
		.collect();
	let liveness = liveness(row.age_seconds);
	let mut worker = row.worker.clone();
	worker["sample_age_seconds"] = json!(row.age_seconds);
	worker["liveness"] = json!(liveness);
	let skip_reasons = if skipped > 0 {
		json!({"not_retained":skipped})
	} else {
		json!({})
	};
	Some(json!({
		"status":"available", "source":"database", "source_host":row.host,
		"source_root":row.root, "live_only":false, "through":through.to_string(),
		"next_after":next.to_string(), "reset":reset, "skipped":skipped,
		"skip_reasons":skip_reasons, "scanned":scanned, "has_more":next < through,
		"pending":worker["pending"], "sample_age_seconds":row.age_seconds,
		"liveness":liveness, "sampled_at_unix":crate::now(), "worker":worker, "events":events
	}))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn row(host: &str, root: &str, ack: i64, age_seconds: f64) -> Row {
		Row {
			host: host.into(),
			root: root.into(),
			ack,
			age_seconds,
			worker: Value::Null,
		}
	}

	fn local(ack: u64, age_seconds: f64) -> Local {
		Local {
			host: "api".into(),
			root: "/spool".into(),
			ack,
			age_seconds,
		}
	}

	fn chosen(local: Option<&Local>, rows: &[Row], requested: Option<&str>) -> String {
		match choose(local, rows, requested) {
			Some((_, Choice::Spool, _)) => "spool".into(),
			Some((_, Choice::Database(row), _)) => format!("{}:{}", row.host, row.root),
			None => "none".into(),
		}
	}

	#[test]
	fn sources_are_chosen_by_liveness_and_kept_while_live() {
		let stale = STALE_AFTER_SECONDS + 1.0;
		let remote = row("worker", "/spool", 50, 2.0);
		let other = row("other", "/elsewhere", 9, 1.0);
		let remote_id = source_id("worker", "/spool");
		assert_eq!(chosen(None, &[], None), "none");
		assert_eq!(
			chosen(None, std::slice::from_ref(&remote), None),
			"worker:/spool"
		);
		// A live local spool wins; a stale copy at the same path does not.
		assert_eq!(
			chosen(Some(&local(1, 5.0)), std::slice::from_ref(&remote), None),
			"spool"
		);
		assert_eq!(
			chosen(Some(&local(1, stale)), std::slice::from_ref(&remote), None),
			"worker:/spool"
		);
		// The local worker's own row keeps an idle spool live, unless the
		// database is ahead of the local ACK.
		assert_eq!(
			chosen(
				Some(&local(7, stale)),
				&[row("api", "/spool", 7, 3.0), other.clone()],
				None
			),
			"spool"
		);
		assert_eq!(
			chosen(Some(&local(6, 1.0)), &[row("api", "/spool", 7, 3.0)], None),
			"api:/spool"
		);
		// The requested source is kept while live, even when another is newer.
		let both = [other.clone(), remote.clone()];
		assert_eq!(chosen(None, &both, None), "other:/elsewhere");
		assert_eq!(chosen(None, &both, Some(&remote_id)), "worker:/spool");
		assert_eq!(
			chosen(Some(&local(1, 5.0)), &both, Some(&remote_id)),
			"worker:/spool"
		);
		// A stale requested source gives way to a live one, but is kept when
		// nothing is live.
		let aged = [
			row("worker", "/spool", 50, stale + 9.0),
			row("other", "/elsewhere", 9, stale),
		];
		assert_eq!(chosen(None, &aged, Some(&remote_id)), "worker:/spool");
		let mixed = [row("worker", "/spool", 50, stale), other];
		assert_eq!(chosen(None, &mixed, Some(&remote_id)), "other:/elsewhere");
		assert_ne!(source_id("a", "b"), source_id("ab", ""));
		assert_eq!(local(0, 0.0).id(), source_id("api", "/spool"));
		assert!(local_is_enough(&local(0, 1.0), None));
		assert!(!local_is_enough(&local(0, 1.0), Some(&remote_id)));
		assert!(!local_is_enough(&local(0, stale), None));
		assert_eq!(liveness(STALE_AFTER_SECONDS), "live");
		assert_eq!(liveness(stale), "stale");
	}
}
