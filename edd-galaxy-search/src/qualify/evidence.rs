//! Measurements of searches, and what they prove.
use super::{Environment, Question, Reason};
use crate::{SearchKind, measure::Work};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, time::Duration};

/// The version of the format of a [`Book`].
pub const FORMAT: u32 = 1;

/// All evidence of an operator. It has only questions that the operator chose to
/// measure, never requests of players.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
	/// [`FORMAT`] when it was written.
	pub format: u32,
	/// The measurements, in any order.
	pub runs: Vec<Run>,
	/// Which of them do not count anymore.
	#[serde(default)]
	pub withdrawn: Vec<Withdrawal>,
}

impl Default for Book {
	fn default() -> Self {
		Self {
			format: FORMAT,
			runs: Vec::new(),
			withdrawn: Vec::new(),
		}
	}
}

/// Takes back all evidence that is older than it. Evidence measured later counts.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Withdrawal {
	/// Evidence counts only if it was measured after this.
	pub at: DateTime<Utc>,
	/// Which evidence it takes back.
	pub scope: Scope,
	/// For the operator. No decision repeats it.
	pub why: String,
}

/// What a [`Withdrawal`] is about.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
	/// All evidence.
	Everything,
	/// The evidence about one kind of search.
	Kind(SearchKind),
	/// The evidence about exactly this question.
	Question(Question),
}

impl Withdrawal {
	pub(super) fn covers(&self, question: &Question, measured_at: DateTime<Utc>) -> bool {
		measured_at <= self.at
			&& match &self.scope {
				Scope::Everything => true,
				Scope::Kind(kind) => *kind == question.kind,
				Scope::Question(withdrawn) => withdrawn == question,
			}
	}
}

/// Where the rows that were searched came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Data {
	/// Made up for a test or a demonstration. It never proves anything about others.
	Synthetic,
	/// A copy of the galaxy that the deployment searches.
	GalaxyCopy,
}

/// Measurements that were taken together.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
	/// When it began.
	pub measured_at: DateTime<Utc>,
	/// Whether the rows were made up.
	pub data: Data,
	/// The state of the database that was measured.
	pub environment: Environment,
	/// The time limit of each search.
	pub search_time_ms: u64,
	/// How many clients asked at once in [`Phase::Concurrent`].
	pub clients: u32,
	/// How many connections those clients shared.
	pub connections: u32,
	/// What was measured, by question and region.
	pub records: Vec<Record>,
}

/// Places around a point. Samples start at random ones of them.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
	/// Light-years from Sol.
	pub center: [f64; 3],
	/// 0 for the point alone.
	pub within_ly: f64,
}

impl Region {
	/// Whether a place is in the region. Its edge belongs to it.
	#[must_use]
	pub fn contains(&self, place: [f64; 3]) -> bool {
		let square: f64 = self
			.center
			.iter()
			.zip(place)
			.map(|(from, to)| (from - to).powi(2))
			.sum();
		square.sqrt() <= self.within_ly
	}
}

/// How dense the galaxy is around the places of the samples: systems in the map cell
/// of a place and the 26 cells around it, a cube with an edge of 96 light-years.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Nearby {
	/// The number at the place with the fewest systems around it.
	pub fewest: u64,
	/// The number at the place with the most systems around it.
	pub most: u64,
}

/// The measurements of one question in one region.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
	/// What was asked.
	pub question: Question,
	/// Where the samples started.
	pub region: Region,
	/// [`crate::SearchKind::strategy_revision`] of the program that measured it.
	pub strategy_revision: u32,
	/// How dense the galaxy is there.
	pub systems_nearby: Nearby,
	/// The ways it looked for rows, in the words of [`crate::measure::Strategy`].
	pub strategies: BTreeSet<String>,
	/// Why the searches ended, in the words of [`crate::measure::Stop`].
	pub stops: BTreeSet<String>,
	/// The indexes that it read, and the tables that it read whole. If they differ
	/// between two runs, the plans differ too.
	pub access: BTreeSet<String>,
	/// Every request that was measured, of all phases.
	pub samples: Vec<Sample>,
}

