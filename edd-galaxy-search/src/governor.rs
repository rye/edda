//! An experiment, not in use: a budget of database time for each account.
//!
//! It is only for searches with [`find_systems`](crate::find_systems). Such a search reads
//! the map in shells around its center, one after the other. For each shell, a [`Shadow`]
//! records whether a budget would have allowed it. It never delays or refuses anything,
//! and the search answers the same with and without it.
//!
//! Costs are in milliseconds. Before a shell, its cost is estimated from the number of map
//! cells and taken from two budgets, that of the account and one for all accounts. After
//! it, the estimate is replaced by the time that the shell took. Each budget fills up
//! again with time, up to its capacity. It can fall below zero.
//!
//! To try it, make a [`Shadow`] with [`Limits`], and pass the [`Workload`] of
//! [`Shadow::systems`] to
//! [`Execution::with_systems_observer`](crate::Execution::with_systems_observer). Then
//! read [`Shadow::report`]. Only tests do so.
//
// It must not delay a shell here, because the search holds a database connection.

use std::{
	collections::{HashMap, VecDeque},
	fmt,
	sync::{Arc, Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant},
};

/// An account whose searches are recorded. Neither a [`Report`] nor debug output shows it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Account([u8; 16]);

impl Account {
	/// Makes one from the ID of an account. The caller has checked before that the request
	/// is from that account.
	#[must_use]
	pub const fn verified(id: [u8; 16]) -> Self {
		Self(id)
	}
}

impl fmt::Debug for Account {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("Account(<redacted>)")
	}
}

/// The budgets and limits that a [`Shadow`] assumes.
///
/// Every number must be above 0, and no limit for all accounts may be below the one for a
/// single account. There are no recommended values.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
	/// The most that the budget of one account can hold, in milliseconds.
	pub account_capacity_ms: u32,
	/// The most that the budget for all accounts can hold, in milliseconds.
	pub global_capacity_ms: u32,
	/// How many milliseconds the budget of one account gets back each second.
	pub account_refill_ms_per_second: u32,
	/// How many milliseconds the budget for all accounts gets back each second.
	pub global_refill_ms_per_second: u32,
	/// The estimated cost of one map cell in milliseconds.
	pub cost_per_cell_ms: u32,
	/// How many shells of one account may be read at once.
	pub account_concurrency: u32,
	/// How many shells of all accounts may be read at once.
	pub global_concurrency: u32,
	/// How many accounts get a budget of their own, 1 to 4096. Others share one, see
	/// [`Decision::TrackingFull`].
	pub accounts: usize,
	/// How many receipts [`Report::recent`] keeps, 1 to 4096.
	pub receipts: usize,
	/// If a request waited at least so long for its database connection, the database
	/// counts as too busy, see [`Decision::Pressure`].
	pub pressure_after_pool_wait: Duration,
}

/// What the budgets would have decided just before a shell was read.
///
/// The shell is read in any case. If several reasons apply, the first counts in this
/// order: `Deadline`, `TrackingFull`, `Pressure`, `AccountBusy`, `AccountBudget`,
/// `GlobalBusy`, `GlobalBudget`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
	/// The shell would have been allowed.
	Eligible,
	/// The budget of the account has less than the estimate.
	AccountBudget,
	/// The budget for all accounts has less than the estimate.
	GlobalBudget,
	/// As many shells of the account as allowed are being read.
	AccountBusy,
	/// As many shells of all accounts as allowed are being read.
	GlobalBusy,
	/// The request waited too long for its database connection. It waits only once, so
	/// this is then the same for all its shells.
	Pressure,
	/// The estimate is more than the time that the search has left.
	Deadline,
	/// [`Limits::accounts`] others have a budget already. This account shares one budget
	/// with all others that came too late.
	TrackingFull,
}

/// How the reading of a shell ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
	/// The whole shell was read.
	Complete,
	/// The time was up before the whole shell was read.
	Partial,
	/// The database failed.
	Error,
	/// The caller dropped the search. The database may still have worked on the shell for
	/// a while.
	Abandoned,
}

