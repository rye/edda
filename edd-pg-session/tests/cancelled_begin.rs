//! A `BEGIN` that is canceled leaves no transaction open.

#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edd_test_support::IsolatedPostgres;
use sqlx::{Connection, postgres::PgPoolOptions};
use std::{pin::pin, process::Command, task};

fn signal(name: &str, process: i32) -> Result<()> {
	let status = Command::new("kill")
		.args(["-s", name, &process.to_string()])
		.status()?;
	ensure!(status.success(), "kill -s {name} {process}: {status}");
	Ok(())
}

/// A caller can give up on `begin()` at any time, for example at a timeout. The
/// pool must not hand out the connection with that transaction still open: its
/// `now()` would stand still, and what later callers write would never commit.
#[tokio::test]
#[ignore = "explicit owned PostgreSQL cancelled BEGIN proof"]
async fn a_cancelled_begin_leaves_no_transaction_open() -> Result<()> {
	let mut cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let pool = PgPoolOptions::new()
		.max_connections(1)
		.connect_with(database.options())
		.await?;
	let mut connection = pool.acquire().await?;
	let backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut *connection)
		.await?;
	{
		let mut begin = pin!(connection.begin());
		// One poll sends BEGIN and then waits for the answer, which a stopped
		// server cannot give yet.
		signal("STOP", backend)?;
		let answer = begin
			.as_mut()
			.poll(&mut task::Context::from_waker(task::Waker::noop()));
		signal("CONT", backend)?;
		ensure!(
			answer.is_pending(),
			"BEGIN finished before it could be cancelled"
		);
	}
	drop(connection);

	let mut connection = pool.acquire().await?;
	// Each statement has a time of its own, unless a transaction is open.
	let mut seen = Vec::new();
	for _ in 0..2 {
		let (reused, now): (i32, String) = sqlx::query_as("SELECT pg_backend_pid(), now()::text")
			.fetch_one(&mut *connection)
			.await?;
		ensure!(reused == backend, "the pool opened another connection");
		seen.push(now);
	}
	ensure!(
		seen[0] != seen[1],
		"the connection is still in the cancelled transaction"
	);

	// A transaction on the same connection still works.
	sqlx::query("CREATE TABLE public.kept (id integer)")
		.execute(&mut *connection)
		.await?;
	let mut transaction = connection.begin().await?;
	sqlx::query("INSERT INTO public.kept VALUES (1)")
		.execute(&mut *transaction)
		.await?;
	transaction.commit().await?;
	drop(connection);
	pool.close().await;
	let mut other = database.connect().await?;
	let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM public.kept")
		.fetch_one(&mut other)
		.await
		.context("the table was never committed")?;
	ensure!(kept == 1, "the insert was never committed");
	other.close().await?;
	cluster.stop().await
}
