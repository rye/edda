//! Reads and writes of the collector's own tables.
//!
//! Every table has a fixed upper bound: rows per window, windows, statements,
//! components per statement and findings are all capped here, and the column
//! checks of the migration cap each row.
use crate::{
	database::Connection,
	performance::{
		activity::{Activity, COMPONENTS, Original, Originals},
		plans,
		rules::{
			Finding, History, Known, REGRESSION_CALLS, REGRESSION_EXCESS_MS, is_eddington,
			only_locks,
		},
		scrub::{Quoting, TEXT_BYTES, scrub},
		statements::{Key, Statement, Window},
		storage::Storage,
	},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{Connection as _, Row, types::Json};
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};

const WINDOW_DAYS: i32 = 14;
const RESOLVED_DAYS: i32 = 30;
/// Fourteen days of five-minute windows.
const WINDOWS: i64 = 14 * 288;
/// Cleanup stops starting deletes after this long and goes on next window.
const RETAIN_BUDGET: Duration = Duration::from_secs(15);
const STATEMENTS: i64 = 5_000;
const FINDINGS: i64 = 2_000;
/// A finding is resolved after this many evaluated windows without it, half an
/// hour at the default length, so a statement that skips a window does not flap.
pub(crate) const RESOLVE_AFTER: i16 = 6;
/// Windows of history a regression is compared with.
const HISTORY_DAYS: i32 = 7;
/// Plans made per window, and how long one is kept before it is made again.
const PLANS_PER_WINDOW: usize = 3;
const PLAN_HOURS: i32 = 24;
/// Statements at least this slow on average, or at their slowest, get a plan.
const PLAN_MEAN_MS: f64 = 250.;
const PLAN_MAX_MS: f64 = 5_000.;

const NO_TEXT: &str = "(text unavailable)";
/// Present in every statement the collector and its report send.
const MARKER: &str = "/* edd-performance */";

pub(crate) struct Span {
	pub(crate) start: DateTime<Utc>,
	pub(crate) end: DateTime<Utc>,
}

