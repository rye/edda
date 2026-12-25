//! Bind the fast loader's numbered steps to one sync root and pinned snapshot.
use anyhow::{Result, ensure};
use sqlx::PgConnection;

/// Serialize setup across roots targeting the same database. Hold the session
/// until the typed store has been handed to maintenance.
///
/// # Errors
/// Returns an error if another bootstrap is running or the database is unavailable.
pub async fn lock(db: &mut PgConnection) -> Result<()> {
	let start = std::time::Instant::now();
	while !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock(3671360037)")
		.fetch_one(&mut *db)
		.await?
	{
		ensure!(
			start.elapsed() < crate::schema::PATIENCE,
			"another full sync is preparing this database. Check pg_stat_activity for edd-spansh-maintain and wait for the previous session to exit"
		);
		tokio::time::sleep(std::time::Duration::from_millis(100)).await;
	}
	Ok(())
}

/// Check an operator-attested, unsampled load before claiming it. A contiguous
/// prefix alone cannot prove EOF. Only the operator has that evidence for stdin.
///
/// # Errors
/// Returns an error if the count differs or any source has already been merged.
pub async fn check_stdin(db: &mut PgConnection, batches: i64) -> Result<()> {
	ensure!(batches > 0, "expected a positive batch count");
	crate::finish::no_old_loader(db).await?;
	ensure!(
		sqlx::query_scalar::<_, bool>(
			"SELECT count(*) = $1 AND min(step) = 0 AND max(step) = $1 - 1
			AND NOT EXISTS (SELECT FROM galaxy.source_position)
			FROM galaxy.progress WHERE task = 'load'",
		)
		.bind(batches)
		.fetch_one(db)
		.await?,
		"expected {batches} contiguous load batches and no merged sources"
	);
	Ok(())
}

/// Check the database half of a pinned bootstrap. An existing pin always wins.
///
/// # Errors
/// Returns an error if this database is associated with another pin.
pub async fn bind(db: &mut PgConnection, identity: &str, claim: bool) -> Result<()> {
	let task = format!("full-sync {identity}");
	let pins: Vec<String> = sqlx::query_scalar(
		"SELECT task FROM galaxy.progress WHERE task LIKE 'full-sync %' AND step = 0 LIMIT 2",
	)
	.fetch_all(&mut *db)
	.await?;
	if pins.is_empty() && claim {
		sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, 0)")
			.bind(task)
			.execute(db)
			.await?;
	} else {
		ensure!(pins == [task], "full sync pin does not match this database");
	}
	Ok(())
}

/// Persist a verification receipt and synchronously flush the earlier loader
/// commits before indexing. A local receipt without this marker is provisional.
///
/// # Errors
/// Returns an error on database failure.
pub async fn seal(db: &mut PgConnection, digest: &str, batches: i64) -> Result<()> {
	use sqlx::Connection;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL synchronous_commit = on")
		.execute(&mut *tx)
		.await?;
	sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, $2)")
		.bind(format!("verified-stream {digest}"))
		.bind(batches)
		.execute(&mut *tx)
		.await?;
	Ok(tx.commit().await?)
}
