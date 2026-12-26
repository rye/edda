//! Rules about tables and indexes.
use super::{
	BYTES_PER_MS, Finding, LISTED, MIB, RedundantIndex, Severity, Table, UnusedIndex, float,
	rounded, size,
};
use chrono::{DateTime, Utc};
use serde_json::json;

/// Scanning a smaller table whole is normal and often the best plan.
const LARGE_TABLE_BYTES: f64 = 100. * MIB;
const LARGE_TABLE_ROWS: i64 = 1_000_000;
/// Rows read by sequential scans per window that show a real scan rather than
/// one stopped early by a limit.
const SCANNED_ROWS: i64 = 100_000;
/// Smaller indexes cost little to keep.
pub(crate) const UNUSED_INDEX_BYTES: i64 = 10 * 1024 * 1024;
pub(crate) const REDUNDANT_INDEX_BYTES: i64 = 1024 * 1024;
/// A week covers daily and weekly jobs before an index is called unused.
const UNUSED_WATCH_DAYS: i64 = 7;
/// Autovacuum starts at 20% dead rows by default; this is past that point on
/// a table large enough to matter.
const DEAD_ROWS: i64 = 100_000;
const DEAD_SHARE: f64 = 0.30;
/// Autoanalyze starts at 10% changed rows by default.
const STALE_ROWS: i64 = 50_000;
const STALE_SHARE: f64 = 0.25;
/// On a large table this many changes can add values the planner has never seen,
/// long before they are a large share of it.
const STALE_LARGE_ROWS: i64 = 2_000_000;

pub(super) fn sequential_scan(table: &Table) -> Option<Finding> {
	let large = float(table.bytes) >= LARGE_TABLE_BYTES || table.live_rows >= LARGE_TABLE_ROWS;
	if !large || table.scans < 1 || table.scanned_rows < SCANNED_ROWS {
		return None;
	}
	let listed: Vec<_> = table
		.planned_by
		.iter()
		.take(LISTED)
		.map(i64::to_string)
		.collect();
	let culprit = if listed.is_empty() {
		"No stored plan shows which statement did it.".into()
	} else {
		format!(
			"Stored plans that scan it whole: statement {}.",
			listed.join(", ")
		)
	};
	let row_bytes = float(table.bytes) / float(table.live_rows.max(1));
	Some(Finding {
		rule: "sequential_scan",
		subject: table.name.clone(),
		severity: Severity::Warning,
		impact: float(table.scanned_rows) * row_bytes / BYTES_PER_MS,
		evidence: json!({
			"table": table.name, "table_bytes": table.bytes, "live_rows": table.live_rows,
			"sequential_scans": table.scans, "rows_read": table.scanned_rows, "query_ids": listed,
		}),
		explanation: format!(
			"{} sequential scans read {} rows of {} ({}) in the window. {culprit}",
			table.scans,
			table.scanned_rows,
			table.name,
			size(float(table.bytes)),
		),
		suggestion:
			"Add or fix an index for the statement's filter, or confirm that a batch job means to read the whole table."
				.into(),
	})
}

pub(super) fn unused_index(index: &UnusedIndex, now: DateTime<Utc>) -> Finding {
	let days = index
		.watched_since
		.map_or(0, |since| (now - since).num_days().max(0));
	let watched = if days == 0 {
		"less than a day".into()
	} else if days == 1 {
		"1 day".into()
	} else {
		format!("{days} days")
	};
	Finding {
		rule: "unused_index",
		subject: index.name.clone(),
		severity: if days >= UNUSED_WATCH_DAYS {
			Severity::Warning
		} else {
			Severity::Info
		},
		impact: float(index.bytes) / BYTES_PER_MS,
		evidence: json!({
			"index": index.name, "table": index.table, "index_bytes": index.bytes,
			"watched_days": days,
		}),
		explanation: format!(
			"No scan of {} on {} is recorded since the server's statistics began. It takes {} and slows every write to the table. Watched for {watched}.",
			index.name,
			index.table,
			size(float(index.bytes)),
		),
		suggestion:
			"Before dropping it, check that no replica or rare job uses it; neither shows in this server's statistics or a short watch."
				.into(),
	}
}

pub(super) fn redundant_index(index: &RedundantIndex) -> Finding {
	Finding {
		rule: "redundant_index",
		subject: index.name.clone(),
		severity: Severity::Warning,
		impact: float(index.bytes) / BYTES_PER_MS,
		evidence: json!({
			"index": index.name, "table": index.table, "index_bytes": index.bytes,
			"covered_by": index.covered_by,
		}),
		explanation: format!(
			"The key columns of {} on {} are the leading columns of {}, with the same operators, ordering and predicate. It takes {}.",
			index.name,
			index.table,
			index.covered_by,
			size(float(index.bytes)),
		),
		suggestion: format!(
			"Drop {} concurrently if its smaller size is not needed for a hot query.",
			index.name
		),
	}
}

pub(super) fn dead_tuples(table: &Table) -> Option<Finding> {
	let share = float(table.dead_rows) / float((table.dead_rows + table.live_rows).max(1));
	if table.dead_rows < DEAD_ROWS || share < DEAD_SHARE {
		return None;
	}
	Some(Finding {
		rule: "dead_tuples",
		subject: table.name.clone(),
		severity: Severity::Warning,
		impact: float(table.bytes) * share / BYTES_PER_MS,
		evidence: json!({
			"table": table.name, "dead_rows": table.dead_rows, "live_rows": table.live_rows,
			"dead_share": rounded(share), "table_bytes": table.bytes,
		}),
		explanation: format!(
			"{:.0}% of the rows in {} are dead ({}), so scans read them and the table keeps growing.",
			share * 100.,
			table.name,
			table.dead_rows,
		),
		suggestion: format!(
			"Check the long_transaction findings for a session that holds vacuum back, then run VACUUM on {} or lower its autovacuum_vacuum_scale_factor.",
			table.name
		),
	})
}

pub(super) fn stale_statistics(table: &Table) -> Option<Finding> {
	let share = float(table.modified_rows) / float(table.live_rows.max(1));
	let never = !table.analyzed && table.live_rows >= STALE_ROWS;
	let mostly = table.modified_rows >= STALE_ROWS && share >= STALE_SHARE;
	if !never && !mostly && table.modified_rows < STALE_LARGE_ROWS {
		return None;
	}
	Some(Finding {
		rule: "stale_statistics",
		subject: table.name.clone(),
		// Many changes often leave the distribution of a large table as it was.
		severity: if never || mostly {
			Severity::Warning
		} else {
			Severity::Info
		},
		impact: float(table.bytes) / BYTES_PER_MS,
		evidence: json!({
			"table": table.name, "modified_rows": table.modified_rows, "live_rows": table.live_rows,
			"analyzed": table.analyzed,
		}),
		explanation: if never {
			format!(
				"No analyze of {} is recorded, and it holds about {} rows. The planner may misjudge them.",
				table.name, table.live_rows
			)
		} else {
			format!(
				"{} rows of {} changed since it was last analyzed, {:.0}% of its {} rows, so plans may use outdated estimates.",
				table.modified_rows,
				table.name,
				share * 100.,
				table.live_rows,
			)
		},
		suggestion: format!(
			"Run ANALYZE on {}, or lower its autovacuum_analyze_scale_factor if this returns.",
			table.name
		),
	})
}
