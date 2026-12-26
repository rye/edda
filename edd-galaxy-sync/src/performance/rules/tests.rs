use super::{
	super::{
		activity::{LockWait, Stalls, Transaction},
		statements::{Counters, Statement},
	},
	statements::blocks,
	*,
};

const KEY: Key = Key {
	query_id: 42,
	toplevel: true,
};

fn statement(calls: i64, total_ms: f64, max_ms: Option<f64>) -> Statement {
	Statement {
		key: KEY,
		counters: Counters {
			calls,
			total_ms,
			..Counters::default()
		},
		max_ms,
		longest_running_ms: None,
		executing_ms: 0.,
		still_running: false,
		running_samples: 0,
		lock_wait_samples: 0,
	}
}

struct Case {
	window: Window,
	activity: Activity,
	known: HashMap<i64, Known>,
	history: HashMap<Key, History>,
	catalog: Catalog,
	storage: Storage,
	io_timing: bool,
}

impl Case {
	fn new() -> Self {
		Self {
			window: Window::default(),
			activity: Activity::default(),
			known: HashMap::from([(
				KEY.query_id,
				Known {
					components: vec!["edd-fixture".into()],
					..Known::default()
				},
			)]),
			history: HashMap::new(),
			catalog: Catalog::default(),
			storage: Storage::default(),
			io_timing: true,
		}
	}

	fn with(statement: Statement) -> Self {
		let mut case = Self::new();
		case.window.total_ms = statement.counters.total_ms;
		case.window.statements = vec![statement];
		case
	}

	fn findings(&self) -> Vec<Finding> {
		evaluate(&Facts {
			now: now(),
			window: &self.window,
			activity: &self.activity,
			known: &self.known,
			history: &self.history,
			catalog: &self.catalog,
			storage: &self.storage,
			block_bytes: 8192.,
			io_timing: self.io_timing,
		})
	}

	fn rule(&self, rule: &str) -> Option<Finding> {
		self.findings()
			.into_iter()
			.find(|finding| finding.rule == rule)
	}
}

fn now() -> DateTime<Utc> {
	DateTime::from_timestamp(1_700_000_000, 0).unwrap()
}

#[test]
fn top_total_time_needs_a_busy_window_and_a_large_share() {
	let mut case = Case::with(statement(10, 15_000., None));
	case.window.total_ms = 50_000.;
	let finding = case.rule("top_total_time").unwrap();
	assert_eq!(finding.severity, Severity::Info);
	assert_eq!(finding.evidence["share"], json!(0.3));
	assert_eq!(finding.evidence["query_id"], json!("42"));
	case.window.total_ms = 151_000.;
	assert!(case.rule("top_total_time").is_none());
	// A large share of an almost idle window.
	case.window.total_ms = 29_000.;
	assert!(case.rule("top_total_time").is_none());
	// Nested time is already part of the caller's.
	case.window.total_ms = 50_000.;
	case.window.statements[0].key.toplevel = false;
	assert!(case.rule("top_total_time").is_none());
}

#[test]
fn slow_statement_fires_on_the_mean_or_on_the_maximum_alone() {
	let mean = Case::with(statement(3, 3_000., None));
	assert_eq!(
		mean.rule("slow_statement").unwrap().severity,
		Severity::Warning
	);
	assert!(
		Case::with(statement(2, 2_000., Some(1_500.)))
			.rule("slow_statement")
			.is_none()
	);
	let critical = Case::with(statement(3, 90_000., None));
	assert_eq!(
		critical.rule("slow_statement").unwrap().severity,
		Severity::Critical
	);
	// 7 ms on average, with one 25-second stall.
	let stall = Case::with(statement(10_000, 70_000., Some(25_000.)))
		.rule("slow_statement")
		.unwrap();
	assert_eq!(stall.severity, Severity::Warning);
	assert_eq!(stall.evidence["mean_ms"], json!(7.0));
	assert_eq!(stall.evidence["max_ms"], json!(25_000.0));
	assert!(stall.explanation.contains("7.0 ms on average"));
	assert!(stall.suggestion.starts_with("Most calls are fast"));
	let once = Case::with(statement(1, 18_000., Some(18_000.)))
		.rule("slow_statement")
		.unwrap();
	assert!(once.suggestion.starts_with("Too few calls"));
	assert!(
		Case::with(statement(10_000, 70_000., Some(9_000.)))
			.rule("slow_statement")
			.is_none()
	);
}

