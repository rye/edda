//! Each way that a search can end, with statements that make it end so.
//!
//! The statements need no tables. Where a search has to run out of time between two
//! of them, building the next one takes as long as the search may.
use super::*;
use crate::near::{Best, Otherwise, Shell, walk, walk_or};
use anyhow::Result;
use edd_test_support::IsolatedPostgres;
use sqlx::{PgConnection, Postgres, QueryBuilder};

const LONG: Duration = Duration::from_secs(60);

fn near(radius_ly: f64, limit: usize) -> Near {
	Near {
		center: [0.0; 3],
		radius_ly,
		limit,
	}
}

/// One row, as far away as the shell goes.
fn row(shell: &Shell) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::new("SELECT 1::float8 AS rank, '{}'::jsonb AS row, ");
	query
		.push_bind(shell.outer)
		.push("::float8 AS distance WHERE true");
	query
}

fn nothing(_: &Shell) -> QueryBuilder<Postgres> {
	QueryBuilder::new(
		"SELECT 1::float8 AS rank, 1::float8 AS distance, '{}'::jsonb AS row WHERE false",
	)
}

fn forever() -> QueryBuilder<Postgres> {
	QueryBuilder::new("SELECT 1 FROM pg_sleep(600) WHERE true")
}

async fn measured(search: impl Future<Output = Result<Found>>, radius: f64) -> Result<Work> {
	let meter = Meter::default();
	meter
		.scope(async {
			match search.await {
				Ok(found) => answered(&found, radius),
				Err(error) => failed(&error.into()),
			}
		})
		.await;
	Ok(meter.work())
}

fn strategies(work: &Work) -> Vec<Strategy> {
	work.strategies.iter().copied().collect()
}

fn extent(rows: usize, radius_share: f64) -> Extent {
	Extent { rows, radius_share }
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn complete_searches_say_how_they_ended() -> Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let db = &mut server.connect().await?;

	let nearest = near(100.0, 1);
	let work = measured(walk(db, &nearest, Best::Nearest, LONG, row), 100.0).await?;
	assert_eq!(work.stop(), Some(Stop::EnoughRows));
	assert!(work.is_complete());
	assert_eq!((work.shells, work.statements, work.searches), (1, 1, 1));
	assert_eq!(
		work.answer,
		Some(extent(1, 0.16)),
		"complete, and it saw 16 of 100"
	);
	assert_eq!(strategies(&work), [Strategy::Walk]);
	assert!(work.statement_time > Duration::ZERO);
	assert_eq!(work.pool_wait, None, "nobody waited for a connection");

	let work = measured(walk(db, &nearest, Best::Ranked, LONG, row), 100.0).await?;
	assert_eq!(work.stop(), Some(Stop::RadiusCovered));
	assert!(work.shells > 1, "a ranked search sees every shell");
	assert_eq!(work.shells, work.statements);
	assert_eq!(work.answer, Some(extent(1, 1.0)));
	server.stop().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn fast_statements_can_still_leave_a_search_unfinished() -> Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let db = &mut server.connect().await?;
	let time = Duration::from_millis(1500);
	for (statement, rows) in [(row as fn(&Shell) -> _, 1), (nothing, 0)] {
		let wide = near(100.0, 5);
		let slow_to_build = move |shell: &Shell| {
			std::thread::sleep(time);
			statement(shell)
		};
		let start = Instant::now();
		let work = measured(walk(db, &wide, Best::Nearest, time, slow_to_build), 100.0).await?;
		assert!(start.elapsed() >= time);
		assert_eq!(work.stop(), Some(Stop::BudgetExhausted));
		assert!(!work.is_complete());
		assert_eq!((work.shells, work.statements), (1, 1));
		assert_eq!(work.answer, Some(extent(rows, 0.16)));
		assert!(
			work.statement_time < time,
			"no statement took as long as the search"
		);
	}
	// Without any time, no statement is sent at all.
	let wide = near(100.0, 5);
	let work = measured(walk(db, &wide, Best::Nearest, Duration::ZERO, row), 100.0).await?;
	assert_eq!(work.stop(), Some(Stop::BudgetExhausted));
	assert_eq!((work.shells, work.statements), (0, 0));
	assert_eq!(work.answer, Some(extent(0, 0.0)));
	server.stop().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn another_strategy_can_save_a_search() -> Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let db = &mut server.connect().await?;
	let time = Duration::from_millis(2000);
	let wide = near(100.0, 5);
	let slow_to_build = |shell: &Shell| {
		if shell.inner < 1.0 && shell.outer < 99.0 {
			std::thread::sleep(time / 2);
		}
		row(shell)
	};
	let few = || Otherwise::Few(QueryBuilder::new("SELECT 1::bigint WHERE true"));
	let whole = || Otherwise::Whole(row(&Shell::whole(&wide)));
	for (otherwise, strategy, statements) in [
		(few(), Strategy::Few, 3),
		(whole(), Strategy::WholeAfterWalk, 2),
	] {
		let search = walk_or(
			db,
			&wide,
			Best::Nearest,
			time,
			Some(otherwise),
			slow_to_build,
		);
		let work = measured(search, 100.0).await?;
		assert_eq!(work.stop(), Some(Stop::WholeRadius));
		assert!(work.is_complete());
		assert_eq!(strategies(&work), [Strategy::Walk, strategy]);
		assert_eq!((work.shells, work.statements), (1, statements));
		assert_eq!(work.searches, 1, "one search, whatever it tried");
		assert_eq!(work.answer, Some(extent(1, 1.0)));
	}

	let search = walk_or(db, &wide, Best::Ranked, LONG, Some(whole()), row);
	let work = measured(search, 100.0).await?;
	assert_eq!(strategies(&work), [Strategy::WholeFirst]);
	assert_eq!((work.shells, work.stop()), (0, Some(Stop::WholeRadius)));

	// The first way runs out of time and the walk after it answers.
	let slow = Otherwise::Whole(forever());
	let search = walk_or(db, &wide, Best::Ranked, time, Some(slow), row);
	let work = measured(search, 100.0).await?;
	assert_eq!(strategies(&work), [Strategy::WholeFirst, Strategy::Walk]);
	assert_eq!(work.stop(), Some(Stop::RadiusCovered));
	assert!(work.is_complete());

	// Neither has the time.
	let slow = Otherwise::Whole(forever());
	let time = Duration::from_millis(400);
	let search = walk_or(db, &wide, Best::Nearest, time, Some(slow), |_| forever());
	let work = measured(search, 100.0).await?;
	assert_eq!(work.stop(), Some(Stop::StatementTimeout));
	assert_eq!((work.searches, work.incomplete_searches), (1, 1));
	server.stop().await
}

