//! Counting without a database. `galaxy/typed/measure_tests.rs` has real searches.
use super::*;
use edd_galaxy_search::measure::Extent;

const NOW: u64 = 1_000_000 * HOUR + 60;

fn store() -> Store {
	Store {
		started: NOW - 30 * HOUR,
		hours: Mutex::default(),
		dropped: AtomicU64::new(0),
	}
}

fn key(stop: Stop) -> Key {
	Key {
		origin: Origin::Foreground,
		kind: SearchKind::Systems,
		shape: Shaped::Known(Shape::read(SearchKind::Systems, b"{}").unwrap()),
		strategies: BTreeSet::from([Strategy::Walk]),
		stop,
	}
}

fn extent(rows: usize, radius_share: f64) -> Extent {
	Extent { rows, radius_share }
}

fn sample(outcome: Outcome, latency_ms: u64) -> Sample {
	let mut work = Work::default();
	work.statements = 3;
	work.shells = 2;
	work.searches = 1;
	work.statement_time = Duration::from_millis(latency_ms / 2);
	work.answer = match outcome {
		Outcome::Complete => Some(extent(5, 1.0)),
		Outcome::PartialWithRows => Some(extent(2, 0.3)),
		Outcome::PartialWithoutRows => Some(extent(0, 0.0)),
		_ => None,
	};
	Sample {
		outcome,
		latency: Duration::from_millis(latency_ms),
		work,
	}
}

#[test]
fn the_denominator_leaves_out_what_was_refused() {
	let store = store();
	for (outcome, stop, latency) in [
		(Outcome::Complete, Stop::EnoughRows, 30),
		(Outcome::Complete, Stop::RadiusCovered, 900),
		(Outcome::PartialWithRows, Stop::BudgetExhausted, 4000),
		(Outcome::PartialWithoutRows, Stop::BudgetExhausted, 4000),
		(Outcome::Failed, Stop::PoolTimeout, 3000),
		(Outcome::Abandoned, Stop::Abandoned, 50),
		(Outcome::Refused, Stop::Refused, 1),
	] {
		store.add(NOW, key(stop), &sample(outcome, latency));
	}
	let report = store.report(NOW, 24, 50);
	let totals = &report["foreground"]["totals"];
	assert_eq!(totals["requests"], 7);
	assert_eq!(
		totals["completion"],
		json!({"complete": 2, "denominator": 6, "rate": 0.333})
	);
	assert_eq!(
		totals["outcomes"],
		json!({"complete": 2, "partial_with_rows": 1, "partial_without_rows": 1, "failed": 1,
			"abandoned": 1, "refused": 1})
	);
	assert_eq!(
		totals["stops"],
		json!({"enough_rows": 1, "radius_covered": 1, "budget_exhausted": 2, "pool_timeout": 1,
			"abandoned": 1, "refused": 1})
	);
	assert_eq!(
		totals["complete_latency_ms"],
		json!({"samples": 2, "mean": 465.0, "p50": 50.0, "p90": 900.0, "p99": 900.0, "max": 900.0}),
		"a partial answer is not a fast success"
	);
	let cost = &totals["cost"];
	assert_eq!(cost["latency_ms"]["samples"], 6);
	assert_eq!(cost["latency_ms"]["max"], 4000.0);
	assert_eq!(cost["pool_wait_ms"], Value::Null, "nobody measured it");
	assert_eq!(
		cost["statements"],
		json!({"total": 18, "mean": 3.0, "max": 3})
	);
	assert_eq!(cost["rows"], json!({"total": 12, "mean": 3.0, "max": 5}));
	let shares = &totals["searched_radius_share"];
	assert_eq!(shares["complete"]["all"], 2);
	assert_eq!(shares["partial"]["25_to_50_percent"], 1);
	assert_eq!(shares["partial"]["none"], 1);
	assert_eq!(report["foreground"]["kinds"][0]["kind"], "systems");
}

#[test]
fn background_comparisons_are_told_apart() {
	let store = store();
	store.add(NOW, key(Stop::EnoughRows), &sample(Outcome::Complete, 5));
	for _ in 0..3 {
		let mut background = key(Stop::BudgetExhausted);
		background.origin = Origin::Background;
		store.add(NOW, background, &sample(Outcome::PartialWithRows, 9000));
	}
	let report = store.report(NOW, 1, 50);
	assert_eq!(report["foreground"]["totals"]["requests"], 1);
	assert_eq!(report["foreground"]["totals"]["completion"]["rate"], 1.0);
	assert_eq!(report["foreground"]["groups"].as_array().unwrap().len(), 1);
	assert_eq!(report["background"]["totals"]["requests"], 3);
	assert_eq!(report["background"]["totals"]["completion"]["rate"], 0.0);
}

#[test]
fn an_empty_window_has_no_rate() {
	let store = store();
	let report = store.report(NOW, 2, 50);
	let totals = &report["foreground"]["totals"];
	assert_eq!(
		totals["completion"],
		json!({"complete": 0, "denominator": 0, "rate": null})
	);
	assert_eq!(totals["cost"]["latency_ms"], Value::Null);
	assert_eq!(report["foreground"]["groups"], json!([]));
}