#[test]
fn read_time_decides_the_suggestion() {
	let mut case = Case::with(statement(4, 8_000., None));
	case.window.total_ms = 40_000.;
	case.window.statements[0].counters.shared_read = 4_000;
	case.window.statements[0].counters.read_ms = 7_600.;
	for rule in ["slow_statement", "top_total_time"] {
		let finding = case.rule(rule).unwrap();
		assert_eq!(finding.evidence["read_blocks_per_call"], json!(1000.0));
		assert_eq!(finding.evidence["read_ms_per_call"], json!(1900.0));
		assert_eq!(finding.evidence["read_share"], json!(0.95));
		assert!(finding.suggestion.contains("touch fewer blocks"));
	}
	case.window.statements[0].counters.read_ms = 100.;
	let finding = case.rule("slow_statement").unwrap();
	assert!(finding.suggestion.contains("not the main cost"));
	// Without timing, zero read time says nothing.
	case.io_timing = false;
	case.window.statements[0].counters.read_ms = 0.;
	let finding = case.rule("slow_statement").unwrap();
	assert_eq!(finding.evidence["read_share"], Value::Null);
	assert!(finding.suggestion.contains("track_io_timing"));
}

#[test]
fn ad_hoc_sessions_are_labeled_and_never_exceed_info() {
	let mut case = Case::with(statement(3, 900_000., Some(400_000.)));
	case.known.get_mut(&42).unwrap().components = vec!["psql".into()];
	let finding = case.rule("slow_statement").unwrap();
	assert_eq!(finding.severity, Severity::Info);
	assert_eq!(finding.evidence["ad_hoc"], json!(true));
	assert!(finding.explanation.contains("ad hoc session (psql)"));
	// Nobody was seen running it.
	case.known.clear();
	assert_eq!(
		case.rule("slow_statement").unwrap().severity,
		Severity::Info
	);
	// An Eddington process runs the same statement.
	case.known.insert(
		42,
		Known {
			components: vec!["edd-fixture".into(), "psql".into()],
			..Known::default()
		},
	);
	let finding = case.rule("slow_statement").unwrap();
	assert_eq!(finding.severity, Severity::Critical);
	assert!(finding.explanation.ends_with("Run by edd-fixture."));
	// This time only someone's shell did.
	let seen = case.activity.queries.entry(42).or_default();
	seen.components.insert("psql".into(), 2);
	assert_eq!(
		case.rule("slow_statement").unwrap().severity,
		Severity::Info
	);
	let seen = case.activity.queries.entry(42).or_default();
	seen.components.insert("edd-fixture".into(), 1);
	let finding = case.rule("slow_statement").unwrap();
	assert_eq!(finding.severity, Severity::Critical);
	assert_eq!(
		finding.evidence["components"],
		json!(["psql", "edd-fixture"])
	);
}

#[test]
fn the_collectors_own_statements_are_never_findings() {
	let mut case = Case::with(statement(3, 900_000., Some(400_000.)));
	case.known.get_mut(&42).unwrap().collector = true;
	assert!(case.findings().is_empty());
}

#[test]
fn waiting_for_an_advisory_lock_is_only_a_share_of_the_load() {
	let mut case = Case::with(statement(20, 900_000., Some(400_000.)));
	case.history.insert(
		KEY,
		History {
			windows: 500,
			median_ms: 1.,
		},
	);
	assert!(case.rule("slow_statement").is_some());
	assert!(case.rule("regression").is_some());
	case.known.get_mut(&42).unwrap().advisory_lock = true;
	let findings = case.findings();
	assert_eq!(findings.len(), 1);
	assert_eq!(findings[0].rule, "top_total_time");
	assert!(
		findings[0]
			.explanation
			.contains("waiting for other sessions")
	);
	assert!(findings[0].suggestion.contains("lock_wait"));
	// Waits are still reported with the session that blocks.
	case.activity.lock_waits.insert(
		("edd-fixture".into(), "edd-other".into()),
		LockWait {
			samples: 2,
			longest_ms: 20_000.,
			query_id: Some(KEY.query_id),
			blocking_query_id: None,
		},
	);
	assert!(case.rule("lock_wait").is_some());
}

