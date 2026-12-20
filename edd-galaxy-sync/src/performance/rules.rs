//! Turns one window of measurements into findings.
//!
//! Every rule is a pure function of the collected facts. Evidence holds
//! numbers, statement ids and object names, never statement text, values or
//! client addresses.
use super::{
	activity::Activity,
	statements::{Counters, Key, Statement, Window},
	storage::Storage,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};

/// Share of all execution time that makes a statement a main load. Fewer than
/// ten statements can exceed it.
const TOP_SHARE: f64 = 0.10;
/// A nearly idle database always has a top statement; ignore it below this.
const TOP_MIN_WINDOW_MS: f64 = 30_000.;
/// A mean this long is noticeable in any interactive request.
const SLOW_MEAN_MS: f64 = 1_000.;
/// Fewer calls than this do not make a meaningful mean.
const SLOW_MEAN_CALLS: i64 = 3;
/// One call this long is a stall even when the mean looks healthy, and is past
/// the five-second statement timeout of the API readers.
const SLOW_MAX_MS: f64 = 10_000.;
const CRITICAL_MEAN_MS: f64 = 30_000.;
/// Sessions are sampled every five seconds, so a ten-second timeout is nearly
/// always seen running for at least this long. A five-second timeout rarely is.
const INCOMPLETE_MS: f64 = 5_000.;
/// A call that is still running when the window ends is left to the next one,
/// unless it has already run for this long. One canceled before the next sample
/// is missed.
const STILL_RUNNING_MS: f64 = 30_000.;
/// How far the observed run must exceed every completed call.
const INCOMPLETE_RATIO: f64 = 5.;
/// Calls per window, windows of history and slowdown a regression needs, so
/// that one cold cache or a rare statement does not trigger it.
pub(super) const REGRESSION_CALLS: i64 = 20;
const REGRESSION_WINDOWS: i64 = 12;
const REGRESSION_RATIO: f64 = 2.;
/// Smaller slowdowns do not matter in practice.
pub(super) const REGRESSION_EXCESS_MS: f64 = 20.;
const REGRESSION_CRITICAL_RATIO: f64 = 10.;
const REGRESSION_CRITICAL_MS: f64 = 1_000.;
/// Temporary data per window worth changing a query or `work_mem` for.
const SPILL_BYTES: f64 = 64. * MIB;
/// Scanning a smaller table whole is normal and often the best plan.
const LARGE_TABLE_BYTES: f64 = 100. * MIB;
const LARGE_TABLE_ROWS: i64 = 1_000_000;
/// Rows read by sequential scans per window that show a real scan rather than
/// one stopped early by a limit.
const SCANNED_ROWS: i64 = 100_000;
/// Smaller indexes cost little to keep.
pub(super) const UNUSED_INDEX_BYTES: i64 = 10 * 1024 * 1024;
pub(super) const REDUNDANT_INDEX_BYTES: i64 = 1024 * 1024;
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
/// An idle open transaction holds back vacuum and can hold locks.
const IDLE_TRANSACTION_MS: f64 = 60_000.;
const LONG_TRANSACTION_MS: f64 = 15. * 60_000.;
const CRITICAL_TRANSACTION_MS: f64 = 60. * 60_000.;
/// Shorter waits are ordinary contention.
const LOCK_WAIT_MS: f64 = 5_000.;
const CRITICAL_LOCK_WAIT_MS: f64 = 60_000.;
/// One stalled sample can be a coincidence.
const STALLED_SAMPLES: i32 = 2;
/// Half a minute in which unrelated work made little progress.
const CRITICAL_STALL: i32 = 6;
/// Reads at or above this share of execution time make a statement I/O-bound.
const IO_BOUND_SHARE: f64 = 0.5;
/// Findings one rule may report per window.
const FINDINGS_PER_RULE: usize = 50;
/// Names or ids listed in one finding.
const LISTED: usize = 8;
const MIB: f64 = 1024. * 1024.;
/// Impact compares findings that measure time with findings that measure
/// bytes: bytes count as the time to read them at 1 GB/s.
const BYTES_PER_MS: f64 = 1_000_000.;

pub(super) const EDDINGTON_PREFIX: &str = "edd-";

