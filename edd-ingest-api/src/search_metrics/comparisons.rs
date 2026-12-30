//! What a search that ran out of time would have found with more of it.
//!
//! A few incomplete searches run again in the background, whole and with a larger but
//! finite time, and the two answers are compared. Nobody waits for that, and it never
//! runs beside a search that somebody does wait for. A request is kept in memory until
//! it has been compared. Afterwards only counts are left, by the shape of requests.
use super::{Request, SearchMetrics, Shaped, Tally, Times, float, name, round};
use crate::database::GalaxyReader;
use anyhow::{Result, ensure};
use axum::{body::Bytes, http::StatusCode};
use edd_galaxy_search::{
	DEFAULT_TIME, SearchKind,
	measure::{self, Both, Difference, Origin, Outline, Stop, Winner, Work},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, VecDeque},
	sync::{
		Arc, Mutex, PoisonError,
		atomic::{AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

/// Requests that wait to be compared.
const QUEUE: usize = 4;
/// Shapes that are told apart. Comparisons of further ones count without a shape.
const MOST_GROUPS: usize = 100;
const HOUR: Duration = Duration::from_secs(3600);
/// How often somebody looks whether other searches need the database.
const CHECK: Duration = Duration::from_millis(50);
/// Shorter use of the database, such as looking up a position, disturbs nobody.
const SHORT: Duration = Duration::from_millis(100);

/// `[edd-ingest-api.search_comparisons]`. Without the table nothing is compared.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
	/// One in so many incomplete searches is taken, at random.
	one_in: u32,
	/// How long the search may take when it runs again.
	seconds: u64,
	most_per_hour: usize,
	/// Until the API starts again.
	most_total: u64,
}

impl Default for Settings {
	fn default() -> Self {
		Self {
			one_in: 20,
			seconds: 20,
			most_per_hour: 6,
			most_total: 100,
		}
	}
}

impl Settings {
	pub(crate) fn limits(&self) -> Result<Limits> {
		ensure!(
			(1..=1_000_000).contains(&self.one_in)
				&& (5..=60).contains(&self.seconds)
				&& (1..=60).contains(&self.most_per_hour)
				&& (1..=1000).contains(&self.most_total),
			"search_comparisons allows one_in 1–1000000, seconds 5–60, most_per_hour 1–60 and most_total 1–1000"
		);
		Ok(Limits {
			one_in: self.one_in,
			time: Duration::from_secs(self.seconds),
			most_per_hour: self.most_per_hour,
			most_total: self.most_total,
			quiet: Duration::from_secs(2),
			most_wait: Duration::from_secs(60),
		})
	}
}

/// What bounds the comparisons.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
	pub(crate) one_in: u32,
	pub(crate) time: Duration,
	pub(crate) most_per_hour: usize,
	pub(crate) most_total: u64,
	/// How long no other search may have run before a comparison starts.
	pub(crate) quiet: Duration,
	/// How long a request may wait for that. Later the stored facts would differ more.
	pub(crate) most_wait: Duration,
}

/// The comparisons of this process, or nothing if there are none.
#[derive(Clone, Default)]
pub(crate) struct Comparisons(Option<Arc<Sampler>>);

struct Sampler {
	limits: Limits,
	started: u64,
	queue: mpsc::Sender<Candidate>,
	book: Arc<Mutex<Book>>,
	/// Incomplete searches that nobody decided about, because the book was in use.
	missed: AtomicU64,
}

/// An incomplete search that will run again.
struct Candidate {
	kind: SearchKind,
	shape: Shaped,
	/// The request as it was sent.
	body: Bytes,
	first: Outline,
	cost: Cost,
	at: Instant,
}

/// What becomes of an incomplete search. The first that applies counts.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Choice {
	/// It did not run out of time, but was ended by something else.
	OtherStop,
	/// It starts at a commander or asks a journal.
	Private,
	NotDrawn,
	TotalReached,
	HourFull,
	QueueFull,
	Taken,
}

impl Choice {
	const ALL: [Self; 7] = [
		Self::OtherStop,
		Self::Private,
		Self::NotDrawn,
		Self::TotalReached,
		Self::HourFull,
		Self::QueueFull,
		Self::Taken,
	];
}

