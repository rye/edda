//! Turns one window of measurements into findings.
//!
//! Every rule is a pure function of the collected facts. Evidence holds
//! numbers, statement ids and object names, never statement text, values or
//! client addresses.
mod activity;
mod catalog;
mod statements;
#[cfg(test)]
mod tests;

use super::{
	activity::Activity,
	statements::{Key, Window},
	storage::Storage,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use statements::Subject;
use std::collections::{BTreeMap, HashMap};

pub(crate) use catalog::{REDUNDANT_INDEX_BYTES, UNUSED_INDEX_BYTES};
pub(crate) use statements::{REGRESSION_CALLS, REGRESSION_EXCESS_MS};

/// Findings one rule may report per window.
const FINDINGS_PER_RULE: usize = 50;
/// Names or ids listed in one finding.
const LISTED: usize = 8;
const MIB: f64 = 1024. * 1024.;
/// Impact compares findings that measure time with findings that measure
/// bytes: bytes count as the time to read them at 1 GB/s.
const BYTES_PER_MS: f64 = 1_000_000.;

pub(crate) const EDDINGTON_PREFIX: &str = "edd-";

/// Rules that need `pg_stat_statements` windows.
pub(crate) const STATEMENT_RULES: &[&str] = &[
	"top_total_time",
	"slow_statement",
	"incomplete_statement",
	"regression",
	"temp_spill",
];
pub(crate) const ACTIVITY_RULES: &[&str] = &["long_transaction", "lock_wait", "io_stall"];
pub(crate) const CATALOG_RULES: &[&str] = &[
	"sequential_scan",
	"unused_index",
	"redundant_index",
	"dead_tuples",
	"stale_statistics",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Severity {
	Info,
	Warning,
	Critical,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Finding {
	pub(crate) rule: &'static str,
	pub(crate) subject: String,
	pub(crate) severity: Severity,
	pub(crate) impact: f64,
	pub(crate) evidence: Value,
	pub(crate) explanation: String,
	pub(crate) suggestion: String,
}

/// What is stored about a statement besides its window counters.
#[derive(Clone, Debug, Default)]
pub(crate) struct Known {
	/// The collector's own statement.
	pub(crate) collector: bool,
	/// It only takes an advisory lock, so its time is spent waiting for one.
	pub(crate) advisory_lock: bool,
	pub(crate) components: Vec<String>,
}

/// Whether a statement does nothing but take an advisory lock. Its counters
/// hold the wait, which says nothing about its plan. The `pg_try_` functions
/// never wait.
pub(crate) fn only_locks(text: &str) -> bool {
	let text = text.trim().trim_end_matches(';').to_ascii_lowercase();
	let Some((head, arguments)) = text.split_once('(') else {
		return false;
	};
	let mut words = head.split_ascii_whitespace();
	let (select, function) = (words.next(), words.next());
	select == Some("select")
		&& words.next().is_none()
		&& function.is_some_and(|name| {
			matches!(
				name.trim_start_matches("pg_catalog."),
				"pg_advisory_lock"
					| "pg_advisory_lock_shared"
					| "pg_advisory_xact_lock"
					| "pg_advisory_xact_lock_shared"
			)
		})
		&& arguments
			.trim_end()
			.strip_suffix(')')
			.is_some_and(|arguments| !arguments.contains(['(', ')']))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct History {
	pub(crate) windows: i64,
	pub(crate) median_ms: f64,
}

/// Cumulative table counters, and their change within the window.
#[derive(Clone, Debug, Default)]
pub(crate) struct Table {
	pub(crate) name: String,
	pub(crate) bytes: i64,
	pub(crate) live_rows: i64,
	pub(crate) dead_rows: i64,
	pub(crate) modified_rows: i64,
	pub(crate) analyzed: bool,
	pub(crate) scans: i64,
	pub(crate) scanned_rows: i64,
	/// Statements of this window whose stored plan scans the table whole.
	pub(crate) planned_by: Vec<i64>,
}

#[derive(Clone, Debug)]
pub(crate) struct UnusedIndex {
	pub(crate) name: String,
	pub(crate) table: String,
	pub(crate) bytes: i64,
	/// When this index was first reported, if it still is.
	pub(crate) watched_since: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
pub(crate) struct RedundantIndex {
	pub(crate) name: String,
	pub(crate) table: String,
	pub(crate) covered_by: String,
	pub(crate) bytes: i64,
}

#[derive(Default)]
pub(crate) struct Catalog {
	pub(crate) tables: Vec<Table>,
	pub(crate) unused: Vec<UnusedIndex>,
	pub(crate) redundant: Vec<RedundantIndex>,
}

pub(crate) struct Facts<'a> {
	pub(crate) now: DateTime<Utc>,
	pub(crate) window: &'a Window,
	pub(crate) activity: &'a Activity,
	pub(crate) known: &'a HashMap<i64, Known>,
	pub(crate) history: &'a HashMap<Key, History>,
	pub(crate) catalog: &'a Catalog,
	pub(crate) storage: &'a Storage,
	pub(crate) block_bytes: f64,
	/// Whether the server measures read time.
	pub(crate) io_timing: bool,
}

/// Findings of every rule, the most severe and costly first within each rule.
pub(crate) fn evaluate(facts: &Facts<'_>) -> Vec<Finding> {
	let mut all = Vec::new();
	let mut rows = Vec::new();
	for statement in &facts.window.statements {
		let known = facts.known.get(&statement.key.query_id);
		if known.is_some_and(|known| known.collector) {
			continue;
		}
		let subject = Subject::new(statement, facts);
		rows.extend(subject.top_total_time());
		// `lock_wait` reports long waits and names who blocks.
		if !subject.only_locks() {
			rows.extend(subject.slow_statement());
			rows.extend(subject.regression());
		}
		rows.extend(subject.incomplete_statement());
		rows.extend(subject.temp_spill());
	}
	all.append(&mut rows);
	all.extend(
		facts
			.catalog
			.tables
			.iter()
			.filter_map(catalog::sequential_scan),
	);
	all.extend(facts.catalog.tables.iter().filter_map(catalog::dead_tuples));
	all.extend(
		facts
			.catalog
			.tables
			.iter()
			.filter_map(catalog::stale_statistics),
	);
	all.extend(
		facts
			.catalog
			.unused
			.iter()
			.map(|index| catalog::unused_index(index, facts.now)),
	);
	all.extend(facts.catalog.redundant.iter().map(catalog::redundant_index));
	all.extend(activity::long_transactions(facts.activity));
	all.extend(activity::lock_waits(facts.activity));
	all.extend(activity::io_stall(facts.activity, facts.storage));
	bounded(all)
}

/// One finding per rule and subject, and a bounded number per rule.
fn bounded(mut findings: Vec<Finding>) -> Vec<Finding> {
	findings.sort_by(|a, b| {
		b.severity
			.cmp(&a.severity)
			.then(b.impact.total_cmp(&a.impact))
	});
	let mut subjects = std::collections::HashSet::new();
	let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
	findings.retain_mut(|finding| {
		super::scrub::truncate(&mut finding.subject, 256);
		super::scrub::truncate(&mut finding.explanation, 1024);
		super::scrub::truncate(&mut finding.suggestion, 1024);
		// A statement can run both at top level and inside a function.
		if !subjects.insert((finding.rule, finding.subject.clone())) {
			return false;
		}
		let count = counts.entry(finding.rule).or_default();
		*count += 1;
		*count <= FINDINGS_PER_RULE
	});
	findings
}

pub(crate) fn is_eddington(component: &str) -> bool {
	component.starts_with(EDDINGTON_PREFIX)
}

/// Ad hoc sessions stay visible, but someone's manual query must not raise an
/// alarm. A statement nobody was seen running is treated the same way.
fn capped(severity: Severity, eddington: bool) -> Severity {
	if eddington { severity } else { Severity::Info }
}

#[expect(
	clippy::cast_precision_loss,
	reason = "ratios, sizes and durations here do not need more than 53 bits"
)]
pub(crate) fn float(value: i64) -> f64 {
	value as f64
}

fn rounded(value: f64) -> Value {
	json!((value * 1000.).round() / 1000.)
}

pub(crate) fn duration(ms: f64) -> String {
	if ms < 10. {
		format!("{ms:.1} ms")
	} else if ms < 1_000. {
		format!("{ms:.0} ms")
	} else if ms < 120_000. {
		format!("{:.1} s", ms / 1_000.)
	} else if ms < 7_200_000. {
		format!("{:.1} min", ms / 60_000.)
	} else {
		format!("{:.1} h", ms / 3_600_000.)
	}
}

pub(crate) fn size(bytes: f64) -> String {
	if bytes < MIB {
		format!("{:.0} KiB", bytes / 1024.)
	} else if bytes < 1024. * MIB {
		format!("{:.0} MiB", bytes / MIB)
	} else {
		format!("{:.1} GiB", bytes / MIB / 1024.)
	}
}
