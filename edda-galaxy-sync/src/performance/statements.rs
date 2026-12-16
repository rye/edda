//! Per-window deltas of the cumulative `pg_stat_statements` counters.
use super::activity::Activity;
use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, Row};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Rows read per snapshot. The extension keeps 5000 entries by default.
const SNAPSHOT_ROWS: i64 = 20_000;
/// Statements stored per window.
pub(super) const WINDOW_STATEMENTS: usize = 100;
/// Places reserved for the highest total time before spills and long-running
/// statements are added, so a burst of either cannot hide the main load.
const TOP_STATEMENTS: usize = 60;
/// A statement observed running this long is kept even if no call completed.
const LONG_RUNNING_MS: f64 = 5_000.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Key {
	pub(super) query_id: i64,
	pub(super) toplevel: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Counters {
	pub(super) calls: i64,
	pub(super) total_ms: f64,
	pub(super) rows: i64,
	pub(super) shared_hit: i64,
	pub(super) shared_read: i64,
	pub(super) read_ms: f64,
	pub(super) temp_read: i64,
	pub(super) temp_written: i64,
	pub(super) wal_bytes: i64,
}

impl Counters {
	fn combine(
		self,
		other: Self,
		count: impl Fn(i64, i64) -> i64,
		time: impl Fn(f64, f64) -> f64,
	) -> Self {
		Self {
			calls: count(self.calls, other.calls),
			total_ms: time(self.total_ms, other.total_ms),
			rows: count(self.rows, other.rows),
			shared_hit: count(self.shared_hit, other.shared_hit),
			shared_read: count(self.shared_read, other.shared_read),
			read_ms: time(self.read_ms, other.read_ms),
			temp_read: count(self.temp_read, other.temp_read),
			temp_written: count(self.temp_written, other.temp_written),
			wal_bytes: count(self.wal_bytes, other.wal_bytes),
		}
	}

	/// `None` when any counter went down, which means the entry was replaced.
	fn since(self, earlier: Self) -> Option<Self> {
		let delta = self.combine(earlier, i64::saturating_sub, |now, then| now - then);
		(delta.calls >= 0
			&& delta.total_ms >= 0.
			&& delta.rows >= 0
			&& delta.shared_hit >= 0
			&& delta.shared_read >= 0
			&& delta.read_ms >= 0.
			&& delta.temp_read >= 0
			&& delta.temp_written >= 0
			&& delta.wal_bytes >= 0)
			.then_some(delta)
	}

	fn plus(self, other: Self) -> Self {
		self.combine(other, i64::saturating_add, |left, right| left + right)
	}
}

#[derive(Clone, Copy, Debug)]
struct Entry {
	counters: Counters,
	max_ms: f64,
	stats_since: DateTime<Utc>,
	minmax_since: DateTime<Utc>,
}

/// Cumulative counters at one time, per database user and statement.
pub(super) struct Snapshot {
	/// Server time read before the counters, so an entry created in between is
	/// already in the snapshot and is never counted twice.
	pub(super) taken_at: DateTime<Utc>,
	/// Every entry was read, so a missing one had no completed call yet. False
	/// when the login may not see the statements of other users.
	complete: bool,
	entries: HashMap<(i64, Key), Entry>,
}

/// One statement's completed calls in a window, summed over users.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Delta {
	counters: Counters,
	/// `None` when the maximum may predate the window.
	max_ms: Option<f64>,
}

/// One statement's row in a window.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Statement {
	pub(super) key: Key,
	pub(super) counters: Counters,
	pub(super) max_ms: Option<f64>,
	pub(super) longest_running_ms: Option<f64>,
	/// Longest a call was seen executing since it last waited for a lock, not
	/// counting its commit.
	pub(super) executing_ms: f64,
	/// That call was still running when the window ended.
	pub(super) still_running: bool,
	pub(super) running_samples: i32,
	pub(super) lock_wait_samples: i32,
}

impl Statement {
	#[expect(
		clippy::cast_precision_loss,
		reason = "a mean duration does not need more than 53 bits of calls"
	)]
	pub(super) fn mean_ms(&self) -> f64 {
		if self.counters.calls == 0 {
			0.
		} else {
			self.counters.total_ms / self.counters.calls as f64
		}
	}

	/// No completed call in the window took longer than this.
	pub(super) fn longest_completed_ms(&self) -> f64 {
		self.max_ms.unwrap_or(self.counters.total_ms)
	}

	fn needs_attention(&self) -> bool {
		self.counters.temp_written > 0
			|| self.lock_wait_samples > 0
			|| self
				.longest_running_ms
				.is_some_and(|ms| ms >= LONG_RUNNING_MS)
	}
}

