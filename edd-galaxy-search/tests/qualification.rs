#![cfg(unix)]
//! Measures the made-up galaxy of `examples/qualification` with a few samples.
use anyhow::Result;
use edd_galaxy_search::{
	SearchKind,
	qualify::{
		Book, Criteria, Data, End, Environment, Phase, Present, Reason, Record, Run, Verdict,
		classify,
	},
};
use serde_json::json;
use sqlx::{Connection, PgConnection};
use std::time::Duration;

#[path = "../examples/qualification/fixture.rs"]
mod fixture;
#[path = "../examples/qualification/report.rs"]
mod report;
#[path = "../examples/qualification/run.rs"]
mod run;

/// More than the API gives a search, because test machines can be slow.
const TIME: Duration = Duration::from_secs(20);

fn criteria() -> Criteria {
	Criteria {
		max_latency_ms: 20_000.0,
		max_statements: 10,
		max_blocks: 100_000,
		// What 10 samples without a miss can prove.
		min_share_within: 0.7,
		confidence: 0.95,
		min_samples: 10,
		min_clients: 4,
		max_evidence_age_hours: 1,
		max_environment_age_minutes: 60,
		max_size_change: 1.2,
	}
}

/// The revision of a kind, and what each of its cases costs: statements, shells and
/// searches. If a change to a search alters these numbers, raise its number in
/// `SearchKind::strategy_revision` too, because evidence from before is void then.
const COSTS: [(&str, u32, [u32; 3]); 20] = [
	("systems", 2, [3, 1, 1]),
	("systems", 2, [6, 4, 1]),
	("systems", 2, [7, 5, 1]),
	("bodies", 2, [4, 2, 1]),
	("bodies", 2, [12, 10, 1]),
	("bodies", 2, [12, 10, 1]),
	("bodies", 2, [3, 1, 1]),
	("bodies", 2, [13, 10, 1]),
	("bodies", 2, [7, 5, 1]),
	("systems", 2, [4, 2, 1]),
	("stations", 1, [4, 2, 1]),
	("markets", 1, [3, 0, 1]),
	("trades", 1, [5, 2, 1]),
	("hotspots", 1, [5, 2, 2]),
	("hotspots", 1, [16, 4, 11]),
	("materials", 1, [56, 54, 11]),
	("carrier-materials", 1, [3, 0, 1]),
	("changes", 1, [7, 5, 1]),
	("colonies", 1, [22, 6, 1]),
	("opportunities", 1, [9, 5, 1]),
];

fn costs(record: &Record) -> [u32; 3] {
	let warm = || record.samples.iter().filter(|s| s.phase == Phase::Warm);
	[
		warm().map(|sample| sample.statements).max(),
		warm().map(|sample| sample.shells).max(),
		warm().map(|sample| sample.searches).max(),
	]
	.map(Option::unwrap_or_default)
}