/// How a comparison ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum End {
	/// There was no quiet moment for it in time.
	Expired,
	/// It ended early, because somebody else searched.
	Yielded,
	/// The API stopped.
	Canceled,
	Failed,
	/// The answers cannot be compared, because the stored facts changed.
	DataChanged,
	Completed,
	/// It ran out of time as well.
	CutOffAgain,
}

impl End {
	const ALL: [Self; 7] = [
		Self::Expired,
		Self::Yielded,
		Self::Canceled,
		Self::Failed,
		Self::DataChanged,
		Self::Completed,
		Self::CutOffAgain,
	];
}

#[derive(Clone, Default)]
struct Book {
	/// When the last ones were taken, the oldest first.
	hour: VecDeque<Instant>,
	choices: [u64; Choice::ALL.len()],
	ends: [u64; End::ALL.len()],
	totals: Results,
	groups: BTreeMap<(SearchKind, Shaped), Results>,
}

#[derive(Clone, Default)]
struct Results {
	completed: Tallies,
	cut_off_again: Tallies,
}

/// What a search cost, without waiting for a connection.
#[derive(Clone, Copy)]
struct Cost {
	time: Duration,
	statement_time: Duration,
	statements: u32,
	shells: u32,
}

impl Cost {
	fn new(latency: Duration, work: &Work) -> Self {
		Self {
			time: latency.saturating_sub(work.pool_wait.unwrap_or_default()),
			statement_time: work.statement_time,
			statements: work.statements,
			shells: work.shells,
		}
	}

	/// A search that runs again repeats what the first one did, so only the rest is
	/// what a longer first search would have cost more.
	fn beyond(self, first: Self) -> Self {
		Self {
			time: self.time.saturating_sub(first.time),
			statement_time: self.statement_time.saturating_sub(first.statement_time),
			statements: self.statements.saturating_sub(first.statements),
			shells: self.shells.saturating_sub(first.shells),
		}
	}
}

#[derive(Clone, Default)]
struct Costs {
	time: Times,
	statement_time: Times,
	statements: Tally,
	shells: Tally,
}

impl Costs {
	fn add(&mut self, cost: Cost) {
		self.time.add(cost.time);
		self.statement_time.add(cost.statement_time);
		self.statements.add(cost.statements);
		self.shells.add(cost.shells);
	}

	fn report(&self, count: u64) -> Value {
		json!({
			"time_ms": self.time.report(),
			"statement_time_ms": self.statement_time.report(),
			"statements": self.statements.report(count),
			"shells": self.shells.report(count),
		})
	}
}

const WINNERS: [(Winner, &str); 5] = [
	(Winner::Nothing, "still_nothing"),
	(Winner::Same, "same"),
	(Winner::SameWithOtherDetails, "same_with_other_details"),
	(Winner::Appeared, "appeared"),
	(Winner::Replaced, "replaced"),
];

/// Comparisons that ended the same way.
#[derive(Clone, Default)]
struct Tallies {
	count: u64,
	winners: [u64; WINNERS.len()],
	new_rows: Tally,
	gone_rows: Tally,
	other_details: Tally,
	more_rows: Tally,
	full: u64,
	/// Those whose later answer has every match, and how many the first one lacked.
	counted: u64,
	missing_matches: Tally,
	not_farther: u64,
	/// Sums for the first and the later answers.
	shares: Both<f64>,
	first: Costs,
	whole: Costs,
	beyond: Costs,
	not_slower: u64,
}

impl Tallies {
	fn add(&mut self, found: &Difference, has_every_match: bool, first: Cost, whole: Cost) {
		let tally = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
		self.count += 1;
		self.winners[found.winner as usize] += 1;
		self.new_rows.add(tally(found.new_rows));
		self.gone_rows.add(tally(found.gone_rows));
		self.other_details.add(tally(found.other_details));
		let more = tally(found.rows.later.saturating_sub(found.rows.first));
		self.more_rows.add(more);
		self.full += u64::from(found.is_full);
		if has_every_match {
			self.counted += 1;
			self.missing_matches.add(more);
		}
		self.not_farther += u64::from(!found.looked_farther);
		self.shares.first += found.shares.first;
		self.shares.later += found.shares.later;
		self.first.add(first);
		self.whole.add(whole);
		self.beyond.add(whole.beyond(first));
		self.not_slower += u64::from(whole.time <= first.time);
	}

