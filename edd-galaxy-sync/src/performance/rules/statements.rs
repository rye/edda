//! Rules about single statements.
use super::{
	super::statements::{Counters, Statement},
	BYTES_PER_MS, Facts, Finding, LISTED, MIB, Severity, capped, duration, float, is_eddington,
	rounded, size,
};
use serde_json::{Map, Value, json};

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
pub(crate) const REGRESSION_CALLS: i64 = 20;
const REGRESSION_WINDOWS: i64 = 12;
const REGRESSION_RATIO: f64 = 2.;
/// Smaller slowdowns do not matter in practice.
pub(crate) const REGRESSION_EXCESS_MS: f64 = 20.;
const REGRESSION_CRITICAL_RATIO: f64 = 10.;
const REGRESSION_CRITICAL_MS: f64 = 1_000.;
/// Temporary data per window worth changing a query or `work_mem` for.
const SPILL_BYTES: f64 = 64. * MIB;
/// Reads at or above this share of execution time make a statement I/O-bound.
const IO_BOUND_SHARE: f64 = 0.5;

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

/// A statement that ran in the window, and who ran it.
pub(super) struct Subject<'a> {
	statement: &'a Statement,
	components: Vec<String>,
	facts: &'a Facts<'a>,
}

impl<'a> Subject<'a> {
	pub(super) fn new(statement: &'a Statement, facts: &'a Facts<'a>) -> Self {
		Self {
			statement,
			components: components(facts, statement.key.query_id),
			facts,
		}
	}

	fn eddington(&self) -> bool {
		self.components
			.iter()
			.any(|component| is_eddington(component))
	}

	pub(super) fn only_locks(&self) -> bool {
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

	pub(super) fn top_total_time(&self) -> Option<Finding> {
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

	pub(super) fn slow_statement(&self) -> Option<Finding> {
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

	pub(super) fn incomplete_statement(&self) -> Option<Finding> {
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

	pub(super) fn regression(&self) -> Option<Finding> {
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

	pub(super) fn temp_spill(&self) -> Option<Finding> {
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

/// A mean below ten keeps a digit, so that most calls reading nothing does not
/// become "0 blocks".
pub(super) fn blocks(per_call: f64) -> String {
	if per_call == 0. || per_call >= 10. {
		format!("{per_call:.0}")
	} else if per_call < 0.1 {
		"fewer than 0.1".into()
	} else {
		format!("{per_call:.1}")
	}
}
