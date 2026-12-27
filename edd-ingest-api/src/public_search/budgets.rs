//! How much people without an account may ask for, each of them and all together.
//!
//! Two things are counted. Every request takes one from the *requests*, before anything
//! else is done for it, so that refusals, lists and retries can't be repeated for free.
//! A search also takes its measured time from the *work*, before it runs. The caller
//! states neither.
//!
//! Every budget is a minute's worth and refills steadily. Whatever a person splits, the
//! searches of any `t` minutes cost at most `t + 1` minutes' worth, and what the last
//! ones took beyond their measurements.
use super::callers::Caller;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	collections::{HashMap, hash_map::Entry},
	sync::{Arc, Mutex, MutexGuard, PoisonError},
	time::Duration,
};
use tokio::time::Instant;

const MINUTE: Duration = Duration::from_secs(60);
/// Requests of one caller at once. A second one can still be refused with an answer
/// while a search runs.
const MOST_AT_ONCE: u8 = 2;
/// Callers that are told apart. More of them share one budget.
const MOST_CALLERS: usize = 4096;
/// How often a full table is searched for callers to forget.
const SWEEP: Duration = Duration::from_secs(1);
/// When to come back if every place was taken. Searches are proven to be quick.
const BUSY: Duration = Duration::from_secs(2);

/// The `[edd-ingest-api.public_search.limits]` table.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
#[expect(
	clippy::struct_field_names,
	reason = "the settings say what time the limits are for"
)]
pub(super) struct Limits {
	/// Every request counts, refused ones too.
	caller_requests_per_minute: u32,
	all_requests_per_minute: u32,
	/// Milliseconds of searching.
	caller_search_ms_per_minute: u32,
	all_search_ms_per_minute: u32,
}

impl Default for Limits {
	fn default() -> Self {
		Self {
			caller_requests_per_minute: 30,
			all_requests_per_minute: 300,
			caller_search_ms_per_minute: 3_000,
			// A fifth of the time of one of the two connections.
			all_search_ms_per_minute: 12_000,
		}
	}
}

impl Limits {
	pub(super) fn validate(self) -> Result<()> {
		ensure!(
			(1..=self.all_requests_per_minute).contains(&self.caller_requests_per_minute)
				&& self.all_requests_per_minute <= 60_000,
			"public_search.limits: requests per minute must be 1 to 60000, and those of one caller at most those of all"
		);
		ensure!(
			(1..=self.all_search_ms_per_minute).contains(&self.caller_search_ms_per_minute)
				&& self.all_search_ms_per_minute <= 60_000,
			"public_search.limits: search_ms per minute must be 1 to 60000, and that of one caller at most that of all"
		);
		Ok(())
	}

	/// Whether one caller could ever run a search that costs this much.
	pub(super) fn allow(self, cost: Duration) -> bool {
		cost <= Duration::from_millis(self.caller_search_ms_per_minute.into())
	}
}

/// How much of a minute's worth something takes.
fn share(amount: u32, per_minute: u32) -> Duration {
	MINUTE * amount / per_minute
}

fn share_of_time(cost: Duration, ms_per_minute: u32) -> Duration {
	cost * 60_000 / ms_per_minute
}

/// A budget of one minute's worth, as the moment when it will be full again.
#[derive(Clone, Copy)]
struct Budget(Instant);

impl Budget {
	/// How long until this share is there.
	fn wait(self, share: Duration, now: Instant) -> Duration {
		let used = self.0.saturating_duration_since(now);
		(used + share).saturating_sub(MINUTE)
	}

	/// This may take more than there is, which later requests wait for.
	fn take(&mut self, share: Duration, now: Instant) {
		self.0 = self.0.max(now) + share;
	}

	fn is_full(self, now: Instant) -> bool {
		self.0 <= now
	}
}

struct Used {
	requests: Budget,
	work: Budget,
	/// Requests that have not ended.
	open: u8,
}

impl Used {
	fn new(now: Instant) -> Self {
		Self {
			requests: Budget(now),
			work: Budget(now),
			open: 0,
		}
	}

	/// Whether forgetting it changes nothing.
	fn is_new(&self, now: Instant) -> bool {
		self.open == 0 && self.requests.is_full(now) && self.work.is_full(now)
	}
}

/// Why a request that may be fine otherwise has to wait. No search ran for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wait {
	/// This caller sent too many requests.
	CallerRequests(Duration),
	/// Everybody together did.
	AllRequests(Duration),
	/// This caller searched too much for this search.
	CallerWork(Duration),
	/// Everybody together did.
	AllWork(Duration),
	/// This caller has too many requests open.
	CallerBusy,
	/// Others have every place.
	AllBusy,
}