/// What kind of search a receipt is about. There is only one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
	/// A search for systems that somebody with an account waits for.
	AuthenticatedSystems,
}

/// What was recorded about one shell. It says nothing about the account or the request.
#[derive(Clone, Debug)]
pub struct Receipt {
	/// What kind of search it was.
	pub class: Class,
	/// The number of the search, counted from 1 by each [`Shadow`].
	pub execution: u64,
	/// The number of the shell within that search, from 1.
	pub operation: u64,
	/// What the budgets would have decided.
	pub decision: Decision,
	/// The estimated cost, which was taken from the budgets before the shell was read.
	pub estimated_ms: u64,
	/// The time until the shell was read, as the caller saw it, at least 1. It includes
	/// the network and the start and end of the transaction.
	pub measured_ms: u64,
	/// What the budgets paid in the end.
	///
	/// It is the measured time. The database can go on with an abandoned shell until its
	/// time limit, so for one of these it is at least the time that the search had left
	/// when the shell began.
	pub charged_ms: u64,
	/// The number of map cells in the shell.
	pub cells: usize,
	/// Always 1, because one statement reads a shell.
	pub statements: u32,
	/// How the reading ended.
	pub outcome: Outcome,
	/// How long the request had waited for a database connection until then. `None` if
	/// that was not measured, see [`pool_wait`](crate::measure::pool_wait). The budgets do
	/// not pay for it.
	pub pool_wait: Option<Duration>,
	/// Always zero, because nothing is delayed.
	pub admission_wait: Duration,
}

/// What a [`Shadow`] has recorded so far. The sums are about all shells that ended.
#[derive(Clone, Debug, Default)]
pub struct Report {
	/// How many shells ended.
	pub operations: u64,
	/// The sum of [`Receipt::statements`].
	pub statements: u64,
	/// The sum of [`Receipt::estimated_ms`].
	pub estimated_ms: u64,
	/// The sum of [`Receipt::measured_ms`].
	pub measured_ms: u64,
	/// The sum of [`Receipt::charged_ms`].
	pub charged_ms: u64,
	/// How many shells the caller abandoned.
	pub abandoned: u64,
	/// How many shells were not [`Decision::Eligible`]. They were read all the same.
	pub refused_by_shadow: u64,
	/// How many shells are being read now.
	pub active: u32,
	/// How many accounts have a budget of their own now. One whose budget is full again is
	/// forgotten when the next shell begins.
	pub tracked_accounts: usize,
	/// The newest receipts, the oldest of them first, at most [`Limits::receipts`].
	pub recent: VecDeque<Receipt>,
}

/// The budgets of all accounts, and what was recorded.
///
/// A clone shares them with the original. They are only in the memory of this process.
#[derive(Clone)]
pub struct Shadow(Arc<Inner>);

impl fmt::Debug for Shadow {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("Shadow").finish_non_exhaustive()
	}
}

struct Inner {
	limits: Limits,
	start: Instant,
	state: Mutex<State>,
}

struct State {
	accounts: HashMap<Account, Budget>,
	overflow: Budget,
	global: Budget,
	next_execution: u64,
	report: Report,
}

// A milli-cost unit balance retains sub-millisecond replenishment and may
// become negative: operation cost beyond its estimate is debt, not free work.
struct Budget {
	balance: i128,
	active: u32,
	at_ms: u64,
}

impl Budget {
	fn new(capacity: u32) -> Self {
		Self {
			balance: i128::from(capacity) * 1000,
			active: 0,
			at_ms: 0,
		}
	}

	fn refill(&mut self, now: u64, capacity: u32, rate: u32) {
		let replenished = i128::from(now.saturating_sub(self.at_ms)) * i128::from(rate);
		self.balance = self
			.balance
			.saturating_add(replenished)
			.min(i128::from(capacity) * 1000);
		self.at_ms = now.max(self.at_ms);
	}

	fn fits(&self, estimated: u64) -> bool {
		self.balance >= i128::from(estimated) * 1000
	}

	fn reserve(&mut self, estimated: u64) {
		self.balance = self.balance.saturating_sub(i128::from(estimated) * 1000);
		self.active = self.active.saturating_add(1);
	}