fn shown(run: &Run) -> Vec<Reason> {
	run.records
		.iter()
		.map(|record| report::samples_alone(run, record, &criteria()).reason)
		.collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn measurements_tell_quick_searches_from_expensive_ones() -> Result<()> {
	let fixture = fixture::Fixture::new().await?;
	let mut plan = fixture::plan(10)?;
	plan.clients = 4;
	let options = fixture.database.options();
	let mut run = run::measure(&plan, &criteria(), options.clone(), Data::Synthetic, TIME).await?;
	assert_eq!(run.search_time_ms, 20_000);
	run.search_time_ms = 4000;

	let found: Vec<_> = run
		.records
		.iter()
		.map(|record| {
			let kind = record.question.kind.name();
			(kind, record.strategy_revision, costs(record))
		})
		.collect();
	assert_eq!(found, COSTS);
	for ((kind, revision, [statements, ..]), reason) in COSTS.into_iter().zip(shown(&run)) {
		assert_eq!(kind.parse::<SearchKind>()?.strategy_revision(), revision);
		let expected = if statements > 10 {
			Reason::TooManyStatements
		} else {
			Reason::Measured
		};
		assert_eq!(reason, expected, "{kind}");
	}
	for record in &run.records {
		assert_eq!(record.samples.len(), 30, "10 of each phase");
		for sample in &record.samples {
			assert_eq!(sample.end, End::Complete);
			assert!(sample.blocks > Some(0), "{sample:?}");
		}
		assert!(!record.access.is_empty());
	}
	let nearby = |at: usize| run.records[at].systems_nearby;
	assert!(nearby(0).fewest > 50 * nearby(1).most && nearby(1).most > 0);
	assert_eq!(nearby(2).most, 0);

	// It is all made up, so it proves nothing for whoever asks.
	let book = Book {
		runs: vec![run.clone()],
		..Book::default()
	};
	let present = Present {
		at: run.measured_at,
		environment: Some(&run.environment),
	};
	let body = json!({"center": [0, 0, 0], "limit": 20}).to_string();
	let decision = classify("systems", body.as_bytes(), &book, &criteria(), present);
	assert_eq!(decision.verdict, Verdict::InsufficientEvidence);
	assert_eq!(decision.reason, Reason::SyntheticData);
	let text = report::write(&book, &criteria(), present)?;
	assert_eq!(
		text.matches("insufficient evidence: synthetic data")
			.count(),
		60
	);

	// Without time a search answers at once, and that is no success.
	plan.cases.truncate(1);
	let hasty = run::measure(&plan, &criteria(), options, Data::Synthetic, Duration::ZERO).await?;
	let partial = Run {
		search_time_ms: 4000,
		..hasty
	};
	assert!(
		partial.records[0]
			.samples
			.iter()
			.all(|sample| sample.end == End::Partial)
	);
	assert_eq!(shown(&partial), [Reason::Unfinished]);

	changes_show(&fixture, &plan, run).await
}

/// Changes the database after a run and looks at it again.
async fn changes_show(fixture: &fixture::Fixture, plan: &run::Plan, run: Run) -> Result<()> {
	let options = fixture.database.options();
	// Nobody measures while others use the server, whose buffers it would empty.
	let mut db = fixture.database.connect().await?;
	let refused = run::measure(plan, &criteria(), options.clone(), Data::Synthetic, TIME).await;
	assert!(refused.is_err_and(|error| error.to_string().contains("others use this server")));

	// The database says itself when it is not as it was.
	let mut same = PgConnection::connect_with(&run::as_reader(options.clone())).await?;
	let now = Environment::read(&mut same, "fixture").await?;
	assert_eq!(run.environment.difference(&now, 1.0), None);
	let now = Environment::read(&mut db, "fixture").await?;
	assert_eq!(
		run.environment.difference(&now, 1.0),
		Some(Reason::SettingsChanged),
		"this session has another work_mem"
	);
	sqlx::raw_sql(include_str!("../sql/body_value_best.sql"))
		.execute(&mut db)
		.await?;
	let now = Environment::read(&mut same, "fixture").await?;
	assert_eq!(
		run.environment.difference(&now, 1.0),
		Some(Reason::SchemaChanged),
		"installing the optional ranking index invalidates earlier measurements"
	);
	sqlx::raw_sql("DROP INDEX galaxy.body_value_best; DROP INDEX galaxy.system_cell")
		.execute(&mut db)
		.await?;

	// Measuring again shows the other plan.
	same.close().await?;
	db.close().await?;
	let again = run::measure(plan, &criteria(), options, Data::Synthetic, TIME).await?;
	let access = |run: &Run| run.records[0].access.clone();
	assert!(access(&run).contains("system_cell"));
	assert!(access(&again).contains("system (whole)"));
	let book = Book {
		runs: vec![run, again],
		..Book::default()
	};
	let environment = book.runs[0].environment.clone();
	let present = Present {
		at: environment.read_at,
		environment: Some(&environment),
	};
	let text = report::write(&book, &criteria(), present)?;
	assert!(text.contains("other plans or strategies"), "{text}");
	Ok(())
}