/// What a request had to compete with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
	/// A new session, and nothing in the buffers of `PostgreSQL`. The operating system
	/// may still have the pages.
	Cold,
	/// Right after the same request.
	Warm,
	/// Beside other clients with the same question.
	Concurrent,
}

impl Phase {
	/// Every phase. Evidence needs samples of each.
	pub const ALL: [Self; 3] = [Self::Cold, Self::Warm, Self::Concurrent];
}

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
	/// An answer that lacks no match which it should have.
	Complete,
	/// An answer that may lack matches.
	Partial,
	/// No answer, whatever the reason.
	Failed,
}

/// One request.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
	/// What the request had to compete with.
	pub phase: Phase,
	/// How it ended.
	pub end: End,
	/// Until the answer was there, waiting for a connection included.
	pub latency_ms: f64,
	/// Statements that looked something up, as in [`Work::statements`].
	pub statements: u32,
	/// Shells of map cells begun, as in [`Work::shells`].
	pub shells: u32,
	/// Searches run for the request, those around each row included.
	pub searches: u32,
	/// Rows in the answer, 0 without one.
	pub rows: usize,
	/// Blocks of 8 KiB that `PostgreSQL` read from its buffers or elsewhere, or nothing
	/// if that is not known.
	pub blocks: Option<u64>,
}

impl Sample {
	/// Reads what a meter measured of a request that has ended.
	#[must_use]
	pub fn new(phase: Phase, latency: Duration, work: &Work, blocks: Option<u64>) -> Self {
		let end = match work.answer {
			Some(_) if work.failure().is_none() => {
				if work.is_complete() && work.searches > 0 {
					End::Complete
				} else {
					End::Partial
				}
			}
			_ => End::Failed,
		};
		Self {
			phase,
			end,
			latency_ms: latency.as_secs_f64() * 1000.0,
			statements: work.statements,
			shells: work.shells,
			searches: work.searches,
			rows: work.answer.map_or(0, |answer| answer.rows),
			blocks,
		}
	}

	fn breach(&self, criteria: &Criteria) -> Option<Breach> {
		// Written so that a latency that is no number is too slow.
		let is_quick = self.latency_ms <= criteria.max_latency_ms;
		if self.end != End::Complete {
			Some(Breach::Unfinished)
		} else if self.statements > criteria.max_statements {
			Some(Breach::TooManyStatements)
		} else if self.blocks.is_some_and(|read| read > criteria.max_blocks) {
			Some(Breach::TooManyBlocks)
		} else if is_quick {
			None
		} else {
			Some(Breach::TooSlow)
		}
	}
}

/// How a sample is outside the bounds. If it is in several ways, the first counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Breach {
	Unfinished,
	TooManyStatements,
	TooManyBlocks,
	TooSlow,
}

/// What an operator calls quick and proven. There are no defaults, because no bound
/// suits every deployment.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Criteria {
	/// The most time until the answer is there, in milliseconds. A sample is within the
	/// bounds if it is complete and exceeds neither this nor the next two.
	pub max_latency_ms: f64,
	/// The most statements for one request.
	pub max_statements: u32,
	/// The most blocks of 8 KiB that `PostgreSQL` may read for one request.
	pub max_blocks: u64,
	/// The share of requests that must be within the bounds, above 0 and below 1.
	pub min_share_within: f64,
	/// How sure each phase must be of that share, at least 0.5 and below 1.
	pub confidence: f64,
	/// Samples that each phase needs at least.
	pub min_samples: usize,
	/// Clients at once that the concurrent phase needs at least, 2 or more.
	pub min_clients: u32,
	/// How old evidence may be, counted from [`Run::measured_at`].
	pub max_evidence_age_hours: u32,
	/// How old the last look at the database may be.
	pub max_environment_age_minutes: u32,
	/// How many times larger or smaller a table may be, 1 or more.
	pub max_size_change: f64,
}