	fn report(&self, is_lower_bound: bool) -> Value {
		let winners = WINNERS.iter().zip(self.winners);
		let winners: serde_json::Map<_, _> = winners
			.map(|((_, name), count)| ((*name).to_owned(), count.into()))
			.collect();
		let share = |sum: f64| (self.count > 0).then(|| round(sum / float(self.count)));
		json!({
			"comparisons": self.count,
			"is_lower_bound": is_lower_bound,
			"best_result": winners,
			"listed_results": {
				"new": self.new_rows.report(self.count),
				"gone": self.gone_rows.report(self.count),
				"with_other_details": self.other_details.report(self.count),
				"more": self.more_rows.report(self.count),
				"lists_at_the_limit": self.full,
			},
			"all_matches": {
				"counted": self.counted,
				"missing_from_the_first": self.missing_matches.report(self.counted),
			},
			"searched_radius_share": {"first": share(self.shares.first), "again": share(self.shares.later)},
			"not_farther": self.not_farther,
			"cost": {
				"first": self.first.report(self.count),
				"again_from_the_start": self.whole.report(self.count),
				"beyond_the_first": self.beyond.report(self.count),
				"not_slower": self.not_slower,
			},
		})
	}
}

impl Comparisons {
	/// Starts to compare, until `stop` is true or nobody can add a search.
	pub(crate) fn start(
		limits: Limits,
		// Whom the comparisons must not disturb.
		others: Vec<GalaxyReader>,
		reader: GalaxyReader,
		metrics: SearchMetrics,
		stop: watch::Receiver<bool>,
	) -> Self {
		let (sender, queue) = mpsc::channel(QUEUE);
		let book = Arc::<Mutex<Book>>::default();
		let worker = Worker {
			limits,
			others,
			reader,
			// Nothing that runs again is taken once more.
			metrics: SearchMetrics {
				comparisons: Self::default(),
				..metrics
			},
			book: Arc::clone(&book),
		};
		tokio::spawn(worker.run(queue, stop));
		Self(Some(Arc::new(Sampler {
			limits,
			started: crate::now(),
			queue: sender,
			book,
			missed: AtomicU64::new(0),
		})))
	}

	/// Whether a search that begins now would be taken. It is decided before anything
	/// is known of the search, so it favors none.
	pub(super) fn draw(&self) -> bool {
		self.0.as_ref().is_some_and(|sampler| {
			let one_in = sampler.limits.one_in;
			one_in == 1 || getrandom::u32().is_ok_and(|drawn| drawn % one_in == 0)
		})
	}

	pub(super) fn sample(&self, request: &Request, body: &Bytes, status: StatusCode) {
		let Some(sampler) = &self.0 else {
			return;
		};
		let work = request.meter.work();
		if status != StatusCode::OK || work.is_complete() {
			return;
		}
		// Whoever asked is still waiting for the answer.
		let Ok(mut book) = sampler.book.try_lock() else {
			sampler.missed.fetch_add(1, Ordering::Relaxed);
			return;
		};
		let choice = sampler.choose(&mut book, request, &work, body);
		book.choices[choice as usize] += 1;
	}