/// Rules that need `pg_stat_statements` windows.
pub(super) const STATEMENT_RULES: &[&str] = &[
	"top_total_time",
	"slow_statement",
	"incomplete_statement",
	"regression",
	"temp_spill",
];
pub(super) const ACTIVITY_RULES: &[&str] = &["long_transaction", "lock_wait", "io_stall"];
pub(super) const CATALOG_RULES: &[&str] = &[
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
pub(super) struct Finding {
	pub(super) rule: &'static str,
	pub(super) subject: String,
	pub(super) severity: Severity,
	pub(super) impact: f64,
	pub(super) evidence: Value,
	pub(super) explanation: String,
	pub(super) suggestion: String,
}

/// What is stored about a statement besides its window counters.
#[derive(Clone, Debug, Default)]
pub(super) struct Known {
	/// The collector's own statement.
	pub(super) collector: bool,
	/// It only takes an advisory lock, so its time is spent waiting for one.
	pub(super) advisory_lock: bool,
	pub(super) components: Vec<String>,
}

/// Whether a statement does nothing but take an advisory lock. Its counters
/// hold the wait, which says nothing about its plan. The `pg_try_` functions
/// never wait.
pub(super) fn only_locks(text: &str) -> bool {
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
pub(super) struct History {
	pub(super) windows: i64,
	pub(super) median_ms: f64,
}

/// Cumulative table counters, and their change within the window.
#[derive(Clone, Debug, Default)]
pub(super) struct Table {
	pub(super) name: String,
	pub(super) bytes: i64,
	pub(super) live_rows: i64,
	pub(super) dead_rows: i64,
	pub(super) modified_rows: i64,
	pub(super) analyzed: bool,
	pub(super) scans: i64,
	pub(super) scanned_rows: i64,
	/// Statements of this window whose stored plan scans the table whole.
	pub(super) planned_by: Vec<i64>,
}

#[derive(Clone, Debug)]
pub(super) struct UnusedIndex {
	pub(super) name: String,
	pub(super) table: String,
	pub(super) bytes: i64,
	/// When this index was first reported, if it still is.
	pub(super) watched_since: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
pub(super) struct RedundantIndex {
	pub(super) name: String,
	pub(super) table: String,
	pub(super) covered_by: String,
	pub(super) bytes: i64,
}

#[derive(Default)]
pub(super) struct Catalog {
	pub(super) tables: Vec<Table>,
	pub(super) unused: Vec<UnusedIndex>,
	pub(super) redundant: Vec<RedundantIndex>,
}

pub(super) struct Facts<'a> {
	pub(super) now: DateTime<Utc>,
	pub(super) window: &'a Window,
	pub(super) activity: &'a Activity,
	pub(super) known: &'a HashMap<i64, Known>,
	pub(super) history: &'a HashMap<Key, History>,
	pub(super) catalog: &'a Catalog,
	pub(super) storage: &'a Storage,
	pub(super) block_bytes: f64,
	/// Whether the server measures read time.
	pub(super) io_timing: bool,
}

/// Findings of every rule, the most severe and costly first within each rule.
pub(super) fn evaluate(facts: &Facts<'_>) -> Vec<Finding> {
	let mut all = Vec::new();
	let mut rows = Vec::new();
	for statement in &facts.window.statements {
		let known = facts.known.get(&statement.key.query_id);
		if known.is_some_and(|known| known.collector) {
			continue;
		}
		let subject = Subject {
			statement,
			components: components(facts, statement.key.query_id),
			facts,
		};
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
	all.extend(facts.catalog.tables.iter().filter_map(sequential_scan));
	all.extend(facts.catalog.tables.iter().filter_map(dead_tuples));
	all.extend(facts.catalog.tables.iter().filter_map(stale_statistics));
	all.extend(
		facts
			.catalog
			.unused
			.iter()
			.map(|index| unused_index(index, facts.now)),
	);
	all.extend(facts.catalog.redundant.iter().map(redundant_index));
	all.extend(long_transactions(facts.activity));
	all.extend(lock_waits(facts.activity));
	all.extend(io_stall(facts.activity, facts.storage));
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

pub(super) fn is_eddington(component: &str) -> bool {
	component.starts_with(EDDINGTON_PREFIX)
}

/// Ad hoc sessions stay visible, but someone's manual query must not raise an
/// alarm. A statement nobody was seen running is treated the same way.
fn capped(severity: Severity, eddington: bool) -> Severity {
	if eddington { severity } else { Severity::Info }
}

/// Who ran a statement in this window, most samples first, or who was ever seen
/// running it when no sample caught it this time.
fn components(facts: &Facts<'_>, query_id: i64) -> Vec<String> {
	let mut seen: Vec<_> = facts
		.activity
		.queries
		.get(&query_id)
		.into_iter()
		.flat_map(|seen| &seen.components)
		.collect();
	seen.sort_by_key(|(_, samples)| std::cmp::Reverse(**samples));
	if seen.is_empty() {
		facts
			.known
			.get(&query_id)
			.map_or_default(|known| known.components.clone())
	} else {
		seen.into_iter().map(|(name, _)| name.clone()).collect()
	}
}

struct Subject<'a> {
	statement: &'a Statement,
	components: Vec<String>,
	facts: &'a Facts<'a>,
}

impl Subject<'_> {
	fn eddington(&self) -> bool {
		self.components
			.iter()
			.any(|component| is_eddington(component))
	}

	fn only_locks(&self) -> bool {
		self.facts
			.known
			.get(&self.statement.key.query_id)
			.is_some_and(|known| known.advisory_lock)
	}

	fn run_by(&self) -> String {
		let listed: Vec<_> = self
			.components
			.iter()
			.filter(|component| is_eddington(component) == self.eddington())
			.take(LISTED)
			.map(|component| component.trim_matches(['(', ')']))
			.collect();
		if listed.is_empty() {
			"No component was seen running it.".into()
		} else if self.eddington() {
			format!("Run by {}.", listed.join(", "))
		} else {
			format!("Run by an ad hoc session ({}).", listed.join(", "))
		}
	}

	fn finding(
		&self,
		rule: &'static str,
		severity: Severity,
		impact: f64,
		extra: Value,
		explanation: &str,
		suggestion: String,
	) -> Finding {
		let counters = &self.statement.counters;
		let mut evidence = Map::new();
		evidence.insert(
			"query_id".into(),
			json!(self.statement.key.query_id.to_string()),
		);
		evidence.insert("toplevel".into(), json!(self.statement.key.toplevel));
		evidence.insert(
			"components".into(),
			json!(self.components.iter().take(LISTED).collect::<Vec<_>>()),
		);
		evidence.insert("ad_hoc".into(), json!(!self.eddington()));
		evidence.insert("calls".into(), json!(counters.calls));
		evidence.insert("total_ms".into(), rounded(counters.total_ms));
		evidence.insert("mean_ms".into(), rounded(self.statement.mean_ms()));
		evidence.insert(
			"max_ms".into(),
			self.statement.max_ms.map_or(Value::Null, rounded),
		);
		if let Value::Object(extra) = extra {
			evidence.extend(extra);
		}
		Finding {
			rule,
			subject: self.statement.key.query_id.to_string(),
			severity: capped(severity, self.eddington()),
			impact,
			evidence: Value::Object(evidence),
			explanation: format!("{explanation} {}", self.run_by()),
			suggestion,
		}
	}

	fn reads(&self) -> Reads {
		Reads::new(&self.statement.counters, self.facts.io_timing)
	}

	fn top_total_time(&self) -> Option<Finding> {
		let total = self.facts.window.total_ms;
		let own = self.statement.counters.total_ms;
		if !self.statement.key.toplevel || total < TOP_MIN_WINDOW_MS || own < total * TOP_SHARE {
			return None;
		}
		let share = own / total;
		let reads = self.reads();
		let (time, advice) = if self.only_locks() {
			(
				"It only takes an advisory lock, so this is time spent waiting for other sessions to release it.".into(),
				"Shorten the transactions that hold the lock, or take it less often. The lock_wait findings name who blocks.".into(),
			)
		} else {
			(
				reads.sentence(),
				format!("Start here when reducing load. {}", reads.advice()),
			)
		};
		Some(self.finding(
			"top_total_time",
			Severity::Info,
			own,
			reads.evidence(json!({"share": rounded(share)})),
			&format!(
				"This statement used {} of the {} of database time in the window ({:.0}%). {time}",
				duration(own),
				duration(total),
				share * 100.,
			),
			advice,
		))
	}

	fn slow_statement(&self) -> Option<Finding> {
		let statement = self.statement;
		let calls = statement.counters.calls;
		let mean = statement.mean_ms();
		let slow_mean = calls >= SLOW_MEAN_CALLS && mean >= SLOW_MEAN_MS;
		let stall = statement.max_ms.filter(|&max| max >= SLOW_MAX_MS);
		if !slow_mean && stall.is_none() {
			return None;
		}
		let severity = if slow_mean && mean >= CRITICAL_MEAN_MS {
			Severity::Critical
		} else {
			Severity::Warning
		};
		let reads = self.reads();
		let longest = statement.max_ms.map_or_else(
			|| "the longest call is unknown".into(),
			|max| format!("the longest took {}", duration(max)),
		);
		let advice = if slow_mean {
			reads.advice().to_owned()
		} else if calls < SLOW_MEAN_CALLS {
			format!(
				"Too few calls to tell whether this is usual. {}",
				reads.advice()
			)
		} else {
			format!(
				"Most calls are fast, so look for what delayed the longest one: a lock wait, a cold cache, a checkpoint or unusual parameters. {}",
				reads.advice()
			)
		};
		Some(self.finding(
			"slow_statement",
			severity,
			statement.counters.total_ms,
			reads.evidence(json!({})),
			&format!(
				"{calls} completed calls took {} on average, and {longest}. {}",
				duration(mean),
				reads.sentence()
			),
			advice,
		))
	}

	fn incomplete_statement(&self) -> Option<Finding> {
		let statement = self.statement;
		let observed = statement.executing_ms;
		let completed = statement.longest_completed_ms();
		let least = if statement.still_running {
			STILL_RUNNING_MS
		} else {
			INCOMPLETE_MS
		};
		if observed < least || observed < completed * INCOMPLETE_RATIO {
			return None;
		}
		let state = if statement.still_running {
			"was still running when the window ended"
		} else {
			"was probably canceled"
		};
		let outcome = if statement.counters.calls == 0 {
			format!("No completed call was recorded in the window; it {state}.")
		} else {
			format!(
				"No completed call in the window took longer than {}; the long one {state}.",
				duration(completed)
			)
		};
		Some(self.finding(
			"incomplete_statement",
			// An index build or a vacuum may simply take this long.
			if statement.still_running {
				Severity::Info
			} else {
				Severity::Warning
			},
			observed,
			json!({
				"longest_running_ms": rounded(observed),
				"running_samples": statement.running_samples,
				"lock_wait_samples": statement.lock_wait_samples,
			}),
			&format!(
				"A call was seen running for {}. {outcome}",
				duration(observed)
			),
			if statement.lock_wait_samples > 0 {
				"It was seen waiting for a lock; check the lock_wait findings for the blocker.".into()
			} else {
				"Check the caller's log for a statement timeout, and the stored plan for the step that reads too much."
					.into()
			},
		))
	}

	fn regression(&self) -> Option<Finding> {
		let statement = self.statement;
		let history = self.facts.history.get(&statement.key)?;
		let mean = statement.mean_ms();
		let excess = mean - history.median_ms;
		if statement.counters.calls < REGRESSION_CALLS
			|| history.windows < REGRESSION_WINDOWS
			|| excess < REGRESSION_EXCESS_MS
			|| mean < history.median_ms * REGRESSION_RATIO
		{
			return None;
		}
		let severity = if excess >= REGRESSION_CRITICAL_MS
			&& mean >= history.median_ms * REGRESSION_CRITICAL_RATIO
		{
			Severity::Critical
		} else {
			Severity::Warning
		};
		let reads = self.reads();
		Some(self.finding(
			"regression",
			severity,
			excess * float(statement.counters.calls),
			reads.evidence(json!({
				"usual_mean_ms": rounded(history.median_ms),
				"history_windows": history.windows,
			})),
			&format!(
				"Calls now take {} on average, against a usual {} (the median of {} earlier windows). {}",
				duration(mean),
				duration(history.median_ms),
				history.windows,
				reads.sentence()
			),
			format!(
				"Look for what changed: data volume, statistics, a dropped index or competing load. {}",
				reads.advice()
			),
		))
	}

	fn temp_spill(&self) -> Option<Finding> {
		let written = float(self.statement.counters.temp_written) * self.facts.block_bytes;
		(written >= SPILL_BYTES).then(|| {
			self.finding(
				"temp_spill",
				Severity::Warning,
				written / BYTES_PER_MS,
				json!({
					"temp_written_bytes": rounded(written),
					"temp_read_bytes":
						rounded(float(self.statement.counters.temp_read) * self.facts.block_bytes),
				}),
				&format!(
					"It wrote {} of temporary files in the window because a sort, hash or materialized step did not fit in memory.",
					size(written)
				),
				"Sort or hash fewer rows, add an index that returns them in order, or raise work_mem for this component only."
					.into(),
			)
		})
	}
}

/// How much of a statement's time went to reading blocks into shared buffers.
struct Reads {
	blocks_per_call: f64,
	ms_per_call: f64,
	/// `None` when the server does not time reads.
	share: Option<f64>,
}

impl Reads {
	fn new(counters: &Counters, timed: bool) -> Self {
		let calls = float(counters.calls.max(1));
		let share = if counters.total_ms > 0. {
			// Parallel workers can read for longer than the statement ran.
			(counters.read_ms / counters.total_ms).min(1.)
		} else {
			0.
		};
		Self {
			blocks_per_call: float(counters.shared_read) / calls,
			ms_per_call: counters.read_ms / calls,
			share: (timed || counters.shared_read == 0).then_some(share),
		}
	}

	fn evidence(&self, extra: Value) -> Value {
		let mut evidence = json!({
			"read_blocks_per_call": rounded(self.blocks_per_call),
			"read_ms_per_call": self.share.map(|_| rounded(self.ms_per_call)),
			"read_share": self.share.map(rounded),
		});
		if let (Value::Object(evidence), Value::Object(extra)) = (&mut evidence, extra) {
			evidence.extend(extra);
		}
		evidence
	}

	fn sentence(&self) -> String {
		match self.share {
			Some(share) => format!(
				"Each call read {} blocks from storage in {}, {:.0}% of its time.",
				blocks(self.blocks_per_call),
				duration(self.ms_per_call),
				share * 100.
			),
			None => format!(
				"Each call read {} blocks from storage; the server does not time reads.",
				blocks(self.blocks_per_call)
			),
		}
	}

	fn advice(&self) -> &'static str {
		match self.share {
			Some(share) if share >= IO_BOUND_SHARE => {
				"Storage reads dominate, so the plan may already be right: make each call touch fewer blocks with a more selective or covering index, fewer rows per call, or better row locality."
			}
			Some(_) => {
				"Storage reads are not the main cost: compare the stored plan's estimated rows with the rows returned, and look for repeated or filtered-out work."
			}
			None => {
				"Turn on track_io_timing to learn whether storage reads dominate, then check the stored plan."
			}
		}
	}
}

fn sequential_scan(table: &Table) -> Option<Finding> {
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

fn unused_index(index: &UnusedIndex, now: DateTime<Utc>) -> Finding {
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

fn redundant_index(index: &RedundantIndex) -> Finding {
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

fn dead_tuples(table: &Table) -> Option<Finding> {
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

fn stale_statistics(table: &Table) -> Option<Finding> {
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

fn long_transactions(activity: &Activity) -> impl Iterator<Item = Finding> {
	activity.transactions.iter().filter_map(|(component, open)| {
		let idle = open.longest_idle_ms >= IDLE_TRANSACTION_MS;
		if !idle && open.longest_ms < LONG_TRANSACTION_MS {
			return None;
		}
		let severity = if open.longest_ms >= CRITICAL_TRANSACTION_MS && idle {
			Severity::Critical
		} else {
			Severity::Warning
		};
		let idling = if idle {
			format!(", and sat idle inside it for {}", duration(open.longest_idle_ms))
		} else {
			String::new()
		};
		Some(Finding {
			rule: "long_transaction",
			subject: component.clone(),
			severity: capped(severity, is_eddington(component)),
			impact: open.longest_ms,
			evidence: json!({
				"component": component, "ad_hoc": !is_eddington(component),
				"longest_ms": rounded(open.longest_ms), "longest_idle_ms": rounded(open.longest_idle_ms),
				"samples": open.samples, "query_id": open.query_id.map(|id| id.to_string()),
			}),
			explanation: format!(
				"{component} kept a transaction open for {}{idling}. Vacuum cannot remove rows deleted since it began.",
				duration(open.longest_ms)
			),
			suggestion: if idle {
				"Commit before waiting on anything other than the database.".into()
			} else {
				"Split the work into smaller transactions if it does not need one snapshot.".into()
			},
		})
	})
}

fn lock_waits(activity: &Activity) -> impl Iterator<Item = Finding> {
	activity
		.lock_waits
		.iter()
		.filter_map(|((waiting, blocking), wait)| {
			if wait.longest_ms < LOCK_WAIT_MS {
				return None;
			}
			let severity = if wait.longest_ms >= CRITICAL_LOCK_WAIT_MS {
				Severity::Critical
			} else {
				Severity::Warning
			};
			Some(Finding {
				rule: "lock_wait",
				subject: format!("{waiting} <- {blocking}"),
				severity: capped(severity, is_eddington(waiting)),
				impact: wait.longest_ms,
				evidence: json!({
					"waiting": waiting, "blocking": blocking, "ad_hoc": !is_eddington(waiting),
					"longest_ms": rounded(wait.longest_ms), "samples": wait.samples,
					"query_id": wait.query_id.map(|id| id.to_string()),
					"blocking_query_id": wait.blocking_query_id.map(|id| id.to_string()),
				}),
				explanation: format!(
					"A statement of {waiting} that waited for a lock had been running for {}. It was blocked by {blocking}.",
					duration(wait.longest_ms)
				),
				suggestion: format!(
					"Shorten the transaction of {blocking} that holds the lock, or set a lock_timeout in {waiting} so it can retry."
				),
			})
		})
}

/// Reports that unrelated sessions waited together. The measurements cannot
/// show why, so the finding names no cause.
fn io_stall(activity: &Activity, storage: &Storage) -> Option<Finding> {
	let stalls = &activity.stalls;
	if stalls.stalled < STALLED_SAMPLES {
		return None;
	}
	let sample_ms = super::SAMPLE.as_secs_f64() * 1_000.;
	let eddington = stalls
		.components
		.iter()
		.any(|component| is_eddington(component));
	let severity = if stalls.longest >= CRITICAL_STALL {
		Severity::Critical
	} else {
		Severity::Warning
	};
	let checkpoint = match (
		storage.count("checkpoints"),
		storage.time("checkpoint_write_ms"),
		storage.time("checkpoint_sync_ms"),
	) {
		(Some(0), ..) => "The server recorded no checkpoint in the window.".to_owned(),
		(Some(count), Some(write), Some(sync)) => format!(
			"The server recorded {count} checkpoints in the window; checkpoints spent {} writing and {} syncing.",
			duration(write),
			duration(sync)
		),
		_ => "Checkpoint activity is unknown.".to_owned(),
	};
	let wal_write = storage
		.time("wal_write_ms")
		.zip(storage.count("wal_writes").filter(|&writes| writes > 0))
		.map(|(ms, writes)| ms / float(writes));
	let wal = wal_write.map_or_else(
		|| "The time of WAL writes was not measured.".to_owned(),
		|ms| format!("A WAL write took {} on average.", duration(ms)),
	);
	let mut evidence = storage.columns();
	evidence.extend([
		("samples".into(), json!(stalls.samples)),
		("stalled_samples".into(), json!(stalls.stalled)),
		("longest_stall_samples".into(), json!(stalls.longest)),
		(
			"components".into(),
			json!(stalls.components.iter().take(LISTED).collect::<Vec<_>>()),
		),
		("ad_hoc".into(), json!(!eddington)),
		(
			"wal_write_mean_ms".into(),
			wal_write.map_or(Value::Null, rounded),
		),
	]);
	Some(Finding {
		rule: "io_stall",
		subject: "storage".into(),
		severity: capped(severity, eddington),
		impact: f64::from(stalls.stalled) * sample_ms,
		evidence: Value::Object(evidence),
		explanation: format!(
			"In {} of {} session samples, at least three sessions running different statements were waiting on storage at the same time, for up to {} samples in a row (about {}). {checkpoint} {wal}",
			stalls.stalled,
			stalls.samples,
			stalls.longest,
			duration(f64::from(stalls.longest) * sample_ms),
		),
		suggestion:
			"Check what else used the database volume at that time, such as backups, copies or other services."
				.into(),
	})
}

#[expect(
	clippy::cast_precision_loss,
	reason = "ratios, sizes and durations here do not need more than 53 bits"
)]
pub(super) fn float(value: i64) -> f64 {
	value as f64
}

fn rounded(value: f64) -> Value {
	json!((value * 1000.).round() / 1000.)
}

/// A mean below ten keeps a digit, so that most calls reading nothing does not
/// become "0 blocks".
fn blocks(per_call: f64) -> String {
	if per_call == 0. || per_call >= 10. {
		format!("{per_call:.0}")
	} else if per_call < 0.1 {
		"fewer than 0.1".into()
	} else {
		format!("{per_call:.1}")
	}
}

pub(super) fn duration(ms: f64) -> String {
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

pub(super) fn size(bytes: f64) -> String {
	if bytes < MIB {
		format!("{:.0} KiB", bytes / 1024.)
	} else if bytes < 1024. * MIB {
		format!("{:.0} MiB", bytes / MIB)
	} else {
		format!("{:.1} GiB", bytes / MIB / 1024.)
	}
}

#[cfg(test)]
mod tests {
	use super::super::activity::{LockWait, Stalls, Transaction};
	use super::*;

	const KEY: Key = Key {
		query_id: 42,
		toplevel: true,
	};

	fn statement(calls: i64, total_ms: f64, max_ms: Option<f64>) -> Statement {
		Statement {
			key: KEY,
			counters: Counters {
				calls,
				total_ms,
				..Counters::default()
			},
			max_ms,
			longest_running_ms: None,
			executing_ms: 0.,
			still_running: false,
			running_samples: 0,
			lock_wait_samples: 0,
		}
	}

	struct Case {
		window: Window,
		activity: Activity,
		known: HashMap<i64, Known>,
		history: HashMap<Key, History>,
		catalog: Catalog,
		storage: Storage,
		io_timing: bool,
	}

	impl Case {
		fn new() -> Self {
			Self {
				window: Window::default(),
				activity: Activity::default(),
				known: HashMap::from([(
					KEY.query_id,
					Known {
						components: vec!["edd-fixture".into()],
						..Known::default()
					},
				)]),
				history: HashMap::new(),
				catalog: Catalog::default(),
				storage: Storage::default(),
				io_timing: true,
			}
		}

		fn with(statement: Statement) -> Self {
			let mut case = Self::new();
			case.window.total_ms = statement.counters.total_ms;
			case.window.statements = vec![statement];
			case
		}

		fn findings(&self) -> Vec<Finding> {
			evaluate(&Facts {
				now: now(),
				window: &self.window,
				activity: &self.activity,
				known: &self.known,
				history: &self.history,
				catalog: &self.catalog,
				storage: &self.storage,
				block_bytes: 8192.,
				io_timing: self.io_timing,
			})
		}

		fn rule(&self, rule: &str) -> Option<Finding> {
			self.findings()
				.into_iter()
				.find(|finding| finding.rule == rule)
		}
	}

	fn now() -> DateTime<Utc> {
		DateTime::from_timestamp(1_700_000_000, 0).unwrap()
	}

	#[test]
	fn top_total_time_needs_a_busy_window_and_a_large_share() {
		let mut case = Case::with(statement(10, 15_000., None));
		case.window.total_ms = 50_000.;
		let finding = case.rule("top_total_time").unwrap();
		assert_eq!(finding.severity, Severity::Info);
		assert_eq!(finding.evidence["share"], json!(0.3));
		assert_eq!(finding.evidence["query_id"], json!("42"));
		case.window.total_ms = 151_000.;
		assert!(case.rule("top_total_time").is_none());
		// A large share of an almost idle window.
		case.window.total_ms = 29_000.;
		assert!(case.rule("top_total_time").is_none());
		// Nested time is already part of the caller's.
		case.window.total_ms = 50_000.;
		case.window.statements[0].key.toplevel = false;
		assert!(case.rule("top_total_time").is_none());
	}

	#[test]
	fn slow_statement_fires_on_the_mean_or_on_the_maximum_alone() {
		let mean = Case::with(statement(3, 3_000., None));
		assert_eq!(
			mean.rule("slow_statement").unwrap().severity,
			Severity::Warning
		);
		assert!(
			Case::with(statement(2, 2_000., Some(1_500.)))
				.rule("slow_statement")
				.is_none()
		);
		let critical = Case::with(statement(3, 90_000., None));
		assert_eq!(
			critical.rule("slow_statement").unwrap().severity,
			Severity::Critical
		);
		// 7 ms on average, with one 25-second stall.
		let stall = Case::with(statement(10_000, 70_000., Some(25_000.)))
			.rule("slow_statement")
			.unwrap();
		assert_eq!(stall.severity, Severity::Warning);
		assert_eq!(stall.evidence["mean_ms"], json!(7.0));
		assert_eq!(stall.evidence["max_ms"], json!(25_000.0));
		assert!(stall.explanation.contains("7.0 ms on average"));
		assert!(stall.suggestion.starts_with("Most calls are fast"));
		let once = Case::with(statement(1, 18_000., Some(18_000.)))
			.rule("slow_statement")
			.unwrap();
		assert!(once.suggestion.starts_with("Too few calls"));
		assert!(
			Case::with(statement(10_000, 70_000., Some(9_000.)))
				.rule("slow_statement")
				.is_none()
		);
	}

	#[test]
	fn read_time_decides_the_suggestion() {
		let mut case = Case::with(statement(4, 8_000., None));
		case.window.total_ms = 40_000.;
		case.window.statements[0].counters.shared_read = 4_000;
		case.window.statements[0].counters.read_ms = 7_600.;
		for rule in ["slow_statement", "top_total_time"] {
			let finding = case.rule(rule).unwrap();
			assert_eq!(finding.evidence["read_blocks_per_call"], json!(1000.0));
			assert_eq!(finding.evidence["read_ms_per_call"], json!(1900.0));
			assert_eq!(finding.evidence["read_share"], json!(0.95));
			assert!(finding.suggestion.contains("touch fewer blocks"));
		}
		case.window.statements[0].counters.read_ms = 100.;
		let finding = case.rule("slow_statement").unwrap();
		assert!(finding.suggestion.contains("not the main cost"));
		// Without timing, zero read time says nothing.
		case.io_timing = false;
		case.window.statements[0].counters.read_ms = 0.;
		let finding = case.rule("slow_statement").unwrap();
		assert_eq!(finding.evidence["read_share"], Value::Null);
		assert!(finding.suggestion.contains("track_io_timing"));
	}

	#[test]
	fn ad_hoc_sessions_are_labeled_and_never_exceed_info() {
		let mut case = Case::with(statement(3, 900_000., Some(400_000.)));
		case.known.get_mut(&42).unwrap().components = vec!["psql".into()];
		let finding = case.rule("slow_statement").unwrap();
		assert_eq!(finding.severity, Severity::Info);
		assert_eq!(finding.evidence["ad_hoc"], json!(true));
		assert!(finding.explanation.contains("ad hoc session (psql)"));
		// Nobody was seen running it.
		case.known.clear();
		assert_eq!(
			case.rule("slow_statement").unwrap().severity,
			Severity::Info
		);
		// An Eddington process runs the same statement.
		case.known.insert(
			42,
			Known {
				components: vec!["edd-fixture".into(), "psql".into()],
				..Known::default()
			},
		);
		let finding = case.rule("slow_statement").unwrap();
		assert_eq!(finding.severity, Severity::Critical);
		assert!(finding.explanation.ends_with("Run by edd-fixture."));
		// This time only someone's shell did.
		let seen = case.activity.queries.entry(42).or_default();
		seen.components.insert("psql".into(), 2);
		assert_eq!(
			case.rule("slow_statement").unwrap().severity,
			Severity::Info
		);
		let seen = case.activity.queries.entry(42).or_default();
		seen.components.insert("edd-fixture".into(), 1);
		let finding = case.rule("slow_statement").unwrap();
		assert_eq!(finding.severity, Severity::Critical);
		assert_eq!(
			finding.evidence["components"],
			json!(["psql", "edd-fixture"])
		);
	}

	#[test]
	fn the_collectors_own_statements_are_never_findings() {
		let mut case = Case::with(statement(3, 900_000., Some(400_000.)));
		case.known.get_mut(&42).unwrap().collector = true;
		assert!(case.findings().is_empty());
	}

	#[test]
	fn waiting_for_an_advisory_lock_is_only_a_share_of_the_load() {
		let mut case = Case::with(statement(20, 900_000., Some(400_000.)));
		case.history.insert(
			KEY,
			History {
				windows: 500,
				median_ms: 1.,
			},
		);
		assert!(case.rule("slow_statement").is_some());
		assert!(case.rule("regression").is_some());
		case.known.get_mut(&42).unwrap().advisory_lock = true;
		let findings = case.findings();
		assert_eq!(findings.len(), 1);
		assert_eq!(findings[0].rule, "top_total_time");
		assert!(
			findings[0]
				.explanation
				.contains("waiting for other sessions")
		);
		assert!(findings[0].suggestion.contains("lock_wait"));
		// Waits are still reported with the session that blocks.
		case.activity.lock_waits.insert(
			("edd-fixture".into(), "edd-other".into()),
			LockWait {
				samples: 2,
				longest_ms: 20_000.,
				query_id: Some(KEY.query_id),
				blocking_query_id: None,
			},
		);
		assert!(case.rule("lock_wait").is_some());
	}

	#[test]
	fn only_a_bare_advisory_lock_call_counts_as_one() {
		for text in [
			"SELECT pg_advisory_lock($1)",
			"select pg_catalog.pg_advisory_xact_lock(?);",
			" SELECT pg_advisory_xact_lock_shared($1, $2) ",
			"SELECT\n\tpg_advisory_lock_shared ( $1 )",
		] {
			assert!(only_locks(text), "{text}");
		}
		for text in [
			"SELECT pg_try_advisory_lock($1)",
			"SELECT pg_advisory_unlock($1)",
			"SELECT pg_advisory_xact_lock($1) FROM galaxy.system",
			"SELECT pg_advisory_xact_lock($1), count(*) FROM galaxy.system",
			"SELECT pg_advisory_xact_lock((SELECT max(address) FROM galaxy.system))",
			"SELECT count(*), pg_advisory_xact_lock($1)",
			"WITH l AS (SELECT pg_advisory_xact_lock($1)) SELECT FROM l",
			"SELECT address FROM galaxy.system",
			"",
		] {
			assert!(!only_locks(text), "{text}");
		}
	}

	#[test]
	fn incomplete_statement_compares_with_completed_calls() {
		let mut case = Case::with(statement(0, 0., None));
		case.window.statements[0].executing_ms = 40_000.;
		let finding = case.rule("incomplete_statement").unwrap();
		assert!(
			finding.explanation.contains(
				"No completed call was recorded in the window; it was probably canceled."
			)
		);
		// The last sample of a ten-second timeout.
		case.window.statements[0].executing_ms = 5_000.;
		assert!(case.rule("incomplete_statement").is_some());
		case.window.statements[0].executing_ms = 4_999.;
		assert!(case.rule("incomplete_statement").is_none());
		// An ordinary call that crosses the window's end is judged in the next one.
		case.window.statements[0].still_running = true;
		case.window.statements[0].executing_ms = 29_999.;
		assert!(case.rule("incomplete_statement").is_none());
		case.window.statements[0].executing_ms = 30_000.;
		let open = case.rule("incomplete_statement").unwrap();
		assert_eq!(open.severity, Severity::Info);
		assert!(
			open.explanation
				.contains("still running when the window ended")
		);
		// A completed call of similar length explains the observation.
		let mut case = Case::with(statement(1, 35_000., Some(35_000.)));
		case.window.statements[0].executing_ms = 40_000.;
		assert!(case.rule("incomplete_statement").is_none());
		// Without a proven maximum, the total still bounds every call.
		let mut case = Case::with(statement(100, 500., None));
		case.window.statements[0].executing_ms = 40_000.;
		assert!(case.rule("incomplete_statement").is_some());
	}

	#[test]
	fn regression_needs_calls_history_and_a_real_slowdown() {
		let mut case = Case::with(statement(20, 2_000., None));
		let mut check = |windows, median_ms| {
			case.history.insert(KEY, History { windows, median_ms });
			case.rule("regression")
		};
		let finding = check(12, 50.).unwrap();
		assert_eq!(finding.severity, Severity::Warning);
		assert_eq!(finding.evidence["usual_mean_ms"], json!(50.0));
		assert!(check(11, 50.).is_none());
		assert!(check(12, 51.).is_none());
		case.window.statements[0] = statement(19, 1_900., None);
		assert!(case.rule("regression").is_none());
		// Ten times slower, but only by a few milliseconds.
		case.window.statements[0] = statement(1_000, 10_000., None);
		case.history.insert(
			KEY,
			History {
				windows: 500,
				median_ms: 1.,
			},
		);
		assert!(case.rule("regression").is_none());
		case.window.statements[0] = statement(20, 40_000., None);
		assert_eq!(
			case.rule("regression").unwrap().severity,
			Severity::Critical
		);
	}

	#[test]
	fn temp_spill_needs_a_sizable_write() {
		let mut case = Case::with(statement(1, 10., None));
		case.window.statements[0].counters.temp_written = 8192;
		let finding = case.rule("temp_spill").unwrap();
		assert!(finding.explanation.contains("64 MiB"));
		case.window.statements[0].counters.temp_written = 8191;
		assert!(case.rule("temp_spill").is_none());
	}

	fn table() -> Table {
		Table {
			name: "s.t".into(),
			bytes: 200 * 1024 * 1024,
			live_rows: 1_000_000,
			analyzed: true,
			..Table::default()
		}
	}

	fn table_rule(rule: &str, table: Table) -> Option<Finding> {
		let mut case = Case::new();
		case.catalog.tables.push(table);
		case.rule(rule)
	}

	#[test]
	fn sequential_scan_names_planned_statements() {
		let scanned = Table {
			scans: 2,
			scanned_rows: 2_000_000,
			planned_by: vec![-9],
			..table()
		};
		let finding = table_rule("sequential_scan", scanned.clone()).unwrap();
		assert_eq!(finding.evidence["query_ids"], json!(["-9"]));
		let small = Table {
			bytes: 1,
			live_rows: 999_999,
			..scanned.clone()
		};
		assert!(table_rule("sequential_scan", small).is_none());
		let limited = Table {
			scanned_rows: 99_999,
			..scanned
		};
		assert!(table_rule("sequential_scan", limited).is_none());
		assert!(table_rule("sequential_scan", table()).is_none());
	}

	#[test]
	fn dead_tuples_need_both_count_and_share() {
		let bloated = Table {
			dead_rows: 900_000,
			..table()
		};
		assert!(table_rule("dead_tuples", bloated).is_some());
		let ordinary = Table {
			dead_rows: 200_000,
			..table()
		};
		assert!(table_rule("dead_tuples", ordinary).is_none());
		let tiny = Table {
			dead_rows: 99_999,
			live_rows: 0,
			..table()
		};
		assert!(table_rule("dead_tuples", tiny).is_none());
	}

	#[test]
	fn stale_statistics_cover_changed_and_never_analyzed_tables() {
		let changed = Table {
			modified_rows: 250_000,
			..table()
		};
		assert!(table_rule("stale_statistics", changed).is_some());
		let slightly = Table {
			modified_rows: 249_999,
			..table()
		};
		assert!(table_rule("stale_statistics", slightly).is_none());
		// Many changes matter on a large table before they are a large share.
		let large = |modified_rows| Table {
			modified_rows,
			live_rows: 48_000_000,
			..table()
		};
		assert_eq!(
			table_rule("stale_statistics", large(2_000_000))
				.unwrap()
				.severity,
			Severity::Info
		);
		assert_eq!(
			table_rule("stale_statistics", large(12_000_000))
				.unwrap()
				.severity,
			Severity::Warning
		);
		assert!(table_rule("stale_statistics", large(1_999_999)).is_none());
		let never = Table {
			analyzed: false,
			..table()
		};
		let finding = table_rule("stale_statistics", never).unwrap();
		assert!(finding.explanation.starts_with("No analyze"));
		let small = Table {
			analyzed: false,
			live_rows: 49_999,
			..table()
		};
		assert!(table_rule("stale_statistics", small).is_none());
	}

	#[test]
	fn unused_index_becomes_a_warning_after_a_week() {
		let mut case = Case::new();
		let check = |case: &mut Case, days: Option<i64>| {
			case.catalog.unused = vec![UnusedIndex {
				name: "s.i".into(),
				table: "s.t".into(),
				bytes: UNUSED_INDEX_BYTES,
				watched_since: days.map(|days| now() - chrono::TimeDelta::days(days)),
			}];
			case.rule("unused_index").unwrap()
		};
		let new = check(&mut case, None);
		assert_eq!(new.severity, Severity::Info);
		assert!(new.explanation.contains("less than a day"));
		assert_eq!(check(&mut case, Some(6)).severity, Severity::Info);
		let old = check(&mut case, Some(7));
		assert_eq!(old.severity, Severity::Warning);
		assert!(old.explanation.contains("Watched for 7 days"));
		assert!(old.suggestion.contains("replica"));
		case.catalog.unused.clear();
		assert!(case.rule("unused_index").is_none());
	}

	#[test]
	fn redundant_index_names_the_covering_index() {
		let mut case = Case::new();
		assert!(case.rule("redundant_index").is_none());
		case.catalog.redundant.push(RedundantIndex {
			name: "s.a".into(),
			table: "s.t".into(),
			covered_by: "s.ab".into(),
			bytes: REDUNDANT_INDEX_BYTES,
		});
		let finding = case.rule("redundant_index").unwrap();
		assert_eq!(finding.evidence["covered_by"], json!("s.ab"));
	}

	#[test]
	fn long_transaction_separates_idle_from_working_sessions() {
		let check = |component: &str, longest_ms, longest_idle_ms| {
			let mut case = Case::new();
			case.activity.transactions.insert(
				component.into(),
				Transaction {
					longest_ms,
					longest_idle_ms,
					..Transaction::default()
				},
			);
			case.rule("long_transaction")
		};
		assert!(check("edd-a", 14. * 60_000., 59_000.).is_none());
		let working = check("edd-a", 16. * 60_000., 0.).unwrap();
		assert_eq!(working.severity, Severity::Warning);
		let idle = check("edd-a", 61_000., 60_000.).unwrap();
		assert!(idle.suggestion.starts_with("Commit"));
		let hour = check("edd-a", 61. * 60_000., 60_000.).unwrap();
		assert_eq!(hour.severity, Severity::Critical);
		let manual = check("psql", 61. * 60_000., 60_000.).unwrap();
		assert_eq!(manual.severity, Severity::Info);
	}

	#[test]
	fn lock_wait_severity_follows_the_waiting_component() {
		let check = |waiting: &str, longest_ms| {
			let mut case = Case::new();
			case.activity.lock_waits.insert(
				(waiting.into(), "psql".into()),
				LockWait {
					samples: 2,
					longest_ms,
					query_id: Some(i64::MAX),
					blocking_query_id: None,
				},
			);
			case.rule("lock_wait")
		};
		assert!(check("edd-a", 4_999.).is_none());
		let finding = check("edd-a", 5_000.).unwrap();
		assert_eq!(finding.subject, "edd-a <- psql");
		assert_eq!(finding.evidence["query_id"], json!(i64::MAX.to_string()));
		assert_eq!(
			check("edd-a", 60_000.).unwrap().severity,
			Severity::Critical
		);
		assert_eq!(check("psql", 60_000.).unwrap().severity, Severity::Info);
	}

	#[test]
	fn io_stall_reports_shared_waits_without_naming_a_cause() {
		let mut case = Case::new();
		case.storage = Storage::default()
			.with("checkpoints", 1)
			.with("checkpoint_write_ms", 12_000)
			.with("checkpoint_sync_ms", 3_000)
			.with("wal_writes", 100)
			.with("wal_write_ms", 5_000);
		let mut check = |stalled, longest, component: &str| {
			case.activity.stalls = Stalls {
				samples: 60,
				stalled,
				longest,
				components: [component.to_owned()].into(),
				..Stalls::default()
			};
			case.rule("io_stall")
		};
		assert!(check(1, 1, "edd-a").is_none());
		let finding = check(3, 2, "edd-a").unwrap();
		assert_eq!(finding.severity, Severity::Warning);
		assert_eq!(finding.evidence["wal_write_mean_ms"], json!(50.0));
		for expected in [
			"3 of 60 session samples",
			"2 samples in a row (about 10.0 s)",
			"1 checkpoints in the window; checkpoints spent 12.0 s writing",
			"A WAL write took 50 ms on average",
		] {
			assert!(
				finding.explanation.contains(expected),
				"{}",
				finding.explanation
			);
		}
		assert!(finding.suggestion.contains("database volume"));
		assert_eq!(check(6, 6, "edd-a").unwrap().severity, Severity::Critical);
		assert_eq!(check(6, 6, "psql").unwrap().severity, Severity::Info);
		case.storage = Storage::default();
		let finding = case.rule("io_stall").unwrap();
		assert!(finding.explanation.contains("not measured"));
	}

	#[test]
	fn findings_are_bounded_and_unique_per_subject() {
		let mut case = Case::new();
		for index in 0..200 {
			case.catalog.tables.push(Table {
				name: format!("s.t{index}"),
				dead_rows: 1_000_000 + index,
				..table()
			});
		}
		case.window.statements = vec![
			statement(3, 9_000., None),
			Statement {
				key: Key {
					toplevel: false,
					..KEY
				},
				..statement(3, 6_000., None)
			},
		];
		let findings = case.findings();
		let count = |rule| findings.iter().filter(|f| f.rule == rule).count();
		assert_eq!(count("dead_tuples"), FINDINGS_PER_RULE);
		assert_eq!(count("slow_statement"), 1);
		let slow = findings.iter().find(|f| f.rule == "slow_statement");
		assert_eq!(slow.unwrap().evidence["total_ms"], json!(9000.0));
	}

	#[test]
	fn rare_reads_are_not_written_as_zero() {
		for (per_call, text) in [
			(0., "0"),
			(0.04, "fewer than 0.1"),
			(0.69, "0.7"),
			(9.96, "10.0"),
			(1000., "1000"),
		] {
			assert_eq!(blocks(per_call), text);
		}
	}

	#[test]
	fn every_rule_is_registered_once() {
		let mut names: Vec<_> = [STATEMENT_RULES, ACTIVITY_RULES, CATALOG_RULES].concat();
		names.sort_unstable();
		names.dedup();
		assert_eq!(names.len(), 13);
	}
}
