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

/// Binds this database to a pinned bootstrap, unless it is bound already. An existing pin
/// always wins.
///
/// # Errors
/// Returns an error if this database is bound to another pin.
pub async fn claim(db: &mut PgConnection, identity: &str) -> Result<()> {
	let pins = pins(db).await?;
	if pins.is_empty() {
		sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, 0)")
			.bind(pin_task(identity))
			.execute(db)
			.await?;
		return Ok(());
	}
	check_pins(&pins, identity)
}

/// Checks that this database is bound to a pinned bootstrap.
///
/// # Errors
/// Returns an error if it is bound to another pin, or to none.
pub async fn verify(db: &mut PgConnection, identity: &str) -> Result<()> {
	check_pins(&pins(db).await?, identity)
}

fn pin_task(identity: &str) -> String {
	format!("full-sync {identity}")
}

async fn pins(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT task FROM galaxy.progress WHERE task LIKE 'full-sync %' AND step = 0 LIMIT 2",
	)
	.fetch_all(db)
	.await?)
}

fn check_pins(pins: &[String], identity: &str) -> Result<()> {
	ensure!(
		pins == [pin_task(identity)],
		"full sync pin does not match this database"
	);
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
