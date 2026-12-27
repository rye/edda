//! Made-up callers under a clock that only moves when a test says so.
use super::*;
use tokio::time::advance;

const SECOND: Duration = Duration::from_secs(1);

fn ms(time: u64) -> Duration {
	Duration::from_millis(time)
}

fn limits(caller_requests: u32, all_requests: u32, caller_ms: u32, all_ms: u32) -> Limits {
	Limits {
		caller_requests_per_minute: caller_requests,
		all_requests_per_minute: all_requests,
		caller_search_ms_per_minute: caller_ms,
		all_search_ms_per_minute: all_ms,
	}
}

fn budgets(caller_requests: u32, all_requests: u32, caller_ms: u32, all_ms: u32) -> Budgets {
	Budgets::new(limits(caller_requests, all_requests, caller_ms, all_ms))
}

/// One request that runs a search of this cost if it may.
fn search(budgets: &Budgets, caller: u64, cost: Duration) -> Result<(), Wait> {
	budgets.enter(Caller::numbered(caller))?.spend(cost)
}

/// How many of these searches run if they are sent as fast as possible.
fn burst(budgets: &Budgets, callers: impl Iterator<Item = u64>, cost: Duration) -> u32 {
	let ran = callers.filter(|caller| search(budgets, *caller, cost).is_ok());
	u32::try_from(ran.count()).unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_burst_ends_at_a_minutes_worth_and_recovers_steadily() {
	let budgets = budgets(30, 300, 3000, 12_000);
	let caller = || std::iter::repeat_n(1, 100);
	assert_eq!(burst(&budgets, caller(), ms(10)), 30);
	assert_eq!(
		search(&budgets, 1, ms(10)),
		Err(Wait::CallerRequests(2 * SECOND))
	);
	// Knocking while it is refused doesn't prolong the wait, and coming back as told works.
	advance(ms(1999)).await;
	assert_eq!(
		search(&budgets, 1, ms(10)),
		Err(Wait::CallerRequests(ms(1)))
	);
	advance(ms(1)).await;
	assert_eq!(burst(&budgets, caller(), ms(10)), 1);
	advance(10 * SECOND).await;
	assert_eq!(burst(&budgets, caller(), ms(10)), 5);
	// A long pause saves up no more than a minute's worth.
	advance(60 * MINUTE).await;
	assert_eq!(burst(&budgets, caller(), ms(10)), 30);
}

#[tokio::test(start_paused = true)]
async fn splitting_a_search_does_not_get_more_work_done() {
	// However the work is cut and spread over callers, the bounds are the same.
	for (cost, callers) in [
		(1000, 1),
		(100, 1),
		(10, 1),
		(1000, 50),
		(100, 50),
		(10, 50),
	] {
		let budgets = budgets(60_000, 60_000, 3000, 12_000);
		let mut worked = Duration::ZERO;
		let mut most_of_one = Duration::ZERO;
		let minutes = 5;
		for _second in 0..minutes * 60 {
			for caller in 0..callers {
				let mut own = Duration::ZERO;
				while search(&budgets, caller, ms(cost)).is_ok() {
					own += ms(cost);
				}
				worked += own;
				most_of_one = most_of_one.max(own);
			}
			advance(SECOND).await;
		}
		let per_minute = ms(if callers == 1 { 3000 } else { 12_000 });
		assert!(
			worked <= per_minute * (minutes + 1),
			"{cost} ms by {callers}: {worked:?}"
		);
		assert!(worked >= per_minute * minutes, "{cost} ms: {worked:?}");
		assert!(most_of_one <= ms(3000), "{cost} ms: {most_of_one:?}");
	}
}

#[tokio::test(start_paused = true)]
async fn whoever_is_over_the_own_limit_takes_nothing_from_others() {
	let budgets = budgets(5, 20, 3000, 12_000);
	assert_eq!(burst(&budgets, std::iter::repeat_n(1, 1000), ms(10)), 5);
	// Fifteen are left, for whoever else comes.
	assert_eq!(burst(&budgets, 2..100, ms(10)), 15);
	assert_eq!(
		search(&budgets, 200, ms(10)),
		Err(Wait::AllRequests(3 * SECOND))
	);
	// Those who came too late for the shared one kept their own.
	advance(MINUTE).await;
	assert_eq!(burst(&budgets, std::iter::repeat_n(200, 10), ms(10)), 5);
}

#[tokio::test(start_paused = true)]
async fn work_is_limited_for_each_and_for_all() {
	let budgets = budgets(1000, 10_000, 1000, 2500);
	assert_eq!(burst(&budgets, std::iter::repeat_n(1, 9), ms(400)), 2);
	assert_eq!(
		search(&budgets, 1, ms(400)),
		Err(Wait::CallerWork(12 * SECOND))
	);
	// A cheaper one still fits, which is what a refusal can offer.
	let visit = budgets.enter(Caller::numbered(1)).unwrap();
	assert!(visit.affords(ms(200)));
	assert!(!visit.affords(ms(201)));
	drop(visit);
	assert_eq!(burst(&budgets, [2, 2, 3, 3].into_iter(), ms(400)), 4);
	// 2400 of the 2500 are used, though each new caller has a budget of its own.
	assert_eq!(search(&budgets, 4, ms(400)), Err(Wait::AllWork(ms(7200))));
	advance(ms(7200)).await;
	assert_eq!(search(&budgets, 4, ms(400)), Ok(()));
	// No waiting helps against a search that is more than a minute's worth.
	assert!(!budgets.limits.allow(ms(1001)));
	assert!(budgets.limits.allow(ms(1000)));
}

#[tokio::test(start_paused = true)]
async fn a_search_that_needs_longer_is_paid_for_afterwards() {
	let budgets = budgets(1000, 1000, 1000, 1000);
	let visit = budgets.enter(Caller::numbered(1)).unwrap();
	visit.spend(ms(100)).unwrap();
	visit.settle(ms(100), ms(50));
	assert!(visit.affords(ms(900)), "being quicker gives nothing back");
	visit.settle(ms(100), ms(4100));
	drop(visit);
	// It owes 3100 ms, for everybody.
	assert_eq!(
		search(&budgets, 1, ms(1000)),
		Err(Wait::CallerWork(246 * SECOND))
	);
	assert_eq!(
		search(&budgets, 2, ms(1000)),
		Err(Wait::AllWork(246 * SECOND))
	);
	advance(246 * SECOND).await;
	assert_eq!(search(&budgets, 2, ms(1000)), Ok(()));
	let counts = budgets.state().counts;
	assert_eq!(
		(counts.measured_ms, counts.beyond_measured_ms),
		(1100, 4000)
	);
}

#[tokio::test(start_paused = true)]
async fn one_caller_has_only_a_few_places() {
	let budgets = budgets(4, 100, 1000, 1000);
	let one = Caller::numbered(1);
	let first = budgets.enter(one).unwrap();
	let _second = budgets.enter(one).unwrap();
	assert_eq!(budgets.enter(one).err(), Some(Wait::CallerBusy));
	drop(budgets.enter(Caller::numbered(2)).unwrap());
	// Leaving frees the place, and gives neither the request nor its work back.
	first.spend(ms(700)).unwrap();
	drop(first);
	let third = budgets.enter(one).unwrap();
	assert!(!third.affords(ms(301)));
	// Two were let in, one was refused, and one is this.
	drop(third);
	assert_eq!(
		budgets.enter(one).err(),
		Some(Wait::CallerRequests(15 * SECOND))
	);
}

#[tokio::test(start_paused = true)]
async fn what_is_known_about_callers_stays_small() {
	let budgets = budgets(1, 60_000, 1000, 60_000);
	let most = u64::try_from(MOST_CALLERS).unwrap();
	assert_eq!(
		burst(&budgets, 0..most, ms(10)),
		u32::try_from(most).unwrap()
	);
	assert_eq!(budgets.state().callers.len(), MOST_CALLERS);
	// The rest share the budget of one, also while the table is not searched again.
	advance(SECOND).await;
	assert_eq!(burst(&budgets, most..most + 1000, ms(10)), 1);
	assert_eq!(budgets.state().callers.len(), MOST_CALLERS + 1);
	assert_eq!(budgets.state().counts.not_told_apart, 1000);
	// Known ones keep theirs, used up or not.
	assert_eq!(
		search(&budgets, 5, ms(10)),
		Err(Wait::CallerRequests(59 * SECOND))
	);
	// Whoever used nothing for a while is forgotten. That can't be used to start over.
	advance(59 * SECOND).await;
	let visit = budgets.enter(Caller::numbered(most * 2)).unwrap();
	assert_eq!(
		budgets.state().callers.len(),
		2,
		"this one and the shared one"
	);
	advance(60 * MINUTE).await;
	budgets.sweep();
	assert_eq!(budgets.state().callers.len(), 1, "an open request is kept");
	drop(visit);
	budgets.sweep();
	assert_eq!(budgets.report()["now"]["callers"], 0);
	assert!(budgets.state().callers.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_flood_of_addresses_that_is_refused_is_not_remembered() {
	let budgets = budgets(1, 10, 1000, 1000);
	assert_eq!(burst(&budgets, 0..100_000, ms(10)), 10);
	assert_eq!(budgets.state().callers.len(), 10);
}

#[test]
fn limits_have_to_make_sense() {
	Limits::default().validate().unwrap();
	limits(1, 1, 1, 1).validate().unwrap();
	for wrong in [
		limits(0, 1, 1, 1),
		limits(2, 1, 1, 1),
		limits(1, 60_001, 1, 1),
		limits(1, 1, 0, 1),
		limits(1, 1, 2, 1),
		limits(1, 1, 1, 60_001),
	] {
		wrong.validate().unwrap_err();
	}
}