#[derive(Default)]
pub(super) struct Window {
	pub(super) statements: Vec<Statement>,
	/// Execution time of every top-level statement, including the omitted ones.
	pub(super) total_ms: f64,
	pub(super) omitted: usize,
}

/// Reads the counters of the current database. `schema` is the extension's
/// schema as a quoted identifier from the server.
pub(super) async fn snapshot(db: &mut PgConnection, schema: &str) -> Result<Snapshot> {
	let taken_at = sqlx::query_scalar("SELECT /* edda-performance */ pg_catalog.clock_timestamp()")
		.fetch_one(&mut *db)
		.await?;
	let sql = format!(
		"SELECT /* edda-performance */ userid::bigint AS user_id, queryid, toplevel, calls,
			total_exec_time, max_exec_time, rows, shared_blks_hit, shared_blks_read,
			shared_blk_read_time, temp_blks_read, temp_blks_written,
			least(wal_bytes, 9223372036854775807)::bigint AS wal_bytes, stats_since, minmax_stats_since
		FROM {schema}.pg_stat_statements(false)
		WHERE dbid = (SELECT oid FROM pg_catalog.pg_database WHERE datname = current_database())
		ORDER BY total_exec_time DESC LIMIT $1"
	);
	let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
		.bind(SNAPSHOT_ROWS)
		.fetch_all(&mut *db)
		.await?;
	let mut complete = i64::try_from(rows.len())? < SNAPSHOT_ROWS;
	let mut entries = HashMap::with_capacity(rows.len());
	for row in rows {
		let Some(query_id) = row.try_get("queryid")? else {
			complete = false;
			continue;
		};
		entries.insert(
			(
				row.try_get("user_id")?,
				Key {
					query_id,
					toplevel: row.try_get("toplevel")?,
				},
			),
			Entry {
				counters: Counters {
					calls: row.try_get("calls")?,
					total_ms: row.try_get("total_exec_time")?,
					rows: row.try_get("rows")?,
					shared_hit: row.try_get("shared_blks_hit")?,
					shared_read: row.try_get("shared_blks_read")?,
					read_ms: row.try_get("shared_blk_read_time")?,
					temp_read: row.try_get("temp_blks_read")?,
					temp_written: row.try_get("temp_blks_written")?,
					wal_bytes: row.try_get("wal_bytes")?,
				},
				max_ms: row.try_get("max_exec_time")?,
				stats_since: row.try_get("stats_since")?,
				minmax_since: row.try_get("minmax_stats_since")?,
			},
		);
	}
	Ok(Snapshot {
		taken_at,
		complete,
		entries,
	})
}

/// Starts a new min/max period, so the next window's maximum is its own.
pub(super) async fn reset_maxima(db: &mut PgConnection, schema: &str) -> Result<()> {
	let sql = format!(
		"SELECT /* edda-performance */ {schema}.pg_stat_statements_reset(0, oid, 0, true) IS NOT NULL
		FROM pg_catalog.pg_database WHERE datname = current_database()"
	);
	sqlx::query(sqlx::AssertSqlSafe(sql)).execute(db).await?;
	Ok(())
}

fn deltas(previous: &Snapshot, current: &Snapshot) -> BTreeMap<Key, Delta> {
	let mut deltas: BTreeMap<Key, Delta> = BTreeMap::new();
	for (&(user, key), entry) in &current.entries {
		let earlier = previous.entries.get(&(user, key));
		let continued = earlier
			.filter(|earlier| earlier.stats_since == entry.stats_since)
			.and_then(|earlier| entry.counters.since(earlier.counters));
		let counters = match continued {
			Some(counters) => counters,
			// Created or reset within the window: everything in it is new.
			None if entry.stats_since > previous.taken_at => entry.counters,
			// The server creates an entry when a statement starts and hides it
			// until a call completes, so this is a first call from an earlier
			// window that ended in this one.
			None if earlier.is_none() && previous.complete => entry.counters,
			// Otherwise its history overlaps earlier windows.
			None => continue,
		};
		if counters.calls == 0 {
			continue;
		}
		let max_ms = (entry.minmax_since > previous.taken_at).then_some(entry.max_ms);
		deltas
			.entry(key)
			.and_modify(|delta| {
				delta.counters = delta.counters.plus(counters);
				delta.max_ms = delta.max_ms.zip(max_ms).map(|(a, b)| a.max(b));
			})
			.or_insert(Delta { counters, max_ms });
	}
	deltas
}