#[test]
fn hours_end_after_a_day_and_the_window_says_which_count() {
	let store = store();
	let add = |now| store.add(now, key(Stop::EnoughRows), &sample(Outcome::Complete, 5));
	let requests = |now, hours| {
		store.report(now, hours, 50)["foreground"]["totals"]["requests"]
			.as_u64()
			.unwrap()
	};
	for hour in 0..30 {
		add(NOW + hour * HOUR);
	}
	let now = NOW + 29 * HOUR;
	assert_eq!(store.hours.lock().unwrap().len(), 24);
	assert_eq!((requests(now, 1), requests(now, 24)), (1, 24));
	add(NOW);
	assert_eq!(requests(now, 1), 2, "a clock that went back loses nothing");
	assert_eq!(requests(now + 30 * HOUR, 24), 0, "nothing old is shown");

	let window = &store.report(now, 3, 50)["window"];
	assert_eq!(window["from_unix"], (now / HOUR - 2) * HOUR);
	assert_eq!(window["until_unix"], now);
	let mut young = tests::store();
	young.started = now - 60;
	assert_eq!(
		young.report(now, 24, 50)["window"]["from_unix"],
		now - 60,
		"it measured only since it started"
	);
}

#[test]
fn an_hour_keeps_a_bounded_number_of_groups() {
	let store = store();
	let words: Vec<&'static str> = (0..MOST_GROUPS + 40)
		.map(|n| &*format!("synthetic-{n}").leak())
		.collect();
	for word in &words {
		let mut key = key(Stop::EnoughRows);
		let Shaped::Known(shape) = &mut key.shape else {
			unreachable!("a known shape")
		};
		shape.filters.insert(word);
		store.add(NOW, key, &sample(Outcome::Complete, 5));
	}
	assert_eq!(store.hours.lock().unwrap()[0].groups.len(), MOST_GROUPS + 1);
	let report = store.report(NOW, 1, 10);
	assert_eq!(report["samples"]["without_shape"], 40);
	assert_eq!(
		report["foreground"]["totals"]["requests"],
		MOST_GROUPS + 40,
		"every request is counted all the same"
	);
	let groups = report["foreground"]["groups"].as_array().unwrap();
	assert_eq!(groups.len(), 10);
	assert_eq!(groups[0]["shape"], "not_kept");
	assert_eq!(report["foreground"]["groups_omitted"], MOST_GROUPS - 9);
}

#[test]
fn a_sample_that_would_wait_is_dropped_and_counted() {
	let metrics = SearchMetrics::new();
	let store = metrics.store.clone().unwrap();
	let start = |body: &[u8]| {
		metrics
			.start(Origin::Foreground, SearchKind::Systems, body)
			.unwrap()
	};
	let busy = store.hours.lock().unwrap();
	drop(start(b"{}"));
	drop(busy);
	let report = metrics.report(1, 50);
	assert_eq!(report["samples"]["dropped_since_start"], 1);
	assert_eq!(report["foreground"]["totals"]["requests"], 0);

	// The same after a panic of whoever held the lock.
	let poisoned = Arc::clone(&store);
	std::thread::spawn(move || {
		let _held = poisoned.hours.lock().unwrap();
		panic!("synthetic");
	})
	.join()
	.unwrap_err();
	drop(start(b"{}"));
	assert_eq!(store.dropped.load(Ordering::Relaxed), 2);
	assert_eq!(metrics.report(1, 50)["status"], "unavailable");
}

#[test]
fn a_request_counts_once_whatever_becomes_of_it() {
	let metrics = SearchMetrics::new();
	let start = |body: &[u8]| {
		metrics
			.start(Origin::Foreground, SearchKind::Bodies, body)
			.unwrap()
	};
	drop(start(b"{}"));
	for (status, body) in [
		(StatusCode::BAD_REQUEST, &b"not json"[..]),
		(StatusCode::CONFLICT, b"{}"),
		(StatusCode::TOO_MANY_REQUESTS, b"{}"),
		(StatusCode::SERVICE_UNAVAILABLE, b"{}"),
	] {
		let mut response = Response::new(axum::body::Body::empty());
		*response.status_mut() = status;
		start(body).finish(&mut response);
		assert!(response.extensions().get::<Counted>().is_some());
	}
	let report = metrics.report(1, 50);
	let totals = &report["foreground"]["totals"];
	assert_eq!(totals["requests"], 5);
	assert_eq!(
		totals["stops"],
		json!({"abandoned": 1, "refused": 2, "unavailable": 2})
	);
	assert!(report.to_string().contains("\"shape\":\"unreadable\""));

	let off = SearchMetrics::default();
	assert!(
		off.start(Origin::Foreground, SearchKind::Systems, b"{}")
			.is_none()
	);
	assert_eq!(off.report(24, 50), json!({"status": "disabled"}));
}

#[test]
fn times_are_sorted_into_buckets() {
	let mut times = Times::default();
	for ms in [1, 2, 3, 100, 101, 90_000] {
		times.add(Duration::from_millis(ms));
	}
	assert_eq!(times.percentile(50), 5.0);
	assert_eq!(times.percentile(90), 90_000.0, "above every bucket");
	assert_eq!(times.percentile(1), 1.0);
	let mut one = Times::default();
	one.add(Duration::from_millis(3));
	assert_eq!(one.percentile(99), 3.0, "at most the longest");
}
