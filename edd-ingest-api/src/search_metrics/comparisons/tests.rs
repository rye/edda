//! Counting and bounds without a database. `galaxy/typed/comparison_tests.rs` has real
//! searches.
use super::*;
use edd_galaxy_search::measure::Shape;

fn cost(time_ms: u64, statements: u32) -> Cost {
	Cost {
		time: Duration::from_millis(time_ms),
		statement_time: Duration::from_millis(time_ms / 2),
		statements,
		shells: statements,
	}
}

fn both(first: usize, later: usize) -> Both<usize> {
	Both { first, later }
}

fn difference(winner: Winner, rows: Both<usize>, is_full: bool) -> Difference {
	Difference {
		data_changed: false,
		looked_farther: true,
		winner,
		new_rows: rows.later - rows.first,
		gone_rows: 0,
		other_details: 0,
		rows,
		is_full,
		shares: Both {
			first: 0.25,
			later: 1.0,
		},
	}
}

#[test]
fn nothing_is_compared_unless_asked_for() {
	let off = Comparisons::default();
	assert!(!off.draw());
	assert_eq!(off.report(50), json!({"status": "disabled"}));
	let metrics = SearchMetrics::new();
	let request = metrics
		.start(Origin::Foreground, SearchKind::Systems, b"{}")
		.unwrap();
	assert!(!request.meter.keeps_outline(), "nothing more is kept");
	drop(request);
	let report = metrics.report(1, 50);
	assert_eq!(report["comparisons"], json!({"status": "disabled"}));
}

#[test]
fn settings_are_finite() {
	let read = |settings: Value| serde_json::from_value::<Settings>(settings);
	let limits = read(json!({})).unwrap().limits().unwrap();
	assert_eq!(
		(limits.one_in, limits.time),
		(20, Duration::from_secs(20)),
		"few and longer than a search may take"
	);
	assert!(limits.time > DEFAULT_TIME);
	for refused in [
		json!({"one_in": 0}),
		json!({"seconds": 4}),
		json!({"seconds": 61}),
		json!({"most_per_hour": 0}),
		json!({"most_per_hour": 61}),
		json!({"most_total": 0}),
		json!({"most_total": 1001}),
	] {
		assert!(
			read(refused.clone()).unwrap().limits().is_err(),
			"{refused}"
		);
	}
	read(json!({"second": 5})).unwrap_err();
}

#[test]
fn short_use_of_the_database_disturbs_nobody() {
	let start = Instant::now();
	let at = |ms| start + Duration::from_millis(ms);
	let mut use_ = Use::default();
	assert!(!use_.disturbs(1, at(0)));
	assert!(!use_.disturbs(1, at(50)));
	assert!(!use_.disturbs(0, at(90)));
	assert!(!use_.disturbs(1, at(120)), "that is another one");
	assert!(use_.disturbs(1, at(220)));
	assert!(!use_.disturbs(0, at(230)));
	assert!(use_.disturbs(2, at(240)), "nothing is left for others");
}

#[test]
fn a_full_list_and_a_second_cutoff_count_no_matches() {
	let mut tallies = Tallies::default();
	let first = cost(4000, 5);
	tallies.add(
		&difference(Winner::Same, both(1, 3), false),
		true,
		first,
		cost(6000, 8),
	);
	tallies.add(
		&difference(Winner::Replaced, both(2, 20), true),
		false,
		first,
		cost(3000, 9),
	);
	let report = tallies.report(false);
	assert_eq!(report["best_result"]["same"], 1);
	assert_eq!(report["best_result"]["replaced"], 1);
	assert_eq!(report["listed_results"]["more"]["total"], 20);
	assert_eq!(report["listed_results"]["lists_at_the_limit"], 1);
	assert_eq!(
		report["all_matches"],
		json!({"counted": 1, "missing_from_the_first": {"total": 2, "mean": 2.0, "max": 2}})
	);
	assert_eq!(
		report["searched_radius_share"],
		json!({"first": 0.25, "again": 1.0})
	);
	let cost = &report["cost"];
	assert_eq!(cost["again_from_the_start"]["time_ms"]["max"], 6000.0);
	assert_eq!(cost["beyond_the_first"]["time_ms"]["max"], 2000.0);
	assert_eq!(cost["beyond_the_first"]["statements"]["total"], 7);
	assert_eq!(cost["not_slower"], 1);

	let nothing = Tallies::default().report(true);
	assert_eq!(nothing["is_lower_bound"], true);
	assert_eq!(
		nothing["all_matches"]["missing_from_the_first"],
		Value::Null
	);
	assert_eq!(nothing["searched_radius_share"]["again"], Value::Null);
	assert_eq!(nothing["cost"]["first"]["time_ms"], Value::Null);
}

#[test]
fn the_names_of_winners_are_in_their_order() {
	for (at, (winner, _)) in WINNERS.iter().enumerate() {
		assert_eq!(*winner as usize, at);
	}
	assert!(
		Choice::ALL
			.iter()
			.enumerate()
			.all(|(at, it)| *it as usize == at)
	);
	assert!(
		End::ALL
			.iter()
			.enumerate()
			.all(|(at, it)| *it as usize == at)
	);
}

#[test]
fn a_book_keeps_a_bounded_number_of_shapes() {
	let mut book = Book::default();
	let again = Work::default();
	let mut candidate = Candidate {
		kind: SearchKind::Systems,
		shape: Shaped::Unreadable,
		body: Bytes::new(),
		first: outline(),
		cost: cost(4000, 1),
		at: Instant::now(),
	};
	for n in 0..MOST_GROUPS + 5 {
		let mut shape = Shape::read(SearchKind::Systems, b"{}").unwrap();
		shape.filters.insert(format!("synthetic-{n}").leak());
		candidate.shape = Shaped::Known(shape);
		let found = difference(Winner::Same, both(1, 1), false);
		let end = book.add(&candidate, &found, &again, cost(5000, 1));
		assert_eq!(end, End::Completed);
	}
	assert_eq!(book.groups.len(), MOST_GROUPS + 1);
	assert_eq!(
		book.groups[&(SearchKind::Systems, Shaped::Folded)].count(),
		5
	);
	assert_eq!(book.totals.count(), MOST_GROUPS as u64 + 5);

	let mut changed = difference(Winner::Replaced, both(1, 1), false);
	changed.data_changed = true;
	let end = book.add(&candidate, &changed, &again, cost(5000, 1));
	assert_eq!(end, End::DataChanged);
	assert_eq!(book.totals.completed.winners[Winner::Replaced as usize], 0);

	candidate.kind = SearchKind::Trades;
	let found = difference(Winner::Same, both(1, 2), false);
	book.add(&candidate, &found, &again, cost(5000, 1));
	let trades = &book.groups[&(SearchKind::Trades, Shaped::Folded)];
	assert_eq!(trades.completed.counted, 0, "there can be more pairs");
}

/// Of an answer with nothing in it.
fn outline() -> Outline {
	let near = edd_galaxy_search::Near::new([0.0; 3], 1.0, 1).unwrap();
	let found = edd_galaxy_search::Found {
		rows: Vec::new(),
		search_complete: false,
		searched_radius_ly: 0.0,
	};
	let meter = measure::Meter::with_outline();
	futures_util::FutureExt::now_or_never(meter.scope(async { measure::outlined(&found, &near) }))
		.unwrap()
		.unwrap();
	meter.outline().unwrap().clone()
}