/// Stores one window and returns what is known about its statements.
/// `schema` is the extension's schema, when it is usable.
#[expect(
	clippy::too_many_lines,
	reason = "one transaction stores a window's statements, components and counters"
)]
pub(crate) async fn window(
	db: &mut Connection,
	span: &Span,
	window: &Window,
	activity: &Activity,
	originals: &Originals,
	schema: Option<&str>,
) -> Result<HashMap<i64, Known>> {
	let ids: Vec<i64> = window
		.statements
		.iter()
		.map(|statement| statement.key.query_id)
		.collect::<HashSet<_>>()
		.into_iter()
		.collect();
	if ids.is_empty() {
		return Ok(HashMap::new());
	}
	let stored: HashSet<i64> = sqlx::query_scalar(
		"SELECT /* edd-performance */ query_id FROM edda_galaxy.query_statement
		WHERE query_id = ANY($1) AND text <> $2",
	)
	.bind(&ids)
	.bind(NO_TEXT)
	.fetch_all(&mut *db)
	.await?
	.into_iter()
	.collect();
	let missing: Vec<i64> = ids
		.iter()
		.copied()
		.filter(|id| !stored.contains(id))
		.collect();
	let texts = texts(db, &missing, originals, schema).await?;
	let components: Vec<_> = ids
		.iter()
		.filter_map(|id| activity.queries.get(id).map(|seen| (id, seen)))
		.flat_map(|(id, seen)| {
			seen.components.iter().map(
				move |(name, samples)| json!({"query_id": id, "component": name, "samples": samples}),
			)
		})
		.collect();
	let rows: Vec<_> = window.statements.iter().map(window_row).collect();

	let mut tx = db.begin().await?;
	sqlx::query(
		"INSERT /* edd-performance */ INTO edda_galaxy.query_statement AS s
			(query_id, first_seen, last_seen, collector, text)
		SELECT query_id, $2, $2, collector, text
		FROM jsonb_to_recordset($1) AS row(query_id bigint, collector boolean, text text)
		ON CONFLICT (query_id) DO UPDATE SET collector = excluded.collector, text = excluded.text",
	)
	.bind(Json(texts))
	.bind(span.end)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"UPDATE /* edd-performance */ edda_galaxy.query_statement
		SET last_seen = greatest(last_seen, $2) WHERE query_id = ANY($1)",
	)
	.bind(&ids)
	.bind(span.end)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"INSERT /* edd-performance */ INTO edda_galaxy.query_component AS c
			(query_id, component, samples, first_seen, last_seen)
		SELECT query_id, component, samples, $2, $2
		FROM jsonb_to_recordset($1) AS row(query_id bigint, component text, samples bigint)
		ON CONFLICT (query_id, component) DO UPDATE SET
			samples = c.samples + excluded.samples, last_seen = greatest(c.last_seen, excluded.last_seen)",
	)
	.bind(Json(components))
	.bind(span.end)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"DELETE /* edd-performance */ FROM edda_galaxy.query_component WHERE (query_id, component) IN (
			SELECT query_id, component FROM (
				SELECT query_id, component, row_number() OVER (
					PARTITION BY query_id ORDER BY last_seen DESC, samples DESC, component
				) AS position
				FROM edda_galaxy.query_component WHERE query_id = ANY($1)
			) ranked WHERE position > $2
		)",
	)
	.bind(&ids)
	.bind(i64::try_from(COMPONENTS)?)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"INSERT /* edd-performance */ INTO edda_galaxy.query_window
			(window_start, window_end, query_id, toplevel, calls, total_ms, max_ms, rows,
			shared_hit_blocks, shared_read_blocks, read_ms, temp_read_blocks, temp_written_blocks,
			wal_bytes, longest_running_ms, running_samples, lock_wait_samples)
		SELECT $2, $3, query_id, toplevel, calls, total_ms, max_ms, rows,
			shared_hit_blocks, shared_read_blocks, read_ms, temp_read_blocks, temp_written_blocks,
			wal_bytes, longest_running_ms, running_samples, lock_wait_samples
		FROM jsonb_populate_recordset(NULL::edda_galaxy.query_window, $1)
		ON CONFLICT DO NOTHING",
	)
	.bind(Json(rows))
	.bind(span.start)
	.bind(span.end)
	.execute(&mut *tx)
	.await?;
	let known = sqlx::query(
		"SELECT /* edd-performance */ s.query_id, s.collector, s.text, coalesce(
			array_agg(c.component ORDER BY c.samples DESC, c.component) FILTER (WHERE c.component IS NOT NULL), '{}'
		) AS components
		FROM edda_galaxy.query_statement s LEFT JOIN edda_galaxy.query_component c USING (query_id)
		WHERE s.query_id = ANY($1) GROUP BY s.query_id",
	)
	.bind(&ids)
	.fetch_all(&mut *tx)
	.await?
	.into_iter()
	.map(|row| {
		Ok((
			row.try_get("query_id")?,
			Known {
				collector: row.try_get("collector")?,
				advisory_lock: only_locks(row.try_get("text")?),
				components: row.try_get("components")?,
			},
		))
	})
	.collect::<Result<_>>()?;
	tx.commit().await?;
	Ok(known)
}

/// Stores the window's totals, stalls and storage counters.
pub(crate) async fn summary(
	db: &mut Connection,
	span: &Span,
	statement_ms: f64,
	activity: &Activity,
	storage: &Storage,
) -> Result<()> {
	let mut row = storage.columns();
	row.extend([
		("statement_ms".into(), json!(statement_ms)),
		("samples".into(), json!(activity.stalls.samples)),
		("stalled_samples".into(), json!(activity.stalls.stalled)),
		(
			"longest_stall_samples".into(),
			json!(activity.stalls.longest),
		),
		("window_start".into(), json!(span.start)),
		("window_end".into(), json!(span.end)),
	]);
	sqlx::query(
		"INSERT /* edd-performance */ INTO edda_galaxy.query_window_summary
		SELECT * FROM jsonb_populate_record(NULL::edda_galaxy.query_window_summary, $1)
		ON CONFLICT DO NOTHING",
	)
	.bind(Json(row))
	.execute(db)
	.await?;
	Ok(())
}

