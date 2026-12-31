//! Loading a dump in a way that can be verified afterwards.
//!
//! An ordinary [`load()`](crate::load()) can't tell whether each run gets the same dump.
//! These functions bind a database to one dump, so that no other gets into it. `identity`
//! is a text that the caller chooses for the dump and how it is read, for example a hash of
//! both. The steps:
//!
//! 1. [`lock`], and keep the connection until the end.
//! 2. [`create_tables`](crate::create_tables), then [`claim`] with the `identity`.
//! 3. [`load_pinned`](crate::load_pinned) with the same `identity`.
//! 4. [`check_stdin`] with the number of batches.
//! 5. [`seal`].
//! 6. [`finish_load`](crate::finish_load) with the number of batches.
//!
//! After an interruption begin with the first step again. If [`seal`] was done already, only
//! the lock and [`finish_load`](crate::finish_load) are left. [`verify`] checks without a
//! change that a database is bound to the right dump.
//!
//! An ordinary load can be bound afterwards, if somebody knows that its dump was complete:
//! [`check_stdin`], then [`claim`], then [`finish_load`](crate::finish_load).
use anyhow::{Result, ensure};
use sqlx::PgConnection;

/// Keeps other programs that use this module out of the database.
///
/// The lock belongs to the session, so it lasts until the connection is closed.
///
/// # Errors
/// Returns an error if another session still has the lock after 3 seconds, or if the
/// database fails.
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

/// Checks that exactly so many batches are stored, without a gap, and nothing else.
///
/// It can't tell whether the dump had more batches. Only whoever read it to its end knows.
///
/// # Errors
/// Returns an error if other batches are stored, if a [`Writer`](crate::Writer) has
/// remembered a position, or if another program still loads or writes to the store.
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

/// Binds this database to one dump. It does nothing if it is bound to that one already.
///
/// # Errors
/// Returns an error if this database is bound to another dump, or if the database fails.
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

/// Checks that this database is bound to a dump with [`claim`].
///
/// # Errors
/// Returns an error if it is bound to another dump or to none, or if the database fails.
pub async fn verify(db: &mut PgConnection, identity: &str) -> Result<()> {
	check_pins(&pins(db).await?, identity)
}

fn pin_task(identity: &str) -> String {
	format!("full-sync {identity}")
}

async fn pins(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT task FROM galaxy.progress \
		WHERE task LIKE 'full-sync %' AND step = 0 LIMIT 2",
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

/// Records that the dump was loaded completely, and makes sure that all of it is on the
/// disk of the server.
///
/// Call it after the load and before [`finish_load`](crate::finish_load). The load does not
/// wait for the disk, so a crash of the server before this can lose batches. `digest` is a
/// text by which the caller recognizes the load, for example a hash of its own record of it.
///
/// # Errors
/// Returns an error if the database fails, or if the same `digest` and `batches` are
/// recorded already.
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