#[test]
fn only_a_bare_advisory_lock_call_counts_as_one() {
	for text in [
		"SELECT pg_advisory_lock($1)",
		"select pg_catalog.pg_advisory_xact_lock(?);",
		" SELECT pg_advisory_xact_lock_shared($1, $2) ",
		"SELECT\n\tpg_advisory_lock_shared ( $1 )",
	] {
		assert!(only_locks(text), "{text}");
	}
	for text in [
		"SELECT pg_try_advisory_lock($1)",
		"SELECT pg_advisory_unlock($1)",
		"SELECT pg_advisory_xact_lock($1) FROM galaxy.system",
		"SELECT pg_advisory_xact_lock($1), count(*) FROM galaxy.system",
		"SELECT pg_advisory_xact_lock((SELECT max(address) FROM galaxy.system))",
		"SELECT count(*), pg_advisory_xact_lock($1)",
		"WITH l AS (SELECT pg_advisory_xact_lock($1)) SELECT FROM l",
		"SELECT address FROM galaxy.system",
		"",
	] {
		assert!(!only_locks(text), "{text}");
	}
}

#[test]
fn incomplete_statement_compares_with_completed_calls() {
	let mut case = Case::with(statement(0, 0., None));
	case.window.statements[0].executing_ms = 40_000.;
	let finding = case.rule("incomplete_statement").unwrap();
	assert!(
		finding
			.explanation
			.contains("No completed call was recorded in the window; it was probably canceled.")
	);
	// The last sample of a ten-second timeout.
	case.window.statements[0].executing_ms = 5_000.;
	assert!(case.rule("incomplete_statement").is_some());
	case.window.statements[0].executing_ms = 4_999.;
	assert!(case.rule("incomplete_statement").is_none());
	// An ordinary call that crosses the window's end is judged in the next one.
	case.window.statements[0].still_running = true;
	case.window.statements[0].executing_ms = 29_999.;
	assert!(case.rule("incomplete_statement").is_none());
	case.window.statements[0].executing_ms = 30_000.;
	let open = case.rule("incomplete_statement").unwrap();
	assert_eq!(open.severity, Severity::Info);
	assert!(
		open.explanation
			.contains("still running when the window ended")
	);
	// A completed call of similar length explains the observation.
	let mut case = Case::with(statement(1, 35_000., Some(35_000.)));
	case.window.statements[0].executing_ms = 40_000.;
	assert!(case.rule("incomplete_statement").is_none());
	// Without a proven maximum, the total still bounds every call.
	let mut case = Case::with(statement(100, 500., None));
	case.window.statements[0].executing_ms = 40_000.;
	assert!(case.rule("incomplete_statement").is_some());
}

#[test]
fn regression_needs_calls_history_and_a_real_slowdown() {
	let mut case = Case::with(statement(20, 2_000., None));
	let mut check = |windows, median_ms| {
		case.history.insert(KEY, History { windows, median_ms });
		case.rule("regression")
	};
	let finding = check(12, 50.).unwrap();
	assert_eq!(finding.severity, Severity::Warning);
	assert_eq!(finding.evidence["usual_mean_ms"], json!(50.0));
	assert!(check(11, 50.).is_none());
	assert!(check(12, 51.).is_none());
	case.window.statements[0] = statement(19, 1_900., None);
	assert!(case.rule("regression").is_none());
	// Ten times slower, but only by a few milliseconds.
	case.window.statements[0] = statement(1_000, 10_000., None);
	case.history.insert(
		KEY,
		History {
			windows: 500,
			median_ms: 1.,
		},
	);
	assert!(case.rule("regression").is_none());
	case.window.statements[0] = statement(20, 40_000., None);
	assert_eq!(
		case.rule("regression").unwrap().severity,
		Severity::Critical
	);
}

#[test]
fn temp_spill_needs_a_sizable_write() {
	let mut case = Case::with(statement(1, 10., None));
	case.window.statements[0].counters.temp_written = 8192;
	let finding = case.rule("temp_spill").unwrap();
	assert!(finding.explanation.contains("64 MiB"));
	case.window.statements[0].counters.temp_written = 8191;
	assert!(case.rule("temp_spill").is_none());
}

fn table() -> Table {
	Table {
		name: "s.t".into(),
		bytes: 200 * 1024 * 1024,
		live_rows: 1_000_000,
		analyzed: true,
		..Table::default()
	}
}

fn table_rule(rule: &str, table: Table) -> Option<Finding> {
	let mut case = Case::new();
	case.catalog.tables.push(table);
	case.rule(rule)
}