	pub(super) fn report(&self, limit: usize) -> Value {
		let Some(sampler) = &self.0 else {
			return json!({"status": "disabled"});
		};
		let book = lock(&sampler.book).clone();
		let limits = sampler.limits;
		let counts = |names: Vec<String>, counts: &[u64]| -> serde_json::Map<_, _> {
			names
				.into_iter()
				.zip(counts.iter().copied().map(Value::from))
				.collect()
		};
		let mut sampling = counts(Choice::ALL.map(name).to_vec(), &book.choices);
		sampling.insert("incomplete".into(), book.choices.iter().sum::<u64>().into());
		sampling.insert(
			"missed".into(),
			sampler.missed.load(Ordering::Relaxed).into(),
		);
		let mut groups: Vec<_> = book.groups.iter().collect();
		groups.sort_by_key(|(_, results)| std::cmp::Reverse(results.count()));
		let omitted = groups.len().saturating_sub(limit);
		groups.truncate(limit);
		let groups: Vec<_> = groups
			.into_iter()
			.map(|((kind, shape), results)| {
				let mut group = results.report();
				group["kind"] = json!(kind);
				group["shape"] = shape.report();
				group
			})
			.collect();
		let mut report = book.totals.report();
		report["status"] = if sampler.queue.is_closed() {
			"stopped"
		} else {
			"available"
		}
		.into();
		report["since_unix"] = sampler.started.into();
		report["policy"] = json!({
			"one_in": limits.one_in,
			"first_time_ms": milliseconds(DEFAULT_TIME),
			"time_ms": milliseconds(limits.time),
			"most_per_hour": limits.most_per_hour,
			"most_total": limits.most_total,
			"at_once": 1,
			"queue": QUEUE,
			"most_wait_ms": milliseconds(limits.most_wait),
		});
		report["bias"] = json!([
			"only_answers_cut_off_by_time",
			"no_requests_that_need_a_journal",
			"only_while_nobody_else_searches",
			"the_first_of_an_hour_are_favored",
		]);
		report["limitations"] = json!([
			"no_shared_snapshot",
			"data_may_be_cached_since_the_first_search",
			"more_time_is_divided_differently_between_strategies",
			"load_of_other_programs_is_not_seen",
		]);
		report["sampling"] = sampling.into();
		report["ended"] = counts(End::ALL.map(name).to_vec(), &book.ends).into();
		report["groups"] = groups.into();
		report["groups_omitted"] = omitted.into();
		report
	}
}

impl Sampler {
	fn choose(&self, book: &mut Book, request: &Request, work: &Work, body: &Bytes) -> Choice {
		if !matches!(
			work.stop(),
			Some(Stop::BudgetExhausted | Stop::StatementTimeout)
		) {
			return Choice::OtherStop;
		}
		if !measure::can_compare(request.kind, body) {
			return Choice::Private;
		}
		let Some(first) = request.meter.outline() else {
			return Choice::NotDrawn;
		};
		if book.choices[Choice::Taken as usize] >= self.limits.most_total {
			return Choice::TotalReached;
		}
		let now = Instant::now();
		let is_old = |at: &Instant| now.duration_since(*at) >= HOUR;
		while book.hour.front().is_some_and(is_old) {
			book.hour.pop_front();
		}
		if book.hour.len() >= self.limits.most_per_hour {
			return Choice::HourFull;
		}
		let Ok(place) = self.queue.try_reserve() else {
			return Choice::QueueFull;
		};
		place.send(Candidate {
			kind: request.kind,
			shape: (request.shape.clone()).map_or(Shaped::Unreadable, Shaped::Known),
			body: body.clone(),
			first: first.clone(),
			cost: Cost::new(request.start.elapsed(), work),
			at: now,
		});
		book.hour.push_back(now);
		Choice::Taken
	}
}

impl Results {
	fn count(&self) -> u64 {
		self.completed.count + self.cut_off_again.count
	}

	fn report(&self) -> Value {
		json!({
			"completed": self.completed.report(false),
			"cut_off_again": self.cut_off_again.report(true),
		})
	}
}

impl Book {
	fn add(&mut self, candidate: &Candidate, found: &Difference, again: &Work, whole: Cost) -> End {
		if found.data_changed {
			return End::DataChanged;
		}
		let is_complete = again.is_complete();
		// Trades compare only so many stations, so their number says nothing.
		let has_every_match = is_complete
			&& found.is_whole_radius()
			&& !found.is_full
			&& candidate.kind != SearchKind::Trades;
		let mut key = (candidate.kind, candidate.shape.clone());
		if self.groups.len() >= MOST_GROUPS && !self.groups.contains_key(&key) {
			key.1 = Shaped::Folded;
		}
		for results in [&mut self.totals, self.groups.entry(key).or_default()] {
			let tallies = if is_complete {
				&mut results.completed
			} else {
				&mut results.cut_off_again
			};
			tallies.add(found, has_every_match, candidate.cost, whole);
		}
		if is_complete {
			End::Completed
		} else {
			End::CutOffAgain
		}
	}
}