	fn settle(&mut self, estimated: u64, measured: u64, capacity: u32) {
		self.balance = self
			.balance
			.saturating_add((i128::from(estimated) - i128::from(measured)) * 1000)
			.min(i128::from(capacity) * 1000);
		self.active = self.active.saturating_sub(1);
	}
}

fn milliseconds(duration: Duration) -> u64 {
	u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

impl Shadow {
	/// Starts to record, with full budgets.
	///
	/// # Errors
	/// Returns an error if the limits break a rule of [`Limits`].
	pub fn new(limits: Limits) -> anyhow::Result<Self> {
		anyhow::ensure!(
			limits.account_capacity_ms > 0
				&& limits.global_capacity_ms >= limits.account_capacity_ms
				&& limits.account_refill_ms_per_second > 0
				&& limits.global_refill_ms_per_second >= limits.account_refill_ms_per_second
				&& limits.cost_per_cell_ms > 0
				&& limits.account_concurrency > 0
				&& limits.global_concurrency >= limits.account_concurrency
				&& (1..=4096).contains(&limits.accounts)
				&& (1..=4096).contains(&limits.receipts)
				&& !limits.pressure_after_pool_wait.is_zero(),
			"invalid shadow policy limits"
		);
		Ok(Self(Arc::new(Inner {
			limits,
			start: Instant::now(),
			state: Mutex::new(State {
				accounts: HashMap::new(),
				overflow: Budget::new(limits.account_capacity_ms),
				global: Budget::new(limits.global_capacity_ms),
				next_execution: 0,
				report: Report::default(),
			}),
		})))
	}

	fn state(&self) -> MutexGuard<'_, State> {
		self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// What was recorded so far.
	#[must_use]
	pub fn report(&self) -> Report {
		let state = self.state();
		let mut report = state.report.clone();
		report.tracked_accounts = state.accounts.len();
		report
	}

	/// Starts to record one search for systems of an account. It costs nothing before the
	/// first shell.
	#[must_use]
	pub fn systems(&self, account: Account) -> Workload {
		let execution = {
			let mut state = self.state();
			state.next_execution = state.next_execution.saturating_add(1);
			state.next_execution
		};
		Workload {
			shadow: self.clone(),
			account,
			execution,
			operation: 0,
		}
	}

	fn now(&self) -> u64 {
		milliseconds(self.0.start.elapsed())
	}

	fn start_operation(
		&self,
		account: Account,
		estimated: u64,
		left: Duration,
		pool_wait: Option<Duration>,
		now: u64,
	) -> (Option<Account>, Decision) {
		let limits = self.0.limits;
		let mut state = self.state();
		// Account entries with no debt or in-flight operation can safely be
		// forgotten. An active receipt pins its key until settlement.
		state.accounts.retain(|_, budget| {
			budget.refill(
				now,
				limits.account_capacity_ms,
				limits.account_refill_ms_per_second,
			);
			budget.active > 0 || !budget.fits(u64::from(limits.account_capacity_ms))
		});
		state.global.refill(
			now,
			limits.global_capacity_ms,
			limits.global_refill_ms_per_second,
		);
		state.overflow.refill(
			now,
			limits.account_capacity_ms,
			limits.account_refill_ms_per_second,
		);
		let key = (state.accounts.contains_key(&account) || state.accounts.len() < limits.accounts)
			.then_some(account);
		let all_fit = state.global.fits(estimated);
		let all_busy = state.global.active >= limits.global_concurrency;
		let budget = if let Some(key) = key {
			state
				.accounts
				.entry(key)
				.or_insert_with(|| Budget::new(limits.account_capacity_ms))
		} else {
			&mut state.overflow
		};
		budget.refill(
			now,
			limits.account_capacity_ms,
			limits.account_refill_ms_per_second,
		);
		let decision = if estimated > milliseconds(left) {
			Decision::Deadline
		} else if key.is_none() {
			Decision::TrackingFull
		} else if pool_wait.is_some_and(|wait| wait >= limits.pressure_after_pool_wait) {
			Decision::Pressure
		} else if budget.active >= limits.account_concurrency {
			Decision::AccountBusy
		} else if !budget.fits(estimated) {
			Decision::AccountBudget
		} else if all_busy {
			Decision::GlobalBusy
		} else if !all_fit {
			Decision::GlobalBudget
		} else {
			Decision::Eligible
		};
		// The real operation runs even for a would-wait/refuse decision. Charge
		// it as real observed work so later decisions see its resource use.
		budget.reserve(estimated);
		state.global.reserve(estimated);
		state.report.active = state.report.active.saturating_add(1);
		(key, decision)
	}

	fn settle(&self, key: Option<Account>, receipt: Receipt, now: u64) {
		let limits = self.0.limits;
		let mut state = self.state();
		let budget = match key {
			Some(key) => state
				.accounts
				.get_mut(&key)
				.expect("an active operation pins its account"),
			None => &mut state.overflow,
		};
		budget.refill(
			now,
			limits.account_capacity_ms,
			limits.account_refill_ms_per_second,
		);
		budget.settle(
			receipt.estimated_ms,
			receipt.charged_ms,
			limits.account_capacity_ms,
		);
		state.global.refill(
			now,
			limits.global_capacity_ms,
			limits.global_refill_ms_per_second,
		);
		state.global.settle(
			receipt.estimated_ms,
			receipt.charged_ms,
			limits.global_capacity_ms,
		);
		let report = &mut state.report;
		report.active = report.active.saturating_sub(1);
		report.operations = report.operations.saturating_add(1);
		report.statements = report
			.statements
			.saturating_add(u64::from(receipt.statements));
		report.estimated_ms = report.estimated_ms.saturating_add(receipt.estimated_ms);
		report.measured_ms = report.measured_ms.saturating_add(receipt.measured_ms);
		report.charged_ms = report.charged_ms.saturating_add(receipt.charged_ms);
		report.abandoned = report
			.abandoned
			.saturating_add(u64::from(receipt.outcome == Outcome::Abandoned));
		report.refused_by_shadow = report
			.refused_by_shadow
			.saturating_add(u64::from(receipt.decision != Decision::Eligible));
		if report.recent.len() == limits.receipts {
			report.recent.pop_front();
		}
		report.recent.push_back(receipt);
	}
}

/// One search that a [`Shadow`] records.
///
/// If a search goes on later from a [`Checkpoint`](crate::Checkpoint), make another one for
/// the rest.
#[derive(Debug)]
pub struct Workload {
	shadow: Shadow,
	account: Account,
	execution: u64,
	operation: u64,
}

impl Workload {
	pub(crate) fn begin(
		&mut self,
		cells: usize,
		left: Duration,
		pool_wait: Option<Duration>,
	) -> Operation {
		self.operation = self.operation.saturating_add(1);
		let estimated_ms = u64::try_from(cells.max(1))
			.unwrap_or(u64::MAX)
			.saturating_mul(u64::from(self.shadow.0.limits.cost_per_cell_ms));
		let (key, decision) = self.shadow.start_operation(
			self.account,
			estimated_ms,
			left,
			pool_wait,
			self.shadow.now(),
		);
		Operation {
			shadow: self.shadow.clone(),
			key,
			start: Instant::now(),
			remaining: left,
			receipt: Some(Receipt {
				class: Class::AuthenticatedSystems,
				execution: self.execution,
				operation: self.operation,
				decision,
				estimated_ms,
				measured_ms: 0,
				charged_ms: 0,
				cells,
				statements: 1,
				outcome: Outcome::Abandoned,
				pool_wait,
				admission_wait: Duration::ZERO,
			}),
		}
	}
}

/// A local observation guard, deliberately not an enforced admission permit.
/// Drop accounts for abandoned work, with no claim that SQL has terminated.
pub(crate) struct Operation {
	shadow: Shadow,
	key: Option<Account>,
	start: Instant,
	remaining: Duration,
	receipt: Option<Receipt>,
}

/// What a shell costs the policy. `remaining` is what was left of the search when
/// the shell started, so it already contains the measured time.
fn charge(outcome: Outcome, measured_ms: u64, remaining: Duration) -> u64 {
	if outcome == Outcome::Abandoned {
		measured_ms.max(milliseconds(remaining))
	} else {
		measured_ms
	}
}

impl Operation {
	pub(crate) fn finish(mut self, outcome: Outcome) {
		if let Some(receipt) = &mut self.receipt {
			receipt.outcome = outcome;
		}
	}
}

impl Drop for Operation {
	fn drop(&mut self) {
		if let Some(mut receipt) = self.receipt.take() {
			receipt.measured_ms = milliseconds(self.start.elapsed()).max(1);
			receipt.charged_ms = charge(receipt.outcome, receipt.measured_ms, self.remaining);
			self.shadow.settle(self.key, receipt, self.shadow.now());
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn limits() -> Limits {
		Limits {
			account_capacity_ms: 10,
			global_capacity_ms: 100,
			account_refill_ms_per_second: 10,
			global_refill_ms_per_second: 100,
			cost_per_cell_ms: 1,
			account_concurrency: 1,
			global_concurrency: 2,
			accounts: 2,
			receipts: 3,
			pressure_after_pool_wait: Duration::from_millis(20),
		}
	}

	fn complete(
		shadow: &Shadow,
		key: Option<Account>,
		decision: Decision,
		estimated_ms: u64,
		measured_ms: u64,
		now: u64,
	) {
		shadow.settle(
			key,
			Receipt {
				class: Class::AuthenticatedSystems,
				execution: 0,
				operation: 0,
				decision,
				estimated_ms,
				measured_ms,
				charged_ms: measured_ms,
				cells: 1,
				statements: 1,
				outcome: Outcome::Complete,
				pool_wait: None,
				admission_wait: Duration::ZERO,
			},
			now,
		);
	}

	#[test]
	fn accounts_refill_and_costly_account_does_not_block_another() {
		let shadow = Shadow::new(limits()).unwrap();
		let a = Account::verified([1; 16]);
		let b = Account::verified([2; 16]);
		let left = Duration::from_secs(1);
		let (key, decision) = shadow.start_operation(a, 5, left, None, 0);
		assert_eq!(decision, Decision::Eligible);
		let (b_key, b_decision) = shadow.start_operation(b, 5, left, None, 0);
		assert_eq!(b_decision, Decision::Eligible);
		let (a2, a2_decision) = shadow.start_operation(a, 1, left, None, 0);
		assert_eq!(a2_decision, Decision::AccountBusy);
		complete(&shadow, a2, a2_decision, 1, 1, 0);
		complete(&shadow, key, decision, 5, 15, 0);
		complete(&shadow, b_key, b_decision, 5, 2, 0);
		let (a3, a3_decision) = shadow.start_operation(a, 1, left, None, 0);
		assert_eq!(a3_decision, Decision::AccountBudget);
		complete(&shadow, a3, a3_decision, 1, 1, 0);
		let (other, other_decision) = shadow.start_operation(b, 1, left, None, 0);
		assert_eq!(other_decision, Decision::Eligible);
		complete(&shadow, other, other_decision, 1, 1, 0);
		let (a4, a4_decision) = shadow.start_operation(a, 1, left, None, 1000);
		assert_eq!(a4_decision, Decision::Eligible);
		complete(&shadow, a4, a4_decision, 1, 1, 1000);
		let report = shadow.report();
		assert_eq!(report.active, 0);
		assert_eq!(report.operations, 6);
		assert_eq!(report.statements, 6);
		assert_eq!(report.estimated_ms, 14);
		assert_eq!(report.measured_ms, 21);
		assert_eq!(report.recent.len(), 3);
	}

	#[test]
	fn pressure_deadline_and_tracking_limits_do_not_stop_real_observations() {
		let shadow = Shadow::new(limits()).unwrap();
		let left = Duration::from_secs(1);
		let a = Account::verified([1; 16]);
		let b = Account::verified([2; 16]);
		let c = Account::verified([3; 16]);
		let (a_key, a_decision) =
			shadow.start_operation(a, 3, left, Some(Duration::from_millis(20)), 0);
		assert_eq!(a_decision, Decision::Pressure);
		let (b_key, b_decision) = shadow.start_operation(b, 3, Duration::from_millis(1), None, 0);
		assert_eq!(b_decision, Decision::Deadline);
		let (c_key, c_decision) = shadow.start_operation(c, 3, left, None, 0);
		assert_eq!(c_decision, Decision::TrackingFull);
		assert_eq!(c_key, None);
		assert_eq!(shadow.report().tracked_accounts, 2);
		for (key, decision) in [
			(a_key, a_decision),
			(b_key, b_decision),
			(c_key, c_decision),
		] {
			complete(&shadow, key, decision, 3, 1, 0);
		}
		assert_eq!(shadow.report().active, 0);
		assert_eq!(shadow.report().refused_by_shadow, 3);
	}

	#[test]
	fn global_concurrency_and_budget_are_distinct() {
		let shadow = Shadow::new(Limits {
			global_capacity_ms: 10,
			global_concurrency: 1,
			..limits()
		})
		.unwrap();
		let a = Account::verified([1; 16]);
		let b = Account::verified([2; 16]);
		let left = Duration::from_secs(1);
		let (key, decision) = shadow.start_operation(a, 8, left, None, 0);
		assert_eq!(decision, Decision::Eligible);
		let (b_key, busy) = shadow.start_operation(b, 1, left, None, 0);
		assert_eq!(busy, Decision::GlobalBusy);
		complete(&shadow, b_key, busy, 1, 1, 0);
		complete(&shadow, key, decision, 8, 12, 0);
		let (b_key, budget) = shadow.start_operation(b, 1, left, None, 0);
		assert_eq!(budget, Decision::GlobalBudget);
		complete(&shadow, b_key, budget, 1, 1, 0);
		assert_eq!(shadow.report().active, 0);
	}

	#[test]
	fn an_abandoned_shell_costs_no_more_than_it_could_take() {
		let left = Duration::from_secs(4);
		assert_eq!(charge(Outcome::Abandoned, 3_500, left), 4_000);
		assert_eq!(charge(Outcome::Abandoned, 4_010, left), 4_010);
		for finished in [Outcome::Complete, Outcome::Partial, Outcome::Error] {
			assert_eq!(charge(finished, 3_500, left), 3_500);
		}
	}

	#[test]
	fn one_slow_connection_is_pressure_for_every_later_shell() {
		let shadow = Shadow::new(limits()).unwrap();
		let mut work = shadow.systems(Account::verified([1; 16]));
		for _ in 0..3 {
			let wait = Some(Duration::from_millis(20));
			work.begin(1, Duration::from_secs(1), wait)
				.finish(Outcome::Complete);
		}
		let report = shadow.report();
		assert!(
			report
				.recent
				.iter()
				.all(|receipt| receipt.decision == Decision::Pressure)
		);
		assert_eq!(report.refused_by_shadow, 3);
	}

	#[test]
	fn dropping_before_or_after_start_counts_only_actual_attempts_once() {
		let shadow = Shadow::new(limits()).unwrap();
		let account = Account::verified([1; 16]);
		drop(shadow.systems(account));
		assert_eq!(shadow.report().operations, 0);
		let mut work = shadow.systems(account);
		let left = Duration::from_millis(10);
		drop(work.begin(1, left, None));
		work.begin(2, left, None).finish(Outcome::Error);
		work.begin(3, left, None).finish(Outcome::Partial);
		let report = shadow.report();
		assert_eq!(report.active, 0);
		assert_eq!(report.operations, 3);
		assert_eq!(report.statements, 3);
		assert_eq!(report.abandoned, 1);
		let abandoned = &report.recent[0];
		assert_eq!(abandoned.charged_ms, abandoned.measured_ms.max(10));
		assert_eq!(
			report.recent.iter().map(|r| r.outcome).collect::<Vec<_>>(),
			[Outcome::Abandoned, Outcome::Error, Outcome::Partial]
		);
		assert_eq!(
			report
				.recent
				.iter()
				.map(|r| r.operation)
				.collect::<Vec<_>>(),
			[1, 2, 3]
		);
	}
}