/// Combines completed calls with the session samples of the same window.
pub(super) fn window(
	snapshots: Option<(&Snapshot, &Snapshot)>,
	activity: &Activity,
	limit: usize,
) -> Window {
	let mut deltas = snapshots.map_or_else(BTreeMap::new, |(previous, current)| {
		deltas(previous, current)
	});
	let total_ms = deltas
		.iter()
		.filter(|(key, _)| key.toplevel)
		.map(|(_, delta)| delta.counters.total_ms)
		.sum();
	// Sessions report the top-level statement, so samples belong to that row.
	for (&query_id, seen) in &activity.queries {
		if seen.longest_running_ms >= LONG_RUNNING_MS || seen.lock_wait_samples > 0 {
			deltas
				.entry(Key {
					query_id,
					toplevel: true,
				})
				.or_insert(Delta {
					counters: Counters::default(),
					max_ms: None,
				});
		}
	}
	let mut statements: Vec<_> = deltas
		.into_iter()
		.map(|(key, delta)| {
			let seen = key
				.toplevel
				.then(|| activity.queries.get(&key.query_id))
				.flatten();
			Statement {
				key,
				counters: delta.counters,
				max_ms: delta.max_ms,
				longest_running_ms: seen
					.filter(|seen| seen.running_samples > 0)
					.map(|seen| seen.longest_running_ms),
				executing_ms: seen.map_or(0., |seen| seen.executing_ms),
				still_running: seen.is_some_and(|seen| seen.still_running),
				running_samples: seen.map_or(0, |seen| seen.running_samples),
				lock_wait_samples: seen.map_or(0, |seen| seen.lock_wait_samples),
			}
		})
		.collect();
	statements.sort_by(|a, b| b.counters.total_ms.total_cmp(&a.counters.total_ms));
	let omitted = statements.len().saturating_sub(limit);
	if omitted > 0 {
		let mut kept: HashSet<Key> = statements
			.iter()
			.take(TOP_STATEMENTS.min(limit))
			.map(|statement| statement.key)
			.collect();
		let urgent = statements.iter().filter(|row| row.needs_attention());
		for statement in urgent.chain(&statements) {
			if kept.len() >= limit {
				break;
			}
			kept.insert(statement.key);
		}
		statements.retain(|statement| kept.contains(&statement.key));
	}
	Window {
		statements,
		total_ms,
		omitted,
	}
}

#[cfg(test)]
mod tests {
	use super::super::activity::QueryActivity;
	use super::*;

	fn at(seconds: i64) -> DateTime<Utc> {
		DateTime::from_timestamp(1_700_000_000 + seconds, 0).unwrap()
	}

	const KEY: Key = Key {
		query_id: i64::MIN,
		toplevel: true,
	};

	fn entry(calls: i64, total_ms: f64, stats_since: i64, minmax_since: i64) -> Entry {
		Entry {
			counters: Counters {
				calls,
				total_ms,
				..Counters::default()
			},
			max_ms: total_ms,
			stats_since: at(stats_since),
			minmax_since: at(minmax_since),
		}
	}

	fn taken(seconds: i64, entries: impl IntoIterator<Item = (i64, Key, Entry)>) -> Snapshot {
		Snapshot {
			taken_at: at(seconds),
			complete: true,
			entries: entries
				.into_iter()
				.map(|(user, key, entry)| ((user, key), entry))
				.collect(),
		}
	}

	fn only(previous: &Snapshot, current: &Snapshot) -> Option<Delta> {
		let deltas = deltas(previous, current);
		assert!(deltas.len() <= 1);
		deltas.into_values().next()
	}