#[test]
fn sequential_scan_names_planned_statements() {
	let scanned = Table {
		scans: 2,
		scanned_rows: 2_000_000,
		planned_by: vec![-9],
		..table()
	};
	let finding = table_rule("sequential_scan", scanned.clone()).unwrap();
	assert_eq!(finding.evidence["query_ids"], json!(["-9"]));
	let small = Table {
		bytes: 1,
		live_rows: 999_999,
		..scanned.clone()
	};
	assert!(table_rule("sequential_scan", small).is_none());
	let limited = Table {
		scanned_rows: 99_999,
		..scanned
	};
	assert!(table_rule("sequential_scan", limited).is_none());
	assert!(table_rule("sequential_scan", table()).is_none());
}

#[test]
fn dead_tuples_need_both_count_and_share() {
	let bloated = Table {
		dead_rows: 900_000,
		..table()
	};
	assert!(table_rule("dead_tuples", bloated).is_some());
	let ordinary = Table {
		dead_rows: 200_000,
		..table()
	};
	assert!(table_rule("dead_tuples", ordinary).is_none());
	let tiny = Table {
		dead_rows: 99_999,
		live_rows: 0,
		..table()
	};
	assert!(table_rule("dead_tuples", tiny).is_none());
}

#[test]
fn stale_statistics_cover_changed_and_never_analyzed_tables() {
	let changed = Table {
		modified_rows: 250_000,
		..table()
	};
	assert!(table_rule("stale_statistics", changed).is_some());
	let slightly = Table {
		modified_rows: 249_999,
		..table()
	};
	assert!(table_rule("stale_statistics", slightly).is_none());
	// Many changes matter on a large table before they are a large share.
	let large = |modified_rows| Table {
		modified_rows,
		live_rows: 48_000_000,
		..table()
	};
	assert_eq!(
		table_rule("stale_statistics", large(2_000_000))
			.unwrap()
			.severity,
		Severity::Info
	);
	assert_eq!(
		table_rule("stale_statistics", large(12_000_000))
			.unwrap()
			.severity,
		Severity::Warning
	);
	assert!(table_rule("stale_statistics", large(1_999_999)).is_none());
	let never = Table {
		analyzed: false,
		..table()
	};
	let finding = table_rule("stale_statistics", never).unwrap();
	assert!(finding.explanation.starts_with("No analyze"));
	let small = Table {
		analyzed: false,
		live_rows: 49_999,
		..table()
	};
	assert!(table_rule("stale_statistics", small).is_none());
}

#[test]
fn unused_index_becomes_a_warning_after_a_week() {
	let mut case = Case::new();
	let check = |case: &mut Case, days: Option<i64>| {
		case.catalog.unused = vec![UnusedIndex {
			name: "s.i".into(),
			table: "s.t".into(),
			bytes: UNUSED_INDEX_BYTES,
			watched_since: days.map(|days| now() - chrono::TimeDelta::days(days)),
		}];
		case.rule("unused_index").unwrap()
	};
	let new = check(&mut case, None);
	assert_eq!(new.severity, Severity::Info);
	assert!(new.explanation.contains("less than a day"));
	assert_eq!(check(&mut case, Some(6)).severity, Severity::Info);
	let old = check(&mut case, Some(7));
	assert_eq!(old.severity, Severity::Warning);
	assert!(old.explanation.contains("Watched for 7 days"));
	assert!(old.suggestion.contains("replica"));
	case.catalog.unused.clear();
	assert!(case.rule("unused_index").is_none());
}

#[test]
fn redundant_index_names_the_covering_index() {
	let mut case = Case::new();
	assert!(case.rule("redundant_index").is_none());
	case.catalog.redundant.push(RedundantIndex {
		name: "s.a".into(),
		table: "s.t".into(),
		covered_by: "s.ab".into(),
		bytes: REDUNDANT_INDEX_BYTES,
	});
	let finding = case.rule("redundant_index").unwrap();
	assert_eq!(finding.evidence["covered_by"], json!("s.ab"));
}

#[test]
fn long_transaction_separates_idle_from_working_sessions() {
	let check = |component: &str, longest_ms, longest_idle_ms| {
		let mut case = Case::new();
		case.activity.transactions.insert(
			component.into(),
			Transaction {
				longest_ms,
				longest_idle_ms,
				..Transaction::default()
			},
		);
		case.rule("long_transaction")
	};
	assert!(check("edd-a", 14. * 60_000., 59_000.).is_none());
	let working = check("edd-a", 16. * 60_000., 0.).unwrap();
	assert_eq!(working.severity, Severity::Warning);
	let idle = check("edd-a", 61_000., 60_000.).unwrap();
	assert!(idle.suggestion.starts_with("Commit"));
	let hour = check("edd-a", 61. * 60_000., 60_000.).unwrap();
	assert_eq!(hour.severity, Severity::Critical);
	let manual = check("psql", 61. * 60_000., 60_000.).unwrap();
	assert_eq!(manual.severity, Severity::Info);
}