fn window_row(statement: &Statement) -> Value {
	let counters = &statement.counters;
	json!({
		"query_id": statement.key.query_id, "toplevel": statement.key.toplevel,
		"calls": counters.calls, "total_ms": counters.total_ms, "max_ms": statement.max_ms,
		"rows": counters.rows, "shared_hit_blocks": counters.shared_hit,
		"shared_read_blocks": counters.shared_read, "read_ms": counters.read_ms,
		"temp_read_blocks": counters.temp_read, "temp_written_blocks": counters.temp_written,
		"wal_bytes": counters.wal_bytes, "longest_running_ms": statement.longest_running_ms,
		"running_samples": statement.running_samples, "lock_wait_samples": statement.lock_wait_samples,
	})
}

/// Scrubbed text of statements that have none stored. A statement that never
/// completed is absent from the extension, so its session's text is used.
async fn texts(
	db: &mut Connection,
	missing: &[i64],
	originals: &Originals,
	schema: Option<&str>,
) -> Result<Vec<Value>> {
	let mut raw: HashMap<i64, String> = HashMap::new();
	if let Some(schema) = schema.filter(|_| !missing.is_empty()) {
		let sql = format!(
			"SELECT /* edd-performance */ DISTINCT ON (queryid) queryid, left(query, 65536) AS query
			FROM {schema}.pg_stat_statements(true)
			WHERE queryid = ANY($1) AND query IS NOT NULL
				AND dbid = (SELECT oid FROM pg_catalog.pg_database WHERE datname = current_database())
			ORDER BY queryid"
		);
		for row in sqlx::query(sqlx::AssertSqlSafe(sql))
			.bind(missing)
			.fetch_all(db)
			.await?
		{
			raw.insert(row.try_get("queryid")?, row.try_get("query")?);
		}
	}
	Ok(missing
		.iter()
		.map(|id| {
			let text = raw
				.get(id)
				.map(String::as_str)
				.or_else(|| originals.get(*id).map(|original| original.text.as_str()));
			json!({
				"query_id": id,
				"collector": text.is_some_and(|text| text.contains(MARKER)),
				"text": text.map_or_else(
					|| NO_TEXT.to_owned(),
					|text| scrub(&text.replace('\0', ""), Quoting::Unknown, TEXT_BYTES),
				),
			})
		})
		.collect())
}

/// Stores estimated plans for this window's slow statements, or why there is
/// none.
pub(crate) async fn plans(
	db: &mut Connection,
	now: DateTime<Utc>,
	window: &Window,
	known: &HashMap<i64, Known>,
	originals: &Originals,
) -> Result<()> {
	let slow: Vec<i64> = window
		.statements
		.iter()
		.filter(|statement| {
			let longest = statement
				.max_ms
				.unwrap_or_default()
				.max(statement.longest_running_ms.unwrap_or_default());
			statement.key.toplevel
				&& (statement.mean_ms() >= PLAN_MEAN_MS || longest >= PLAN_MAX_MS)
				&& known
					.get(&statement.key.query_id)
					.is_some_and(|known| !known.collector)
		})
		.map(|statement| statement.key.query_id)
		.collect();
	if slow.is_empty() {
		return Ok(());
	}
	let due: HashSet<i64> = sqlx::query_scalar(
		"SELECT /* edd-performance */ query_id FROM edda_galaxy.query_statement
		WHERE query_id = ANY($1) AND (plan_at IS NULL OR plan_at < $2 - make_interval(hours => $3))",
	)
	.bind(&slow)
	.bind(now)
	.bind(PLAN_HOURS)
	.fetch_all(&mut *db)
	.await?
	.into_iter()
	.collect();
	let mut planned = 0;
	// Window order is by total time, so the costliest statements come first.
	for query_id in slow.into_iter().filter(|id| due.contains(id)) {
		match originals.get(query_id) {
			Some(original) if original.plannable() => {
				if planned == PLANS_PER_WINDOW {
					continue;
				}
				planned += 1;
				let outcome = plans::plan(db, original).await?;
				let (plan, note) = match outcome {
					Ok(plan) => (Some(Json(plan)), None),
					Err(note) => (None, Some(note)),
				};
				sqlx::query(
					"UPDATE /* edd-performance */ edda_galaxy.query_statement
					SET plan = $2, plan_note = $3, plan_at = $4 WHERE query_id = $1",
				)
				.bind(query_id)
				.bind(plan)
				.bind(note)
				.bind(now)
				.execute(&mut *db)
				.await?;
			}
			unplannable => {
				// Not an attempt: the text may be seen in the next window.
				sqlx::query(
					"UPDATE /* edd-performance */ edda_galaxy.query_statement SET plan_note = $2
					WHERE query_id = $1 AND plan IS NULL AND plan_note IS DISTINCT FROM $2",
				)
				.bind(query_id)
				.bind(reason(unplannable, known.get(&query_id)))
				.execute(&mut *db)
				.await?;
			}
		}
	}
	Ok(())
}