	#[test]
	fn continued_entries_store_the_difference() {
		let previous = taken(100, [(1, KEY, entry(10, 100., 0, 0))]);
		let current = taken(400, [(1, KEY, entry(13, 160., 0, 101))]);
		let delta = only(&previous, &current).unwrap();
		assert_eq!(delta.counters.calls, 3);
		assert!((delta.counters.total_ms - 60.).abs() < 1e-9);
		assert_eq!(delta.max_ms, Some(160.));
		assert_eq!(only(&current, &current), None);
	}

	#[test]
	fn a_maximum_that_may_predate_the_window_is_dropped() {
		let previous = taken(100, [(1, KEY, entry(10, 100., 0, 0))]);
		let current = taken(400, [(1, KEY, entry(13, 160., 0, 100))]);
		assert_eq!(only(&previous, &current).unwrap().max_ms, None);
		// One user's unproven maximum makes the sum over users unproven.
		let current = taken(
			400,
			[
				(1, KEY, entry(13, 160., 0, 101)),
				(2, KEY, entry(1, 900., 200, 0)),
			],
		);
		let delta = only(&previous, &current).unwrap();
		assert_eq!((delta.counters.calls, delta.max_ms), (4, None));
	}

	#[test]
	fn resets_and_evictions_never_count_older_calls() {
		let previous = taken(100, [(1, KEY, entry(10, 100., 0, 0))]);
		// Reset or evicted and recreated within the window.
		let current = taken(400, [(1, KEY, entry(12, 20., 200, 200))]);
		assert_eq!(only(&previous, &current).unwrap().counters.calls, 12);
		// Counters went down without a newer start time.
		let current = taken(400, [(1, KEY, entry(9, 200., 0, 101))]);
		assert_eq!(only(&previous, &current), None);
		// Started before the previous snapshot and completed after it.
		let current = taken(400, [(2, KEY, entry(1, 320_000., 50, 101))]);
		assert_eq!(only(&previous, &current).unwrap().counters.calls, 1);
		// Not read by the previous snapshot, which may have had calls of it.
		let truncated = Snapshot {
			complete: false,
			..taken(100, [])
		};
		assert_eq!(only(&truncated, &current), None);
		// Gone from the current snapshot.
		assert_eq!(only(&previous, &taken(400, [])), None);
	}

	#[test]
	fn the_window_total_counts_only_top_level_time() {
		let nested = Key {
			toplevel: false,
			..KEY
		};
		let previous = taken(0, []);
		let current = taken(
			300,
			[
				(1, KEY, entry(1, 100., 10, 10)),
				(1, nested, entry(5, 90., 10, 10)),
			],
		);
		let window = window(Some((&previous, &current)), &Activity::default(), 100);
		assert_eq!(window.statements.len(), 2);
		assert!((window.total_ms - 100.).abs() < 1e-9);
	}

	#[test]
	fn the_window_keeps_spills_and_cancelled_statements_within_its_limit() {
		let previous = taken(0, []);
		let mut entries: Vec<_> = (0..200)
			.map(|id| {
				let key = Key {
					query_id: id,
					toplevel: true,
				};
				let total = 1000. - f64::from(i32::try_from(id).unwrap());
				(1, key, entry(1, total, 10, 10))
			})
			.collect();
		entries[199].2.counters.temp_written = 1;
		let mut activity = Activity::default();
		activity.queries.insert(
			-7,
			QueryActivity {
				running_samples: 2,
				longest_running_ms: LONG_RUNNING_MS,
				..QueryActivity::default()
			},
		);
		// Too short to keep without a completed call.
		activity.queries.insert(
			-8,
			QueryActivity {
				running_samples: 1,
				longest_running_ms: 1.,
				..QueryActivity::default()
			},
		);
		let window = window(
			Some((&previous, &taken(300, entries))),
			&activity,
			WINDOW_STATEMENTS,
		);
		assert_eq!(window.statements.len(), WINDOW_STATEMENTS);
		assert_eq!(window.omitted, 101);
		let find = |id| window.statements.iter().find(|row| row.key.query_id == id);
		assert!(find(199).is_some() && find(0).is_some() && find(150).is_none());
		assert!(find(-8).is_none());
		let cancelled = find(-7).unwrap();
		assert_eq!((cancelled.counters.calls, cancelled.max_ms), (0, None));
		assert_eq!(cancelled.longest_running_ms, Some(LONG_RUNNING_MS));
	}
}