#[test]
fn lock_wait_severity_follows_the_waiting_component() {
	let check = |waiting: &str, longest_ms| {
		let mut case = Case::new();
		case.activity.lock_waits.insert(
			(waiting.into(), "psql".into()),
			LockWait {
				samples: 2,
				longest_ms,
				query_id: Some(i64::MAX),
				blocking_query_id: None,
			},
		);
		case.rule("lock_wait")
	};
	assert!(check("edd-a", 4_999.).is_none());
	let finding = check("edd-a", 5_000.).unwrap();
	assert_eq!(finding.subject, "edd-a <- psql");
	assert_eq!(finding.evidence["query_id"], json!(i64::MAX.to_string()));
	assert_eq!(
		check("edd-a", 60_000.).unwrap().severity,
		Severity::Critical
	);
	assert_eq!(check("psql", 60_000.).unwrap().severity, Severity::Info);
}

#[test]
fn io_stall_reports_shared_waits_without_naming_a_cause() {
	let mut case = Case::new();
	case.storage = Storage::default()
		.with("checkpoints", 1)
		.with("checkpoint_write_ms", 12_000)
		.with("checkpoint_sync_ms", 3_000)
		.with("wal_writes", 100)
		.with("wal_write_ms", 5_000);
	let mut check = |stalled, longest, component: &str| {
		case.activity.stalls = Stalls {
			samples: 60,
			stalled,
			longest,
			components: [component.to_owned()].into(),
			..Stalls::default()
		};
		case.rule("io_stall")
	};
	assert!(check(1, 1, "edd-a").is_none());
	let finding = check(3, 2, "edd-a").unwrap();
	assert_eq!(finding.severity, Severity::Warning);
	assert_eq!(finding.evidence["wal_write_mean_ms"], json!(50.0));
	for expected in [
		"3 of 60 session samples",
		"2 samples in a row (about 10.0 s)",
		"1 checkpoints in the window; checkpoints spent 12.0 s writing",
		"A WAL write took 50 ms on average",
	] {
		assert!(
			finding.explanation.contains(expected),
			"{}",
			finding.explanation
		);
	}
	assert!(finding.suggestion.contains("database volume"));
	assert_eq!(check(6, 6, "edd-a").unwrap().severity, Severity::Critical);
	assert_eq!(check(6, 6, "psql").unwrap().severity, Severity::Info);
	case.storage = Storage::default();
	let finding = case.rule("io_stall").unwrap();
	assert!(finding.explanation.contains("not measured"));
}

#[test]
fn findings_are_bounded_and_unique_per_subject() {
	let mut case = Case::new();
	for index in 0..200 {
		case.catalog.tables.push(Table {
			name: format!("s.t{index}"),
			dead_rows: 1_000_000 + index,
			..table()
		});
	}
	case.window.statements = vec![
		statement(3, 9_000., None),
		Statement {
			key: Key {
				toplevel: false,
				..KEY
			},
			..statement(3, 6_000., None)
		},
	];
	let findings = case.findings();
	let count = |rule| findings.iter().filter(|f| f.rule == rule).count();
	assert_eq!(count("dead_tuples"), FINDINGS_PER_RULE);
	assert_eq!(count("slow_statement"), 1);
	let slow = findings.iter().find(|f| f.rule == "slow_statement");
	assert_eq!(slow.unwrap().evidence["total_ms"], json!(9000.0));
}

#[test]
fn rare_reads_are_not_written_as_zero() {
	for (per_call, text) in [
		(0., "0"),
		(0.04, "fewer than 0.1"),
		(0.69, "0.7"),
		(9.96, "10.0"),
		(1000., "1000"),
	] {
		assert_eq!(blocks(per_call), text);
	}
}

#[test]
fn every_rule_is_registered_once() {
	let mut names: Vec<_> = [STATEMENT_RULES, ACTIVITY_RULES, CATALOG_RULES].concat();
	names.sort_unstable();
	names.dedup();
	assert_eq!(names.len(), 13);
}