fn reason(original: Option<&Original>, known: Option<&Known>) -> &'static str {
	match original {
		None => plans::NO_TEXT,
		Some(original) if original.own => plans::TRUNCATED,
		Some(_)
			if known
				.is_some_and(|known| known.components.iter().any(|name| is_eddington(name))) =>
		{
			plans::OTHER_LOGIN
		}
		Some(_) => plans::AD_HOC,
	}
}

/// Usual mean time per call, for statements that could have regressed.
pub(crate) async fn history(
	db: &mut Connection,
	now: DateTime<Utc>,
	window: &Window,
) -> Result<HashMap<Key, History>> {
	let candidates: Vec<i64> = window
		.statements
		.iter()
		.filter(|statement| {
			statement.counters.calls >= REGRESSION_CALLS
				&& statement.mean_ms() >= REGRESSION_EXCESS_MS
		})
		.map(|statement| statement.key.query_id)
		.collect();
	if candidates.is_empty() {
		return Ok(HashMap::new());
	}
	sqlx::query(
		"SELECT /* edd-performance */ query_id, toplevel, count(*) AS windows,
			percentile_cont(0.5) WITHIN GROUP (ORDER BY total_ms / calls) AS median_ms
		FROM edda_galaxy.query_window
		WHERE query_id = ANY($1) AND window_end < $2 AND window_end >= $2 - make_interval(days => $3)
			AND calls >= $4
		GROUP BY query_id, toplevel",
	)
	.bind(candidates)
	.bind(now)
	.bind(HISTORY_DAYS)
	.bind(REGRESSION_CALLS)
	.fetch_all(db)
	.await?
	.into_iter()
	.map(|row| {
		Ok((
			Key {
				query_id: row.try_get("query_id")?,
				toplevel: row.try_get("toplevel")?,
			},
			History {
				windows: row.try_get("windows")?,
				median_ms: row.try_get("median_ms")?,
			},
		))
	})
	.collect()
}

/// Statements of the window ending at `now` whose stored plan has a sequential
/// scan, by table.
pub(crate) async fn scanned_tables(
	db: &mut Connection,
	now: DateTime<Utc>,
) -> Result<HashMap<String, Vec<i64>>> {
	let rows: Vec<(i64, Vec<String>)> = sqlx::query_as(
		r#"SELECT /* edd-performance */ query_id, ARRAY(
			SELECT DISTINCT scan #>> '{}'
			FROM jsonb_path_query(plan, 'strict $.** ? (@.node == "Seq Scan").relation') AS scan
		) FROM edda_galaxy.query_statement
		WHERE last_seen >= $1 AND plan IS NOT NULL AND NOT collector ORDER BY query_id LIMIT 200"#,
	)
	.bind(now)
	.fetch_all(db)
	.await?;
	let mut tables: HashMap<String, Vec<i64>> = HashMap::new();
	for (query_id, scanned) in rows {
		for table in scanned {
			tables.entry(table).or_default().push(query_id);
		}
	}
	Ok(tables)
}

