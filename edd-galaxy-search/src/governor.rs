//! Observation-only policy for one authenticated spatial search invocation.
//!
//! An HTTP adapter supplies a verified account and a workload class. A shell
//! asks the policy what would happen, executes regardless, and settles its
//! reservation once. This is not an admission queue: the caller can hold a
//! database connection throughout a search, so delaying here would be unsafe.
//! The policy has no production limits, and only tests give the server one:
//! a deployed server cannot turn this measurement on.

use std::{
	collections::{HashMap, VecDeque},
	fmt,
	sync::{Arc, Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant},
};

/// A verified account identity. Keep it private to the policy; it is never
/// included in debugging or report output.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Account([u8; 16]);

impl Account {
	/// Construct from an account identifier already verified by authorization.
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

/// Policy limits for a synthetic shadow experiment, not production defaults.
/// Cost is expressed in estimated or measured milliseconds of SQL-facing work.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
	/// Burst capacity per account in millisecond cost units.
	pub account_capacity_ms: u32,
	/// Burst capacity across tracked accounts and overflow.
	pub global_capacity_ms: u32,
	/// Number of cost units per second that each account replenishes.
	pub account_refill_ms_per_second: u32,
	/// Number of cost units per second the shared budget replenishes.
	pub global_refill_ms_per_second: u32,
	/// Estimated millisecond cost per cell (not a calibrated CPU estimate).
	pub cost_per_cell_ms: u32,
	/// Hypothetically allow this many operations at once per account.
	pub account_concurrency: u32,
	/// Hypothetically allow this many operations globally.
	pub global_concurrency: u32,
	/// The maximum number of separately tracked accounts.
	pub accounts: usize,
	/// The maximum number of recent, identity-free operation receipts retained.
	pub receipts: usize,
	/// Treat observed connection wait at or above this value as pressure.
	pub pressure_after_pool_wait: Duration,
}

/// The hypothetical decision at the time a shell would ask to start.
/// No decision is enforced by a shadow observer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
	/// Estimated work fits the current policy.
	Eligible,
	/// This account has insufficient replenished budget.
	AccountBudget,
	/// The global budget is insufficient.
	GlobalBudget,
	/// This account has too much overlapping work.
	AccountBusy,
	/// Globally too much work overlaps.
	GlobalBusy,
	/// The invocation waited long for its connection. It waits only once, so
	/// this then applies to every later shell, unless a deadline or the
	/// tracking limit decides first.
	Pressure,
	/// The estimate exceeds the remaining search budget.
	Deadline,
	/// The account exceeded tracking capacity; it shares the overflow budget.
	TrackingFull,
}

/// Outcome of a single shell attempt. Abandonment records elapsed local work,
/// not proof that the database stopped executing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
	/// The complete shell was read.
	Complete,
	/// The SQL read ended before the shell was complete.
	Partial,
	/// The shell could not be read.
	Error,
	/// The future was dropped before returning a result.
	Abandoned,
}

/// Whose workload this is; guest, owner and background callers are not
/// currently observed by this pilot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
	/// A foreground systems shell walk from a verified account.
	AuthenticatedSystems,
}

/// One operation receipt, with process-local invocation/operation numbers
/// for correlation but no account, coordinates, filter, or query text.
#[derive(Clone, Debug)]
pub struct Receipt {
	/// Which limited workload produced the receipt.
	pub class: Class,
	/// Process-local invocation sequence, never an account identifier.
	pub execution: u64,
	/// The shell number within that invocation.
	pub operation: u64,
	/// The proposed eligibility immediately before the shell ran.
	pub decision: Decision,
	/// Estimated cost units reserved.
	pub estimated_ms: u64,
	/// SQL-facing wall time, rounded up to at least one millisecond.
	pub measured_ms: u64,
	/// Policy settlement cost. SQL of an abandoned shell may go on until its
	/// statement timeout, so that is charged as the time which the shell had
	/// at its start, or as the measured time if that is longer.
	pub charged_ms: u64,
	/// Number of cells supplied to the bounded shell query.
	pub cells: usize,
	/// One query attempt; transaction setup/teardown are included in elapsed
	/// SQL-facing wall time and not counted again as independent work units.
	pub statements: u32,
	/// How the operation ended.
	pub outcome: Outcome,
	/// Pool wait of the whole request so far, not charged. An HTTP search takes
	/// one connection, so all its receipts have the same wait.
	pub pool_wait: Option<Duration>,
	/// Always zero for this observation-only pilot.
	pub admission_wait: Duration,
}

/// Bounded observational report. Recent receipts are a ring, not an audit log.
/// Totals are maintained even when old receipts are overwritten.
#[derive(Clone, Debug, Default)]
pub struct Report {
	/// Settled shell attempts.
	pub operations: u64,
	/// Attempted SQL reads across settled shell operations.
	pub statements: u64,
	/// Total reserved cost units.
	pub estimated_ms: u64,
	/// Observed SQL-facing wall cost across settled attempts.
	pub measured_ms: u64,
	/// Total policy charge, including conservative abandonment cost.
	pub charged_ms: u64,
	/// Attempts whose callers dropped the search future.
	pub abandoned: u64,
	/// Attempts that shadow would not admit immediately.
	pub refused_by_shadow: u64,
	/// Locally observed operations not yet settled (not actual SQL capacity).
	pub active: u32,
	/// Number of separately tracked account slots.
	pub tracked_accounts: usize,
	/// Recent receipts (oldest first). Never contains an account identity.
	pub recent: VecDeque<Receipt>,
}

/// Shared in-process shadow policy.
///
/// No policy thresholds are implicit. All bookkeeping uses a short synchronous section;
/// no async wait or admission gate is introduced while the search holds its connection.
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
	/// Construct an explicitly configured experiment.
	///
	/// # Errors
	/// Refuses invalid bounds and capacities that would make the policy
	/// impossible or its memory unbounded.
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

	/// Snapshot only bounded, privacy-safe observations, never account keys.
	#[must_use]
	pub fn report(&self) -> Report {
		let state = self.state();
		let mut report = state.report.clone();
		report.tracked_accounts = state.accounts.len();
		report
	}

	/// Begin observing one authenticated invocation. No work is reserved until
	/// the invocation begins a shell; dropping it beforehand costs nothing.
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

/// Explicit observation context for one invocation. This is not a checkpoint;
/// resuming a search creates a new workload invocation, not a second charge
/// for the previous invocation's finished work.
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
