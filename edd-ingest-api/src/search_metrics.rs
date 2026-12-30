//! How often searches near a point answer in full, and what they cost.
//!
//! Counts are kept in this process for a day, in clock hours, by the shape of a
//! request and never with its values. Nothing is written to a file or database. A
//! search never waits for this: a sample that cannot be added at once is dropped
//! and counted.
use axum::{Router, body::Bytes, http::StatusCode, middleware, response::Response};
use edd_galaxy_search::{
	SearchKind,
	measure::{self, Meter, Origin, Shape, Stop, Strategy, Work},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
	sync::{
		Arc, Mutex, TryLockError,
		atomic::{AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};

mod comparisons;
#[cfg(test)]
pub(crate) use comparisons::Limits;
pub(crate) use comparisons::{Comparisons, Settings};

/// Hours that are kept, the current one included.
pub(crate) const MOST_HOURS: u64 = 24;
/// Groups that one hour tells apart. What comes later is counted without its shape.
const MOST_GROUPS: usize = 200;
const HOUR: u64 = 3600;

/// The searches of this process.
#[derive(Clone, Default)]
pub(crate) struct SearchMetrics {
	/// Nothing if they are not measured.
	store: Option<Arc<Store>>,
	comparisons: Comparisons,
	shadow: Option<edd_galaxy_search::governor::Shadow>,
}

struct Store {
	started: u64,
	/// The oldest first.
	hours: Mutex<VecDeque<Hour>>,
	dropped: AtomicU64,
}

#[derive(Clone, Default)]
struct Hour {
	/// Hours since 1970.
	number: u64,
	groups: HashMap<Arc<Key>, Group>,
	/// Samples whose shape was not kept.
	folded: u64,
	/// Requests that were refused because others held every place.
	turned_away: u64,
}

/// What is counted together. Every part has only a few values.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Key {
	origin: Origin,
	kind: SearchKind,
	shape: Shaped,
	strategies: BTreeSet<Strategy>,
	stop: Stop,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Shaped {
	Known(Shape),
	/// The request could not be read.
	Unreadable,
	/// The hour had too many groups already.
	Folded,
}

impl Shaped {
	fn report(&self) -> Value {
		match self {
			Self::Known(shape) => json!(shape),
			Self::Unreadable => "unreadable".into(),
			Self::Folded => "not_kept".into(),
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
	Complete,
	PartialWithRows,
	PartialWithoutRows,
	Failed,
	Abandoned,
	Refused,
}

impl Outcome {
	const ALL: [Self; 6] = [
		Self::Complete,
		Self::PartialWithRows,
		Self::PartialWithoutRows,
		Self::Failed,
		Self::Abandoned,
		Self::Refused,
	];
}

/// Upper bounds of the time buckets in milliseconds. One more has what is above.
const BOUNDS_MS: [u32; 19] = [
	1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 3000, 4000, 5000, 7000, 10_000, 20_000, 30_000,
	60_000,
];

#[derive(Clone, Copy, Default)]
struct Times {
	buckets: [u32; BOUNDS_MS.len() + 1],
	total: Duration,
	longest: Duration,
}

impl Times {
	fn add(&mut self, time: Duration) {
		let bucket = BOUNDS_MS.partition_point(|&most| Duration::from_millis(most.into()) < time);
		self.buckets[bucket] = self.buckets[bucket].saturating_add(1);
		self.total = self.total.saturating_add(time);
		self.longest = self.longest.max(time);
	}

	fn merge(&mut self, other: &Self) {
		add_counts(&mut self.buckets, &other.buckets);
		self.total = self.total.saturating_add(other.total);
		self.longest = self.longest.max(other.longest);
	}

	fn count(&self) -> u64 {
		self.buckets.iter().copied().map(u64::from).sum()
	}

	/// The upper bound of the bucket with this nearest rank.
	fn percentile(&self, percent: u64) -> f64 {
		let rank = (self.count() * percent).div_ceil(100).max(1);
		let mut seen = 0;
		for (count, most) in self.buckets.iter().zip(BOUNDS_MS) {
			seen += u64::from(*count);
			if seen >= rank {
				return f64::from(most).min(milliseconds(self.longest));
			}
		}
		milliseconds(self.longest)
	}

	/// Nothing if nothing was measured, which is not the same as no time at all.
	fn report(&self) -> Value {
		let count = self.count();
		if count == 0 {
			return Value::Null;
		}
		json!({
			"samples": count,
			"mean": round(milliseconds(self.total) / float(count)),
			"p50": round(self.percentile(50)),
			"p90": round(self.percentile(90)),
			"p99": round(self.percentile(99)),
			"max": round(milliseconds(self.longest)),
		})
	}
}

#[derive(Clone, Copy, Default)]
struct Tally {
	total: u64,
	most: u32,
}

impl Tally {
	fn add(&mut self, count: u32) {
		self.total = self.total.saturating_add(count.into());
		self.most = self.most.max(count);
	}

	fn merge(&mut self, other: Self) {
		self.total = self.total.saturating_add(other.total);
		self.most = self.most.max(other.most);
	}

	fn report(self, requests: u64) -> Value {
		if requests == 0 {
			return Value::Null;
		}
		json!({"total": self.total, "mean": round(float(self.total) / float(requests)), "max": self.most})
	}
}

/// How much of the radius an answer covers.
const SHARES: [&str; 6] = [
	"none",
	"under_25_percent",
	"25_to_50_percent",
	"50_to_75_percent",
	"75_to_100_percent",
	"all",
];

fn share_band(share: f64) -> usize {
	match share {
		s if s <= 0.0 => 0,
		s if s < 0.25 => 1,
		s if s < 0.5 => 2,
		s if s < 0.75 => 3,
		s if s < 1.0 => 4,
		_ => 5,
	}
}

#[derive(Clone, Copy, Default)]
struct Group {
	outcomes: [u32; Outcome::ALL.len()],
	latency: Times,
	pool_wait: Times,
	statement_time: Times,
	statements: Tally,
	shells: Tally,
	searches: Tally,
	rows: Tally,
	/// Of the requests with an answer.
	shares: [u32; SHARES.len()],
}

impl Group {
	fn add(&mut self, sample: &Sample) {
		let outcome = &mut self.outcomes[sample.outcome as usize];
		*outcome = outcome.saturating_add(1);
		let work = &sample.work;
		self.latency.add(sample.latency);
		if let Some(wait) = work.pool_wait {
			self.pool_wait.add(wait);
		}
		if work.statements > 0 {
			self.statement_time.add(work.statement_time);
		}
		self.statements.add(work.statements);
		self.shells.add(work.shells);
		self.searches.add(work.searches);
		// An answer that nobody got does not count.
		if let Some(answer) = work.answer
			&& !matches!(sample.outcome, Outcome::Failed | Outcome::Abandoned)
		{
			self.rows
				.add(u32::try_from(answer.rows).unwrap_or(u32::MAX));
			let band = &mut self.shares[share_band(answer.radius_share)];
			*band = band.saturating_add(1);
		}
	}

	fn merge(&mut self, other: &Self) {
		add_counts(&mut self.outcomes, &other.outcomes);
		self.latency.merge(&other.latency);
		self.pool_wait.merge(&other.pool_wait);
		self.statement_time.merge(&other.statement_time);
		self.statements.merge(other.statements);
		self.shells.merge(other.shells);
		self.searches.merge(other.searches);
		self.rows.merge(other.rows);
		add_counts(&mut self.shares, &other.shares);
	}

	fn requests(&self) -> u64 {
		self.outcomes.iter().copied().map(u64::from).sum()
	}

	fn of(&self, outcome: Outcome) -> u64 {
		self.outcomes[outcome as usize].into()
	}

	fn answered(&self) -> u64 {
		self.shares.iter().copied().map(u64::from).sum()
	}

	fn outcomes(&self) -> Value {
		let mut outcomes = serde_json::Map::new();
		for outcome in Outcome::ALL {
			outcomes.insert(name(outcome), self.of(outcome).into());
		}
		outcomes.into()
	}

	fn shares(&self) -> Value {
		let shares = SHARES.iter().zip(self.shares);
		shares
			.map(|(name, count)| ((*name).to_owned(), Value::from(count)))
			.collect::<serde_json::Map<_, _>>()
			.into()
	}

	/// What the requests cost.
	fn cost(&self) -> Value {
		let requests = self.requests();
		json!({
			"latency_ms": self.latency.report(),
			"pool_wait_ms": self.pool_wait.report(),
			"statement_time_ms": self.statement_time.report(),
			"statements": self.statements.report(requests),
			"shells": self.shells.report(requests),
			"searches": self.searches.report(requests),
			"rows": self.rows.report(self.answered()),
		})
	}
}

fn add_counts(to: &mut [u32], from: &[u32]) {
	for (to, from) in to.iter_mut().zip(from) {
		*to = to.saturating_add(*from);
	}
}

/// What one request came to.
struct Sample {
	outcome: Outcome,
	latency: Duration,
	work: Work,
}

/// A request that is being answered. When it is dropped, it is counted, once.
pub(crate) struct Request {
	store: Arc<Store>,
	meter: Meter,
	origin: Origin,
	kind: SearchKind,
	shape: Option<Shape>,
	start: Instant,
	status: Option<StatusCode>,
}

impl Request {
	pub(crate) fn meter(&self) -> Meter {
		self.meter.clone()
	}

	/// Ends the request with an answer. One without an answer was abandoned.
	pub(crate) fn finish(self, response: &mut Response) {
		self.end(response.status());
		response.extensions_mut().insert(Counted);
	}

	fn end(mut self, status: StatusCode) {
		self.status = Some(status);
	}
}

/// In a response whose request was counted here.
#[derive(Clone)]
struct Counted;

impl Drop for Request {
	fn drop(&mut self) {
		let latency = self.start.elapsed();
		let work = self.meter.work();
		let (outcome, stop) = judge(self.status, &work);
		let key = Key {
			origin: self.origin,
			kind: self.kind,
			shape: self.shape.take().map_or(Shaped::Unreadable, Shaped::Known),
			strategies: work.strategies.clone(),
			stop,
		};
		let sample = Sample {
			outcome,
			latency,
			work,
		};
		self.store.add(crate::now(), key, &sample);
	}
}

fn judge(status: Option<StatusCode>, work: &Work) -> (Outcome, Stop) {
	let Some(status) = status else {
		return (Outcome::Abandoned, Stop::Abandoned);
	};
	if status.is_success() {
		let outcome = match work.answer {
			_ if work.is_complete() => Outcome::Complete,
			Some(answer) if answer.rows > 0 => Outcome::PartialWithRows,
			_ => Outcome::PartialWithoutRows,
		};
		return (outcome, work.stop().unwrap_or(Stop::UnexpectedError));
	}
	if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
		return (Outcome::Refused, Stop::Refused);
	}
	(Outcome::Failed, work.failure().unwrap_or(Stop::Unavailable))
}

impl SearchMetrics {
	pub(crate) fn new() -> Self {
		let store = Store {
			started: crate::now(),
			hours: Mutex::default(),
			dropped: AtomicU64::new(0),
		};
		Self {
			store: Some(Arc::new(store)),
			comparisons: Comparisons::default(),
			shadow: None,
		}
	}

	/// Explicit opt-in for an isolated shadow policy fixture; ordinary server
	/// configuration has no shadow limits or enforcement.
	#[cfg(test)]
	pub(crate) fn with_shadow(self, shadow: edd_galaxy_search::governor::Shadow) -> Self {
		Self {
			shadow: Some(shadow),
			..self
		}
	}

	pub(crate) fn systems_observer(
		&self,
		account: uuid::Uuid,
		eligible: impl FnOnce() -> bool,
	) -> Option<edd_galaxy_search::governor::Workload> {
		self.shadow.as_ref().filter(|_| eligible()).map(|shadow| {
			shadow.systems(edd_galaxy_search::governor::Account::verified(
				*account.as_bytes(),
			))
		})
	}

	/// The same metrics, with some of the incomplete searches compared.
	pub(crate) fn with_comparisons(self, comparisons: Comparisons) -> Self {
		Self {
			comparisons,
			..self
		}
	}

	/// Has a request that somebody just got an answer to compared, if it should be.
	pub(crate) fn sample(&self, request: &Request, body: &Bytes, status: StatusCode) {
		self.comparisons.sample(request, body, status);
	}

	/// Counts nothing if that is disabled.
	pub(crate) fn unless(disabled: bool) -> Self {
		if disabled {
			Self::default()
		} else {
			Self::new()
		}
	}

	/// Begins to measure a request, unless that is disabled.
	pub(crate) fn start(&self, origin: Origin, kind: SearchKind, body: &[u8]) -> Option<Request> {
		let store = Arc::clone(self.store.as_ref()?);
		let start = Instant::now();
		Some(Request {
			store,
			meter: match origin {
				Origin::Foreground
					if !self.comparisons.draw() || !measure::can_compare(kind, body) =>
				{
					Meter::default()
				}
				_ => Meter::with_outline(),
			},
			origin,
			kind,
			shape: Shape::read(kind, body),
			start,
			status: None,
		})
	}

	/// Counts the requests for these routes that never reach the search, because
	/// others hold every place.
	pub(crate) fn watch<S: Clone + Send + Sync + 'static>(&self, router: Router<S>) -> Router<S> {
		let Some(store) = self.store.clone() else {
			return router;
		};
		router.layer(middleware::map_response(move |response: Response| {
			if response.status() == StatusCode::TOO_MANY_REQUESTS
				&& response.extensions().get::<Counted>().is_none()
			{
				store.change(crate::now(), |hour| {
					hour.turned_away = hour.turned_away.saturating_add(1);
				});
			}
			std::future::ready(response)
		}))
	}

	/// The last `hours` clock hours, with the `limit` most frequent groups.
	pub(crate) fn report(&self, hours: u64, limit: usize) -> Value {
		let Some(store) = &self.store else {
			return json!({"status": "disabled"});
		};
		let mut report = store.report(crate::now(), hours, limit);
		report["comparisons"] = self.comparisons.report(limit);
		report
	}
}

impl Store {
	fn add(&self, now: u64, mut key: Key, sample: &Sample) {
		self.change(now, |hour| {
			if hour.groups.len() >= MOST_GROUPS && !hour.groups.contains_key(&key) {
				hour.folded = hour.folded.saturating_add(1);
				// What is left has so few values that these groups are bounded too.
				key.shape = Shaped::Folded;
				key.strategies.clear();
			}
			hour.groups.entry(Arc::new(key)).or_default().add(sample);
		});
	}

	/// Changes the current hour, unless somebody else is at it.
	fn change(&self, now: u64, change: impl FnOnce(&mut Hour)) {
		let mut hours = match self.hours.try_lock() {
			Ok(hours) => hours,
			Err(TryLockError::WouldBlock | TryLockError::Poisoned(_)) => {
				self.dropped.fetch_add(1, Ordering::Relaxed);
				return;
			}
		};
		let number = now / HOUR;
		// A clock that went back adds to the newest hour.
		if hours.back().is_none_or(|last| last.number < number) {
			hours.push_back(Hour {
				number,
				..Hour::default()
			});
			while hours
				.front()
				.is_some_and(|first| first.number + MOST_HOURS <= number)
			{
				hours.pop_front();
			}
		}
		if let Some(hour) = hours.back_mut() {
			change(hour);
		}
	}

	fn report(&self, now: u64, hours: u64, limit: usize) -> Value {
		let first = (now / HOUR + 1).saturating_sub(hours.clamp(1, MOST_HOURS));
		// Only a copy is made meanwhile, so few samples are dropped for it.
		let Ok(kept) = self.hours.lock().map(|hours| hours.clone()) else {
			return json!({"status": "unavailable"});
		};
		let kept: Vec<Hour> = kept
			.into_iter()
			.filter(|hour| hour.number >= first)
			.collect();
		let sum = |count: fn(&Hour) -> u64| kept.iter().map(count).sum::<u64>();
		let samples = json!({
			"dropped_since_start": self.dropped.load(Ordering::Relaxed),
			"turned_away": sum(|hour| hour.turned_away),
			"without_shape": sum(|hour| hour.folded),
		});
		let mut groups: BTreeMap<Arc<Key>, Group> = BTreeMap::new();
		for (key, group) in kept.into_iter().flat_map(|hour| hour.groups) {
			groups.entry(key).or_default().merge(&group);
		}
		let of = |origin| {
			let groups: Vec<_> = groups
				.iter()
				.filter(|(key, _)| key.origin == origin)
				.map(|(key, group)| (&**key, group))
				.collect();
			section(&groups, limit)
		};
		json!({
			"status": "available",
			"sampled_at_unix": now,
			"window": {
				"from_unix": self.started.max(first * HOUR),
				"until_unix": now,
				"hours": hours,
				"process_started_unix": self.started,
				"kept_hours": MOST_HOURS,
				"groups_per_hour": MOST_GROUPS,
			},
			"samples": samples,
			"estimates": {
				"percentiles": "upper bounds of time buckets, at most the longest time",
				"statement_time_ms": "seen from the API, with the network and reading rows",
				"pool_wait_ms": "with opening and checking a new connection",
			},
			"not_measured": ["server_execution_time", "rows_and_blocks_read", "query_plans", "matches_beyond_the_limit"],
			"foreground": of(Origin::Foreground),
			"background": of(Origin::Background),
		})
	}
}

/// The requests of one origin.
fn section(groups: &[(&Key, &Group)], limit: usize) -> Value {
	let mut kinds: BTreeMap<SearchKind, Vec<(&Key, &Group)>> = BTreeMap::new();
	for (key, group) in groups {
		kinds.entry(key.kind).or_default().push((key, group));
	}
	let kinds: Vec<_> = kinds
		.into_iter()
		.map(|(kind, groups)| {
			let mut summary = summary(&groups);
			summary["kind"] = json!(kind);
			summary
		})
		.collect();
	let mut listed = groups.to_vec();
	listed.sort_by(|(a, x), (b, y)| y.requests().cmp(&x.requests()).then_with(|| a.cmp(b)));
	listed.truncate(limit);
	json!({
		"totals": summary(groups),
		"kinds": kinds,
		"groups_omitted": groups.len() - listed.len(),
		"groups": listed.into_iter().map(|(key, group)| describe(key, group)).collect::<Vec<_>>(),
	})
}

/// Refused requests never search, so they count neither for the completion rate nor
/// for the costs.
fn summary(groups: &[(&Key, &Group)]) -> Value {
	let (mut all, mut tried, mut complete, mut partial) = (
		Group::default(),
		Group::default(),
		Group::default(),
		Group::default(),
	);
	let mut stops: BTreeMap<Stop, u64> = BTreeMap::new();
	for (key, group) in groups {
		all.merge(group);
		*stops.entry(key.stop).or_default() += group.requests();
		if key.stop == Stop::Refused {
			continue;
		}
		tried.merge(group);
		if group.of(Outcome::Complete) > 0 {
			complete.merge(group);
		} else if group.answered() > 0 {
			partial.merge(group);
		}
	}
	let (completed, denominator) = (tried.of(Outcome::Complete), tried.requests());
	let rate = (denominator > 0).then(|| round(float(completed) / float(denominator)));
	let stops: serde_json::Map<_, _> = stops
		.into_iter()
		.map(|(stop, count)| (name(stop), count.into()))
		.collect();
	json!({
		"requests": all.requests(),
		"completion": {"complete": completed, "denominator": denominator, "rate": rate},
		"outcomes": all.outcomes(),
		"stops": stops,
		"cost": tried.cost(),
		"complete_latency_ms": complete.latency.report(),
		"searched_radius_share": {"complete": complete.shares(), "partial": partial.shares()},
	})
}

fn describe(key: &Key, group: &Group) -> Value {
	json!({
		"kind": key.kind,
		"shape": key.shape.report(),
		"strategies": key.strategies,
		"stop": key.stop,
		"requests": group.requests(),
		"outcomes": group.outcomes(),
		"cost": group.cost(),
		"searched_radius_share": group.shares(),
	})
}

/// A unit variant as it is in JSON.
fn name(value: impl Serialize) -> String {
	match json!(value) {
		Value::String(name) => name,
		other => other.to_string(),
	}
}

fn milliseconds(time: Duration) -> f64 {
	time.as_secs_f64() * 1000.0
}

fn round(value: f64) -> f64 {
	(value * 1000.0).round() / 1000.0
}

#[expect(
	clippy::cast_precision_loss,
	reason = "counts of a day are far below 2^52"
)]
fn float(count: u64) -> f64 {
	count as f64
}

#[cfg(test)]
mod tests;