/// Refreshes findings that hold, reopens recurring ones, and resolves those
/// absent for several windows. Rules that could not be evaluated keep theirs.
pub(crate) async fn findings(
	db: &mut Connection,
	now: DateTime<Utc>,
	findings: &[Finding],
	evaluated: &[&str],
) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query(
		"INSERT /* edd-performance */ INTO edda_galaxy.query_finding AS f
			(rule, subject, severity, impact, evidence, explanation, suggestion, first_seen, last_seen)
		SELECT rule, subject, severity, impact, evidence, explanation, suggestion, $2, $2
		FROM jsonb_to_recordset($1) AS row(rule text, subject text, severity text,
			impact double precision, evidence jsonb, explanation text, suggestion text)
		ON CONFLICT (rule, subject) DO UPDATE SET severity = excluded.severity,
			impact = excluded.impact, evidence = excluded.evidence,
			explanation = excluded.explanation, suggestion = excluded.suggestion,
			first_seen = CASE WHEN f.resolved_at IS NULL THEN f.first_seen ELSE excluded.first_seen END,
			last_seen = greatest(f.last_seen, excluded.last_seen),
			occurrences = f.occurrences + (f.resolved_at IS NOT NULL)::integer,
			missed_windows = 0, resolved_at = NULL",
	)
	.bind(Json(findings))
	.bind(now)
	.execute(&mut *tx)
	.await?;
	let subjects: Vec<&str> = findings.iter().map(|f| f.subject.as_str()).collect();
	let rules: Vec<&str> = findings.iter().map(|f| f.rule).collect();
	sqlx::query(
		"UPDATE /* edd-performance */ edda_galaxy.query_finding SET missed_windows = missed_windows + 1,
			resolved_at = CASE WHEN missed_windows + 1 >= $4 THEN $5 END
		WHERE resolved_at IS NULL AND rule = ANY($1)
			AND (rule, subject) NOT IN (SELECT * FROM unnest($2::text[], $3::text[]))",
	)
	.bind(evaluated)
	.bind(rules)
	.bind(subjects)
	.bind(RESOLVE_AFTER)
	.bind(now)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// Deletes expired rows in bounded batches, so a large backlog is worked off
/// over several windows. `full` also enforces the row limits, which needs a
/// longer index scan. A delete the server refuses does not stop the others; the
/// first refusal is returned at the end.
pub(crate) async fn retain(db: &mut Connection, now: DateTime<Utc>, full: bool) -> Result<()> {
	let mut deletes = vec![
		(
			"DELETE /* edd-performance */ FROM edda_galaxy.query_window WHERE ctid = ANY(ARRAY(
				SELECT ctid FROM edda_galaxy.query_window
				WHERE window_end < $1 - make_interval(days => $2::integer) ORDER BY window_end LIMIT 2000))",
			i64::from(WINDOW_DAYS),
			5,
		),
		(
			"DELETE /* edd-performance */ FROM edda_galaxy.query_window_summary
			WHERE window_end < $1 - make_interval(days => $2::integer)",
			i64::from(WINDOW_DAYS),
			1,
		),
		(
			"DELETE /* edd-performance */ FROM edda_galaxy.query_finding WHERE ctid = ANY(ARRAY(
				SELECT ctid FROM edda_galaxy.query_finding
				WHERE resolved_at < $1 - make_interval(days => $2::integer) LIMIT 500))",
			i64::from(RESOLVED_DAYS),
			1,
		),
		// Components go with their statement.
		(
			"DELETE /* edd-performance */ FROM edda_galaxy.query_statement WHERE ctid = ANY(ARRAY(
				SELECT s.ctid FROM edda_galaxy.query_statement s
				WHERE s.last_seen < $1 - make_interval(days => $2::integer)
					AND NOT EXISTS (SELECT 1 FROM edda_galaxy.query_window w WHERE w.query_id = s.query_id)
				ORDER BY s.last_seen LIMIT 500))",
			i64::from(WINDOW_DAYS),
			1,
		),
	];
	if full {
		deletes.extend([
			// A window has at most WINDOW_STATEMENTS rows, so limiting windows
			// limits rows, without reading them all to count them.
			(
				"DELETE /* edd-performance */ FROM edda_galaxy.query_window WHERE ctid = ANY(ARRAY(
					SELECT ctid FROM edda_galaxy.query_window WHERE window_end < (
						SELECT window_end FROM edda_galaxy.query_window_summary WHERE window_end <= $1
						ORDER BY window_end DESC OFFSET $2 - 1 LIMIT 1)
					ORDER BY window_end LIMIT 5000))",
				WINDOWS,
				10,
			),
			(
				"DELETE /* edd-performance */ FROM edda_galaxy.query_window_summary WHERE ctid = ANY(ARRAY(
					SELECT ctid FROM edda_galaxy.query_window_summary WHERE window_end <= $1
					ORDER BY window_end DESC OFFSET $2))",
				WINDOWS,
				1,
			),
			// Windows of an evicted statement go with it, so batches are small.
			(
				"DELETE /* edd-performance */ FROM edda_galaxy.query_statement WHERE ctid = ANY(ARRAY(
					SELECT ctid FROM edda_galaxy.query_statement WHERE last_seen <= $1
					ORDER BY last_seen DESC OFFSET $2 LIMIT 50))",
				STATEMENTS,
				25,
			),
			(
				"DELETE /* edd-performance */ FROM edda_galaxy.query_finding WHERE ctid = ANY(ARRAY(
					SELECT ctid FROM edda_galaxy.query_finding WHERE first_seen <= $1
					ORDER BY resolved_at DESC NULLS FIRST, last_seen DESC OFFSET $2 LIMIT 5000))",
				FINDINGS,
				1,
			),
		]);
	}
	let mut refused = None;
	let started = Instant::now();
	for (sql, bound, batches) in deletes {
		for _ in 0..batches {
			if started.elapsed() >= RETAIN_BUDGET {
				return refused.map_or(Ok(()), Err);
			}
			match sqlx::query(sql)
				.bind(now)
				.bind(bound)
				.execute(&mut *db)
				.await
			{
				Ok(result) if result.rows_affected() > 0 => {}
				Ok(_) => break,
				Err(error) if error.as_database_error().is_some() => {
					refused.get_or_insert(anyhow::Error::from(error));
					break;
				}
				Err(error) => return Err(error.into()),
			}
		}
	}
	refused.map_or(Ok(()), Err)
}