impl Wait {
	pub(super) fn time(self) -> Duration {
		match self {
			Self::CallerRequests(time)
			| Self::AllRequests(time)
			| Self::CallerWork(time)
			| Self::AllWork(time) => time,
			Self::CallerBusy | Self::AllBusy => BUSY,
		}
	}

	pub(super) fn is_busy(self) -> bool {
		matches!(self, Self::CallerBusy | Self::AllBusy)
	}

	/// Whether waiting is about this caller alone.
	pub(super) fn is_own(self) -> bool {
		matches!(
			self,
			Self::CallerRequests(_) | Self::CallerWork(_) | Self::CallerBusy
		)
	}
}

/// What happened since the start. Only numbers, never who or what.
#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Counts {
	/// All of them, also those that the other counts have.
	requests: u64,
	lists: u64,
	/// Refused by the policy, whoever asks and whenever.
	refused: u64,
	limited: Limited,
	searches: u64,
	/// Searches that nobody waited for in the end. They count as others do.
	abandoned: u64,
	/// What the searches took from the budgets before they ran.
	measured_ms: u64,
	/// What they took later, because they needed longer than measured.
	beyond_measured_ms: u64,
	/// Callers who shared one budget, because too many were known already.
	not_told_apart: u64,
	/// Requests with a forwarded address from a proxy that isn't trusted.
	untrusted_forwards: u64,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Limited {
	caller_requests: u64,
	all_requests: u64,
	caller_search_ms: u64,
	all_search_ms: u64,
	caller_busy: u64,
	all_busy: u64,
}

struct State {
	all: Used,
	callers: HashMap<Caller, Used>,
	swept: Instant,
	counts: Counts,
}

impl State {
	/// Forgets who has used nothing lately.
	fn sweep(&mut self, now: Instant) {
		self.callers.retain(|_, used| !used.is_new(now));
		self.swept = now;
	}

	/// The caller, or the one that the rest share.
	fn told_apart(&mut self, caller: Caller, now: Instant) -> Caller {
		if self.callers.contains_key(&caller) || self.callers.len() < MOST_CALLERS {
			return caller;
		}
		if now.saturating_duration_since(self.swept) >= SWEEP {
			self.sweep(now);
			if self.callers.len() < MOST_CALLERS {
				return caller;
			}
		}
		self.counts.not_told_apart += 1;
		Caller::UNKNOWN
	}

	fn count(&mut self, wait: Wait) {
		let limited = &mut self.counts.limited;
		*match wait {
			Wait::CallerRequests(_) => &mut limited.caller_requests,
			Wait::AllRequests(_) => &mut limited.all_requests,
			Wait::CallerWork(_) => &mut limited.caller_search_ms,
			Wait::AllWork(_) => &mut limited.all_search_ms,
			Wait::CallerBusy => &mut limited.caller_busy,
			Wait::AllBusy => &mut limited.all_busy,
		} += 1;
	}
}

/// The budgets of everybody. They are only in memory, and hold no address.
#[derive(Clone)]
pub(super) struct Budgets {
	limits: Limits,
	state: Arc<Mutex<State>>,
}

impl Budgets {
	pub(super) fn new(limits: Limits) -> Self {
		let now = Instant::now();
		Self {
			limits,
			state: Arc::new(Mutex::new(State {
				all: Used::new(now),
				callers: HashMap::new(),
				swept: now,
				counts: Counts::default(),
			})),
		}
	}

	fn state(&self) -> MutexGuard<'_, State> {
		self.state.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Takes one request from the budgets, before anything is done for it. Whoever is
	/// over their own limit takes nothing from the others.
	pub(super) fn enter(&self, caller: Caller) -> Result<Visit, Wait> {
		let now = Instant::now();
		let own = share(1, self.limits.caller_requests_per_minute);
		let of_all = share(1, self.limits.all_requests_per_minute);
		let mut state = self.state();
		state.counts.requests += 1;
		let caller = state.told_apart(caller, now);
		let State { all, callers, .. } = &mut *state;
		// Before a new caller is remembered, so that a flood of addresses that is refused
		// here doesn't fill the table.
		let wait_for_all = all.requests.wait(of_all, now);
		let refused = match callers.entry(caller) {
			Entry::Occupied(mut known) => {
				let used = known.get_mut();
				let wait = used.requests.wait(own, now);
				if !wait.is_zero() {
					Some(Wait::CallerRequests(wait))
				} else if used.open >= MOST_AT_ONCE {
					// Knocking again and again counts too.
					used.requests.take(own, now);
					Some(Wait::CallerBusy)
				} else if !wait_for_all.is_zero() {
					Some(Wait::AllRequests(wait_for_all))
				} else {
					used.requests.take(own, now);
					used.open += 1;
					None
				}
			}
			Entry::Vacant(_) if !wait_for_all.is_zero() => Some(Wait::AllRequests(wait_for_all)),
			Entry::Vacant(new) => {
				let used = new.insert(Used::new(now));
				used.requests.take(own, now);
				used.open += 1;
				None
			}
		};
		if let Some(wait) = refused {
			state.count(wait);
			return Err(wait);
		}
		state.all.requests.take(of_all, now);
		Ok(Visit {
			budgets: self.clone(),
			caller,
		})
	}