impl Criteria {
	/// Whether each value is within its range. Without that, nothing is proven.
	#[must_use]
	pub fn is_valid(&self) -> bool {
		self.max_latency_ms.is_finite()
			&& self.max_latency_ms > 0.0
			&& self.min_share_within > 0.0
			&& self.min_share_within < 1.0
			&& (0.5..1.0).contains(&self.confidence)
			&& self.min_samples > 0
			&& self.min_clients > 1
			&& self.max_size_change.is_finite()
			&& self.max_size_change >= 1.0
	}
}

/// What the samples of a phase prove.
pub(super) enum Judged {
	Within,
	Outside(Breach),
	Unproven(Reason),
}

impl Record {
	/// What the samples of one phase prove. Each sample counts as one independent try
	/// that is within the bounds or not, so nothing is assumed about how times are
	/// distributed.
	pub(super) fn judge(&self, phase: Phase, clients: u32, criteria: &Criteria) -> Judged {
		let samples: Vec<_> = self.samples.iter().filter(|s| s.phase == phase).collect();
		let mut breaches: Vec<_> = samples.iter().filter_map(|s| s.breach(criteria)).collect();
		let (tries, outside) = (samples.len(), breaches.len());
		let most_outside = 1.0 - criteria.min_share_within;
		let doubt = 1.0 - criteria.confidence;
		if outside > 0 && at_least(tries, outside, most_outside) <= doubt {
			breaches.sort_unstable();
			let most_common = breaches
				.chunk_by(PartialEq::eq)
				.max_by_key(|same| same.len());
			if let Some(&[breach, ..]) = most_common {
				return Judged::Outside(breach);
			}
		}
		if tries == 0 {
			Judged::Unproven(Reason::PhaseMissing)
		} else if phase == Phase::Concurrent
			&& (clients < criteria.min_clients || tries < criteria.min_clients as usize)
		{
			Judged::Unproven(Reason::TooFewClients)
		} else if tries < criteria.min_samples {
			Judged::Unproven(Reason::TooFewSamples)
		} else if samples.iter().any(|sample| {
			sample.blocks.is_none()
				|| sample.latency_ms < 0.0
				|| (sample.end == End::Complete && (sample.searches == 0 || sample.statements == 0))
		}) {
			Judged::Unproven(Reason::WorkNotMeasured)
		} else if at_most(tries, outside, most_outside) <= doubt {
			Judged::Within
		} else if outside == 0 {
			// All are good, but so few would often be even if the share were too low.
			Judged::Unproven(Reason::TooFewSamples)
		} else {
			Judged::Unproven(Reason::Inconclusive)
		}
	}

	/// The samples of each phase that has some.
	#[must_use]
	pub fn summaries(&self, criteria: &Criteria) -> Vec<Summary> {
		Phase::ALL
			.into_iter()
			.filter_map(|phase| Summary::new(phase, &self.samples, criteria))
			.collect()
	}
}

/// The samples of one phase in short.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
	/// The phase that the numbers are about.
	pub phase: Phase,
	/// How many samples it has.
	pub samples: usize,
	/// Those with a complete answer.
	pub complete: usize,
	/// Those within the bounds of the criteria.
	pub within_bounds: usize,
	/// The true share within the bounds is between these. Each of the two limits holds
	/// with the confidence that the criteria ask for.
	pub share_within: [f64; 2],
	/// The median time in milliseconds, of all samples, however they ended.
	pub p50_ms: f64,
	/// Of 100 samples, 95 took at most so many milliseconds.
	pub p95_ms: f64,
	/// Of 100 samples, 99 took at most so many milliseconds.
	pub p99_ms: f64,
	/// The longest time in milliseconds.
	pub max_ms: f64,
	/// The most statements of one sample.
	pub max_statements: u32,
	/// The most blocks of one sample. `None` if a sample doesn't say it.
	pub max_blocks: Option<u64>,
}