/// Cancels the statement of another session as soon as it runs.
async fn cancel(db: &mut PgConnection, process: i32) -> Result<()> {
	loop {
		let canceled: Option<bool> = sqlx::query_scalar(
			"SELECT pg_cancel_backend(pid) FROM pg_stat_activity
			WHERE pid = $1 AND state = 'active' AND query LIKE '%pg_sleep%'",
		)
		.bind(process)
		.fetch_optional(&mut *db)
		.await?;
		if canceled == Some(true) {
			return Ok(());
		}
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_cancellation_is_not_a_timeout() -> Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let db = &mut server.connect().await?;
	let wide = near(100.0, 5);
	let slow = |_: &Shell| forever();

	let time = Duration::from_millis(100);
	let work = measured(walk(db, &wide, Best::Nearest, time, slow), 100.0).await?;
	assert_eq!(work.stop(), Some(Stop::StatementTimeout));

	let process: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut *db)
		.await?;
	let mut other = server.connect().await?;
	let (work, canceled) = tokio::join!(
		measured(walk(db, &wide, Best::Nearest, LONG, slow), 100.0),
		cancel(&mut other, process)
	);
	canceled?;
	let work = work?;
	assert_eq!(work.stop(), Some(Stop::StatementCanceled));
	assert_eq!(
		work.answer,
		Some(extent(0, 0.0)),
		"the search answers as it always did"
	);

	// The same for a statement whose failure the caller sees.
	sqlx::query("SET statement_timeout = '20ms'")
		.execute(&mut *db)
		.await?;
	for (sql, stop) in [
		("SELECT pg_sleep(600)", Stop::StatementTimeout),
		("SELECT missing", Stop::UnexpectedError),
	] {
		let error = sqlx::query(sql).execute(&mut *db).await.unwrap_err();
		let meter = Meter::default();
		meter.scope(async { failed(&error.into()) }).await;
		assert_eq!(meter.work().failure(), Some(stop));
	}
	server.stop().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_request_that_is_dropped_keeps_what_it_did() -> Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let db = &mut server.connect().await?;
	let wide = near(100.0, 5);
	let meter = Meter::default();
	let limit = Duration::from_millis(300);
	let search = walk(db, &wide, Best::Nearest, LONG, |shell| {
		if shell.inner > 0.0 {
			forever()
		} else {
			row(shell)
		}
	});
	let ended = tokio::time::timeout(limit, meter.scope(search)).await;
	ended.unwrap_err();
	let work = meter.work();
	assert_eq!((work.shells, work.statements, work.searches), (2, 2, 0));
	assert!(work.statement_time > Duration::from_millis(100));
	assert_eq!(work.answer, None);
	server.stop().await
}

#[tokio::test]
async fn failures_have_a_cause() {
	for (error, stop) in [
		(sqlx::Error::PoolTimedOut.into(), Some(Stop::PoolTimeout)),
		(sqlx::Error::PoolClosed.into(), Some(Stop::UnexpectedError)),
		(crate::refuse("unknown system").into(), None),
	] {
		let meter = Meter::default();
		meter.scope(async { failed(&error) }).await;
		assert_eq!(meter.work().failure(), stop, "{error:?}");
	}
	// Nothing is measured without a meter, and nothing breaks.
	shell();
	drop(statement());
	finished(true);
	deadline();
}

#[tokio::test]
async fn one_unfinished_part_makes_the_answer_partial() {
	let meter = Meter::default();
	meter
		.scope(async {
			stopped(Stop::RadiusCovered);
			finished(true);
			skipped();
			stopped(Stop::StatementTimeout);
			finished(false);
			stopped(Stop::EnoughRows);
			finished(true);
		})
		.await;
	let work = meter.work();
	assert_eq!((work.searches, work.incomplete_searches), (4, 2));
	assert_eq!(work.stop(), Some(Stop::BudgetExhausted));
}