	pub(super) fn sweep(&self) {
		self.state().sweep(Instant::now());
	}

	pub(super) fn count_list(&self) {
		self.state().counts.lists += 1;
	}

	pub(super) fn count_refusal(&self) {
		self.state().counts.refused += 1;
	}

	pub(super) fn count_abandoned(&self) {
		self.state().counts.abandoned += 1;
	}

	pub(super) fn count_untrusted_forward(&self) {
		self.state().counts.untrusted_forwards += 1;
	}

	/// Counts a request that found every shared place taken.
	pub(super) fn busy(&self) -> Wait {
		self.state().count(Wait::AllBusy);
		Wait::AllBusy
	}

	/// For the operator.
	pub(super) fn report(&self) -> Value {
		let now = Instant::now();
		let state = self.state();
		let callers = || state.callers.values();
		json!({
			"limits": self.limits,
			"since_start": state.counts,
			"now": {
				"callers": callers().filter(|used| !used.is_new(now)).count(),
				"open_requests": callers().map(|used| u64::from(used.open)).sum::<u64>(),
				"all_requests_left": left(state.all.requests, self.limits.all_requests_per_minute, now),
				"all_search_ms_left": left(state.all.work, self.limits.all_search_ms_per_minute, now),
			},
		})
	}
}

/// What is left of a budget, rounded down.
fn left(budget: Budget, per_minute: u32, now: Instant) -> u128 {
	let used = budget.0.saturating_duration_since(now);
	MINUTE.saturating_sub(used).as_millis() * u128::from(per_minute) / MINUTE.as_millis()
}

/// A request that was let in. Its caller has one place less until this is dropped, so a
/// search takes it along when its caller has left.
pub(super) struct Visit {
	budgets: Budgets,
	caller: Caller,
}

impl Visit {
	/// The waits for the caller's own budget and that of all.
	fn waits(&self, state: &State, cost: Duration, now: Instant) -> [Duration; 2] {
		let limits = self.budgets.limits;
		let own = state.callers.get(&self.caller).map_or(MINUTE, |used| {
			let share = share_of_time(cost, limits.caller_search_ms_per_minute);
			used.work.wait(share, now)
		});
		let share = share_of_time(cost, limits.all_search_ms_per_minute);
		[own, state.all.work.wait(share, now)]
	}

	/// Whether a search that costs this much could start now.
	pub(super) fn affords(&self, cost: Duration) -> bool {
		let waits = self.waits(&self.budgets.state(), cost, Instant::now());
		waits == [Duration::ZERO; 2]
	}

	/// Takes the measured cost of a search that is about to run. It is never given back:
	/// not when the caller leaves, because the search goes on, and not when it fails.
	pub(super) fn spend(&self, cost: Duration) -> Result<(), Wait> {
		let now = Instant::now();
		let mut state = self.budgets.state();
		let wait = match self.waits(&state, cost, now) {
			[Duration::ZERO, Duration::ZERO] => {
				self.take(&mut state, cost, now);
				state.counts.searches += 1;
				state.counts.measured_ms += milliseconds(cost);
				return Ok(());
			}
			// If both have to wait, the longer one says when to come back.
			[own, all] if own >= all => Wait::CallerWork(own),
			[_, all] => Wait::AllWork(all),
		};
		state.count(wait);
		Err(wait)
	}

	/// Takes what a search needed beyond its cost. A budget can owe that.
	pub(super) fn settle(&self, cost: Duration, took: Duration) {
		let beyond = took.saturating_sub(cost);
		if !beyond.is_zero() {
			let mut state = self.budgets.state();
			self.take(&mut state, beyond, Instant::now());
			state.counts.beyond_measured_ms += milliseconds(beyond);
		}
	}

	fn take(&self, state: &mut State, cost: Duration, now: Instant) {
		let limits = self.budgets.limits;
		if let Some(used) = state.callers.get_mut(&self.caller) {
			let share = share_of_time(cost, limits.caller_search_ms_per_minute);
			used.work.take(share, now);
		}
		let share = share_of_time(cost, limits.all_search_ms_per_minute);
		state.all.work.take(share, now);
	}
}

impl Drop for Visit {
	fn drop(&mut self) {
		if let Some(used) = self.budgets.state().callers.get_mut(&self.caller) {
			used.open = used.open.saturating_sub(1);
		}
	}
}

fn milliseconds(time: Duration) -> u64 {
	u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
