//! Synthetic journals only.
use super::*;
use serde_json::json;

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`. A null
/// stands for an unreadable line.
fn reduce_with(limits: Limits, events: &[Value]) -> Ranks {
	let mut ranks = Ranks::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		if event.is_null() {
			ranks.unreadable_line(sequence);
			continue;
		}
		let mut event = event.clone();
		event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
		ranks.apply(&event, sequence);
	}
	ranks
}

fn reduce(events: &[Value]) -> Ranks {
	reduce_with(LIMITS, events)
}

fn startup() -> [Value; 3] {
	[
		json!({"event":"Rank","Combat":3,"Trade":5,"Explore":8,"Soldier":1,"Exobiologist":2,"Empire":4,"Federation":14,"CQC":0}),
		json!({"event":"Progress","Combat":40,"Trade":0,"Explore":100,"Soldier":12,"Exobiologist":7,"Empire":55,"Federation":0,"CQC":0}),
		json!({"event":"Reputation","Empire":12.5,"Federation":91.0,"Independent":0.0,"Alliance":-35.25}),
	]
}

fn find<'a>(ranks: &'a Ranks, kind: &str) -> &'a Rank {
	ranks.ranks().find(|row| row.kind == kind).unwrap()
}

fn sequence(source: Option<&Source>) -> Option<u64> {
	source.map(|source| source.evidence.sequence)
}

#[test]
fn startup_statements_give_each_rank_progress_and_reputation_with_their_times() {
	let ranks = reduce(&startup());
	assert_eq!(ranks.ranks().len(), 8);
	let combat = find(&ranks, "Combat");
	assert_eq!(combat.rank, Some(3));
	assert_eq!(combat.progress_percent, Some(40));
	let rank_source = combat.rank_source.as_ref().unwrap();
	assert_eq!(rank_source.event, "Rank");
	assert_eq!(rank_source.evidence.sequence, 1);
	assert_eq!(
		rank_source.evidence.observed_at.as_deref(),
		Some("2026-01-01T00:01:00Z")
	);
	assert_eq!(combat.progress_source.as_ref().unwrap().event, "Progress");
	assert_eq!(find(&ranks, "Federation").name, Some("Admiral"));
	assert_eq!(find(&ranks, "Federation").rank, Some(14));
	assert_eq!(find(&ranks, "Explore").progress_percent, Some(100));
	// Zero is a stated amount, not an unknown one.
	assert_eq!(find(&ranks, "CQC").progress_percent, Some(0));
	let reputation: Vec<_> = ranks
		.reputation()
		.iter()
		.map(|row| (row.superpower.as_str(), row.reputation))
		.collect();
	assert_eq!(
		reputation,
		[
			("Alliance", -35.25),
			("Empire", 12.5),
			("Federation", 91.0),
			("Independent", 0.0)
		]
	);
	assert_eq!(sequence(ranks.rank_statement()), Some(1));
	assert_eq!(sequence(ranks.progress_statement()), Some(2));
	assert_eq!(sequence(ranks.reputation_statement()), Some(3));
	assert!(!ranks.ranks_may_be_outdated());
	assert!(!ranks.progress_may_be_outdated());
	assert!(!ranks.reputation_may_be_outdated());
	assert_eq!(ranks.omissions(), Omissions::default());
}

#[test]
fn names_use_the_table_for_each_kind_and_keep_unlisted_numbers() {
	let ranks = reduce(&[json!({"event":"Rank", "Combat":9, "Trade":1, "Explore":2,
		"Soldier":4, "Exobiologist":3, "Empire":14, "Federation":0, "CQC":6, "Future":3})]);
	for (kind, name) in [
		("Trade", "Mostly Penniless"),
		("Explore", "Scout"),
		("Soldier", "Gunslinger"),
		("Exobiologist", "Collector"),
		("Empire", "King"),
		("Federation", "None"),
		("CQC", "Hero"),
	] {
		assert_eq!(find(&ranks, kind).name, Some(name), "{kind}");
	}
	for (kind, number) in [("Combat", 9), ("Future", 3)] {
		let row = find(&ranks, kind);
		assert_eq!((row.rank, row.name), (Some(number), None));
	}
	let promoted = reduce(&[
		startup()[0].clone(),
		json!({"event":"Promotion","Combat":9}),
	]);
	assert_eq!(find(&promoted, "Combat").name, None);
}

#[test]
fn nothing_is_known_before_the_first_statements() {
	let ranks = reduce(&[]);
	assert_eq!(ranks.ranks().len(), 0);
	assert_eq!(ranks.reputation(), &[]);
	assert!(ranks.ranks_may_be_outdated());
	assert!(ranks.progress_may_be_outdated());
	assert!(ranks.reputation_may_be_outdated());
}

#[test]
fn a_promotion_changes_one_rank_and_makes_its_progress_unknown() {
	let [rank, progress, reputation] = startup();
	let promoted = reduce(&[
		rank.clone(),
		progress.clone(),
		reputation,
		json!({"event":"Promotion","Combat":4}),
	]);
	let combat = find(&promoted, "Combat");
	assert_eq!(combat.rank, Some(4));
	assert_eq!(combat.name, Some("Expert"));
	assert_eq!(combat.progress_percent, None);
	assert_eq!(combat.progress_source, None);
	let source = combat.rank_source.as_ref().unwrap();
	assert_eq!(
		(source.event.as_str(), source.evidence.sequence),
		("Promotion", 4)
	);
	// Other ranks keep their progress, and the statement is still the Rank.
	assert_eq!(find(&promoted, "Trade").progress_percent, Some(0));
	assert_eq!(sequence(promoted.rank_statement()), Some(1));
	assert!(!promoted.ranks_may_be_outdated());

	// The next Progress settles it.
	let mut later = progress.clone();
	later["Combat"] = json!(3);
	let settled = reduce(&[
		rank.clone(),
		progress.clone(),
		json!({"event":"Promotion","Combat":4}),
		later,
	]);
	assert_eq!(find(&settled, "Combat").progress_percent, Some(3));
	assert_eq!(find(&settled, "Combat").rank, Some(4));

	// A later Rank that agrees with the promotion keeps the unknown progress.
	let mut next = rank;
	next["Combat"] = json!(4);
	let restarted = reduce(&[
		startup()[0].clone(),
		progress,
		json!({"event":"Promotion","Combat":4}),
		next,
	]);
	assert_eq!(find(&restarted, "Combat").progress_percent, None);
	assert_eq!(find(&restarted, "Trade").progress_percent, Some(0));
}

#[test]
fn a_rank_that_changed_without_a_promotion_drops_the_old_progress() {
	let [rank, progress, _] = startup();
	let mut next = rank.clone();
	next["Empire"] = json!(5);
	next.as_object_mut().unwrap().remove("CQC");
	let ranks = reduce(&[rank, progress, next]);
	let empire = find(&ranks, "Empire");
	assert_eq!((empire.rank, empire.progress_percent), (Some(5), None));
	assert_eq!(find(&ranks, "Combat").progress_percent, Some(40));
	// A complete statement without a rank removes it.
	assert!(ranks.ranks().all(|row| row.kind != "CQC"));
}

#[test]
fn progress_is_a_complete_statement_and_may_come_without_a_rank() {
	let ranks = reduce(&[json!({"event":"Progress","Combat":10})]);
	let combat = find(&ranks, "Combat");
	assert_eq!((combat.rank, combat.progress_percent), (None, Some(10)));
	assert_eq!(combat.name, None);
	assert!(ranks.ranks_may_be_outdated());
	assert!(!ranks.progress_may_be_outdated());

	let [rank, progress, _] = startup();
	let ranks = reduce(&[rank, progress, json!({"event":"Progress","Combat":41})]);
	assert_eq!(find(&ranks, "Combat").progress_percent, Some(41));
	// Left out of the latest Progress: unknown, not zero.
	assert_eq!(find(&ranks, "Trade").progress_percent, None);
	assert_eq!(find(&ranks, "Trade").progress_source, None);
	assert_eq!(find(&ranks, "Trade").rank, Some(5));
}

#[test]
fn missed_records_mark_only_the_statements_they_precede_until_the_next_one() {
	let [rank, progress, reputation] = startup();
	let ranks = reduce(&[
		rank.clone(),
		progress.clone(),
		reputation.clone(),
		Value::Null,
	]);
	assert!(ranks.ranks_may_be_outdated());
	assert!(ranks.progress_may_be_outdated());
	assert!(ranks.reputation_may_be_outdated());
	assert_eq!(ranks.omissions().unreadable_lines, 1);
	// Known amounts stay; the flag says they may be outdated.
	assert_eq!(find(&ranks, "Combat").rank, Some(3));

	let ranks = reduce(&[
		rank.clone(),
		Value::Null,
		progress.clone(),
		reputation.clone(),
	]);
	assert!(ranks.ranks_may_be_outdated());
	assert!(!ranks.progress_may_be_outdated());
	assert!(!ranks.reputation_may_be_outdated());

	// A promotion is no complete statement, so it settles nothing.
	let ranks = reduce(&[
		rank.clone(),
		Value::Null,
		json!({"event":"Promotion","Trade":6}),
	]);
	assert!(ranks.ranks_may_be_outdated());
	let ranks = reduce(&[Value::Null, rank, progress, reputation]);
	assert!(!ranks.ranks_may_be_outdated());
	assert_eq!(ranks.omissions().unreadable_lines, 1);
}

#[test]
fn malformed_statements_change_nothing_and_mark_the_answer() {
	let [rank, progress, reputation] = startup();
	let good = reduce(&[rank.clone(), progress.clone(), reputation.clone()]);
	for bad in [
		json!({"event":"Rank","Combat":-1}),
		json!({"event":"Rank","Combat":1.5}),
		json!({"event":"Rank","Combat":"3"}),
		json!({"event":"Rank"}),
		json!({"event":"Rank","Combat Rank":3}),
		json!({"event":"Rank","ThisNameIsLongerThanThirtyTwoBytes":3}),
		json!({"event":"Progress","Combat":101}),
		json!({"event":"Progress","Combat":null}),
		json!({"event":"Promotion"}),
		json!({"event":"Promotion","Combat":"4"}),
		json!({"event":"Reputation","Empire":100.5}),
		json!({"event":"Reputation","Empire":"friendly"}),
		json!({"Combat":3}),
	] {
		let ranks = reduce(&[
			rank.clone(),
			progress.clone(),
			reputation.clone(),
			bad.clone(),
		]);
		assert_eq!(
			ranks.ranks().collect::<Vec<_>>(),
			good.ranks().collect::<Vec<_>>(),
			"{bad}"
		);
		assert_eq!(ranks.reputation(), good.reputation(), "{bad}");
		let omissions = ranks.omissions();
		assert_eq!(
			omissions.invalid_events + omissions.unreadable_lines,
			1,
			"{bad}"
		);
		assert!(ranks.ranks_may_be_outdated(), "{bad}");
	}
}

#[test]
fn statements_longer_than_the_bound_are_refused_as_a_whole() {
	let limits = Limits { fields: 2 };
	let ranks = reduce_with(
		limits,
		&[json!({"event":"Rank","Combat":1,"Trade":2,"Explore":3})],
	);
	assert_eq!(ranks.ranks().len(), 0);
	assert_eq!(ranks.omissions().invalid_events, 1);
	let ranks = reduce_with(
		limits,
		&[
			json!({"event":"Rank","Combat":1,"Trade":2}),
			json!({"event":"Promotion","Explore":3}),
		],
	);
	assert_eq!(ranks.ranks().len(), 2);
	assert!(ranks.ranks().all(|row| row.kind != "Explore"));
	assert_eq!(ranks.omissions().invalid_events, 1);
	let ranks = reduce_with(
		limits,
		&[
			json!({"event":"Rank","Combat":1,"Trade":2}),
			json!({"event":"Progress","Combat":1,"Explore":3}),
		],
	);
	// The rank without progress and the progress without rank don't fit.
	assert_eq!(ranks.omissions().invalid_events, 1);
	assert_eq!(find(&ranks, "Combat").progress_percent, None);
	assert!(ranks.ranks().all(|row| row.kind != "Explore"));
	assert_eq!(ranks.limits(), limits);
}

#[test]
fn a_commander_reset_clears_everything() {
	let [rank, progress, reputation] = startup();
	for reset in ["ClearSavedGame", "NewCommander"] {
		let ranks = reduce(&[
			rank.clone(),
			progress.clone(),
			reputation.clone(),
			Value::Null,
			json!({"event":reset,"Name":"Synthetic"}),
		]);
		assert_eq!(ranks, Ranks::default(), "{reset}");
	}
}

#[test]
fn other_events_change_nothing() {
	let good = reduce(&startup());
	let mut after = good.clone();
	for kind in ["PowerplayRank", "EngineerProgress", "Missions", "Docked"] {
		after.apply(&json!({"event":kind,"Combat":9}), 10);
	}
	assert_eq!(after, good);
}

#[test]
fn applying_one_by_one_equals_a_replay_of_the_same_journal() {
	let [rank, progress, reputation] = startup();
	let journal = [
		rank,
		progress,
		reputation,
		json!({"event":"Promotion","Federation":15}),
		Value::Null,
		json!({"event":"Progress","Combat":41}),
		json!({"event":"Rank","Combat":3,"Federation":15}),
	];
	let replayed = reduce(&journal);
	let mut incremental = Ranks::default();
	for (prefix, event) in journal.iter().enumerate() {
		incremental = {
			let mut state = reduce(&journal[..prefix]);
			assert_eq!(state, incremental);
			let sequence = u64::try_from(prefix).unwrap() + 1;
			if event.is_null() {
				state.unreadable_line(sequence);
			} else {
				let mut event = event.clone();
				event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
				state.apply(&event, sequence);
			}
			state
		};
	}
	assert_eq!(incremental, replayed);
	assert_eq!(find(&replayed, "Federation").rank, Some(15));
	assert_eq!(find(&replayed, "Federation").progress_percent, None);
	assert_eq!(find(&replayed, "Combat").progress_percent, Some(41));
}