impl Summary {
	fn new(phase: Phase, samples: &[Sample], criteria: &Criteria) -> Option<Self> {
		let samples: Vec<_> = samples.iter().filter(|s| s.phase == phase).collect();
		let mut times: Vec<_> = samples.iter().map(|sample| sample.latency_ms).collect();
		times.sort_by(f64::total_cmp);
		let max_ms = *times.last()?;
		let rank = |percent: usize| times[(times.len() * percent).div_ceil(100) - 1];
		let within = samples
			.iter()
			.filter(|sample| sample.breach(criteria).is_none())
			.count();
		Some(Self {
			phase,
			samples: samples.len(),
			complete: samples.iter().filter(|s| s.end == End::Complete).count(),
			within_bounds: within,
			share_within: share_within(samples.len(), within, criteria.confidence),
			p50_ms: rank(50),
			p95_ms: rank(95),
			p99_ms: rank(99),
			max_ms,
			max_statements: samples.iter().map(|s| s.statements).max()?,
			max_blocks: samples
				.iter()
				.map(|sample| sample.blocks)
				.try_fold(0, |most, blocks| Some(blocks?.max(most))),
		})
	}
}

/// The chance of `hits` or fewer in so many independent tries that each hit with this
/// chance.
#[expect(
	clippy::cast_precision_loss,
	reason = "nobody takes more samples than an f64 can count"
)]
fn at_most(tries: usize, hits: usize, chance: f64) -> f64 {
	if hits >= tries {
		return 1.0;
	}
	// Logarithms, because the first terms can be too small for an f64.
	let mut term = tries as f64 * (-chance).ln_1p();
	let mut sum = term.exp();
	for hit in 0..hits {
		term += ((tries - hit) as f64 / (hit + 1) as f64).ln() + (chance / (1.0 - chance)).ln();
		sum += term.exp();
	}
	sum.min(1.0)
}

/// The same for `hits` or more.
fn at_least(tries: usize, hits: usize, chance: f64) -> f64 {
	if hits == 0 {
		1.0
	} else {
		1.0 - at_most(tries, hits - 1, chance)
	}
}

/// The one-sided Clopper-Pearson limits of the share within the bounds.
fn share_within(tries: usize, within: usize, confidence: f64) -> [f64; 2] {
	let doubt = 1.0 - confidence;
	let outside = tries - within;
	// The largest chance for which this still holds. It has to hold for small ones.
	let last = |holds: &dyn Fn(f64) -> bool| {
		let (mut low, mut high) = (0.0, 1.0);
		for _ in 0..40 {
			let middle = f64::midpoint(low, high);
			if holds(middle) {
				low = middle;
			} else {
				high = middle;
			}
		}
		low
	};
	let most_outside = if within == 0 {
		1.0
	} else {
		last(&|chance| at_most(tries, outside, chance) > doubt)
	};
	let fewest_outside = last(&|chance| at_least(tries, outside, chance) <= doubt);
	[
		1.0 - most_outside,
		if outside == 0 {
			1.0
		} else {
			1.0 - fewest_outside
		},
	]
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_limits_of_a_share_are_those_of_clopper_and_pearson() {
		let close = |found: f64, expected: f64| {
			assert!((found - expected).abs() < 1e-4, "{found}, not {expected}");
		};
		// Without a miss the lower limit is the n-th root of the doubt.
		close(share_within(299, 299, 0.95)[0], 0.05_f64.powf(1.0 / 299.0));
		close(share_within(299, 299, 0.95)[1], 1.0);
		close(share_within(5, 0, 0.95)[0], 0.0);
		close(share_within(5, 0, 0.95)[1], 1.0 - 0.05_f64.powf(0.2));
		// 8 of 10, from published tables of the two-sided 90 % interval.
		close(share_within(10, 8, 0.95)[0], 0.4931);
		close(share_within(10, 8, 0.95)[1], 0.9632);
		// Large numbers stay finite.
		let [low, high] = share_within(100_000, 50_000, 0.95);
		assert!(low < 0.5 && 0.5 < high && high - low < 0.01);
	}

	#[test]
	fn chances_add_up() {
		assert!((at_most(4, 1, 0.5) - 5.0 / 16.0).abs() < 1e-12);
		assert!((at_least(4, 2, 0.5) - 11.0 / 16.0).abs() < 1e-12);
		assert!((at_least(4, 0, 0.5) - 1.0).abs() < 1e-12);
	}
}