/// Runs searches again, one after the other.
struct Worker {
	limits: Limits,
	others: Vec<GalaxyReader>,
	reader: GalaxyReader,
	metrics: SearchMetrics,
	book: Arc<Mutex<Book>>,
}

impl Worker {
	async fn run(self, mut queue: mpsc::Receiver<Candidate>, mut stop: watch::Receiver<bool>) {
		loop {
			let candidate = tokio::select! {
				biased;
				() = stopped(&mut stop) => break,
				candidate = queue.recv() => candidate,
			};
			let Some(candidate) = candidate else {
				return;
			};
			let end = tokio::select! {
				biased;
				() = stopped(&mut stop) => End::Canceled,
				end = self.compare(&candidate) => end,
			};
			lock(&self.book).ends[end as usize] += 1;
		}
		// Nobody can add more, and what waits is counted and forgotten.
		queue.close();
		while queue.try_recv().is_ok() {
			lock(&self.book).ends[End::Canceled as usize] += 1;
		}
	}

	async fn compare(&self, candidate: &Candidate) -> End {
		if !self
			.is_quiet_before(candidate.at + self.limits.most_wait)
			.await
		{
			return End::Expired;
		}
		let (kind, body) = (candidate.kind, &candidate.body);
		let Some(request) = self.metrics.start(Origin::Background, kind, body) else {
			return End::Failed;
		};
		let meter = request.meter();
		let center = candidate.first.center();
		let again = crate::galaxy::repeat(&self.reader, kind, body, center, self.limits.time);
		// A search that is dropped closes its connection, and the server ends its
		// statement. The metrics then count the request as abandoned.
		let status = tokio::select! {
			biased;
			() = self.disturbs() => return End::Yielded,
			status = meter.scope(again) => status,
		};
		let work = meter.work();
		let whole = Cost::new(request.start.elapsed(), &work);
		request.end(status);
		let Some(later) = meter.outline().filter(|_| status == StatusCode::OK) else {
			return End::Failed;
		};
		let found = candidate.first.compare(later);
		lock(&self.book).add(candidate, &found, &work, whole)
	}

	fn in_use(&self) -> usize {
		self.others.iter().map(GalaxyReader::in_use).sum()
	}

	/// Waits until nobody has searched for a while. False if that takes too long.
	async fn is_quiet_before(&self, end: Instant) -> bool {
		let mut use_ = Use::default();
		let mut quiet = Instant::now();
		loop {
			let now = Instant::now();
			if now >= end {
				return false;
			}
			let in_use = self.in_use();
			if use_.disturbs(in_use, now) {
				quiet = now;
			} else if in_use == 0 && now.duration_since(quiet) >= self.limits.quiet {
				return true;
			}
			tokio::time::sleep(CHECK).await;
		}
	}

	/// Ends when somebody else searches.
	async fn disturbs(&self) {
		let mut use_ = Use::default();
		while !use_.disturbs(self.in_use(), Instant::now()) {
			tokio::time::sleep(CHECK).await;
		}
	}
}

/// Since when others use the database.
#[derive(Default)]
struct Use(Option<Instant>);

impl Use {
	/// Whether a comparison would be in the way of so many connections.
	fn disturbs(&mut self, in_use: usize, now: Instant) -> bool {
		if in_use == 0 {
			self.0 = None;
			return false;
		}
		let since = *self.0.get_or_insert(now);
		in_use > 1 || now.duration_since(since) >= SHORT
	}
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
	// Whoever could say so is gone, or said so.
	let _ended = stop.wait_for(|stopped| *stopped).await;
}

fn lock(book: &Mutex<Book>) -> std::sync::MutexGuard<'_, Book> {
	book.lock().unwrap_or_else(PoisonError::into_inner)
}

fn milliseconds(time: Duration) -> u64 {
	u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