pub(crate) struct Status<'a> {
	pub(crate) now: DateTime<Utc>,
	pub(crate) state: &'static str,
	pub(crate) detail: Option<String>,
	pub(crate) last_error: Option<&'a str>,
	pub(crate) reference: Option<DateTime<Utc>>,
	/// The window just stored. Earlier bounds are kept when there is none.
	pub(crate) span: Option<&'a Span>,
	pub(crate) window_seconds: i32,
	pub(crate) omitted: usize,
	/// Rules that could not be evaluated.
	pub(crate) skipped: Vec<&'static str>,
}

pub(crate) async fn status(db: &mut Connection, status: &Status<'_>) -> Result<()> {
	sqlx::query(
		"INSERT /* edd-performance */ INTO edda_galaxy.query_collector_status AS s
			(updated_at, reference_started_at, last_window_start, last_window_end, window_seconds,
			omitted_statements, state, detail, last_error, last_error_at, skipped_rules)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, CASE WHEN $9::text IS NOT NULL THEN $1 END, $10)
		ON CONFLICT (singleton) DO UPDATE SET updated_at = excluded.updated_at,
			reference_started_at = excluded.reference_started_at,
			last_window_start = coalesce(excluded.last_window_start, s.last_window_start),
			last_window_end = coalesce(excluded.last_window_end, s.last_window_end),
			window_seconds = excluded.window_seconds, omitted_statements = excluded.omitted_statements,
			state = excluded.state, detail = excluded.detail, skipped_rules = excluded.skipped_rules,
			last_error = coalesce(excluded.last_error, s.last_error),
			last_error_at = coalesce(excluded.last_error_at, s.last_error_at)",
	)
	.bind(status.now)
	.bind(status.reference)
	.bind(status.span.map(|span| span.start))
	.bind(status.span.map(|span| span.end))
	.bind(status.window_seconds)
	.bind(i32::try_from(status.omitted).unwrap_or(i32::MAX))
	.bind(status.state)
	.bind(&status.detail)
	.bind(status.last_error)
	.bind(&status.skipped)
	.execute(db)
	.await?;
	Ok(())
}

/// Reports a failed cleanup at once, because `collect` has no next window.
pub(crate) async fn cleanup_failed(
	db: &mut Connection,
	now: DateTime<Utc>,
	error: &str,
) -> Result<()> {
	sqlx::query(
		"UPDATE /* edd-performance */ edda_galaxy.query_collector_status
		SET last_error = $1, last_error_at = $2",
	)
	.bind(error)
	.bind(now)
	.execute(db)
	.await?;
	Ok(())
}
