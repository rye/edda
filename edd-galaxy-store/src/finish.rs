//! Making a store ready for use after [`load`](crate::load).
use crate::{
	Disk, after_load, fill_values, is_ready,
	schema::{LOAD_LOCK, build_indexes, unusable_indexes},
	tables,
};
use anyhow::{Result, bail, ensure};
use edd_galaxy_model::address::SystemAddress;
use edd_pg_session::ensure_idle_connection;
use sqlx::{Executor, PgConnection};
use std::time::Duration;

/// The name that the sessions of the command line have on the server.
pub(crate) const APPLICATION: &str = "edd-galaxy-store";
/// The names that loaders from before [`LOAD_LOCK`] can have, also from before
/// the program was renamed.
const OLD_LOADERS: [&str; 2] = [APPLICATION, "edda-galaxy-store"];
/// How long to wait for the sessions of a program that has just ended.
const PATIENCE: u32 = 12;
const PAUSE: Duration = Duration::from_millis(250);

/// Makes the store ready after a complete [`load`](crate::load): checks that
/// every batch is stored, builds the keys and indexes, gives the tables their
/// everyday settings, values the bodies, vacuums and analyzes the tables, and
/// reads one system back.
///
/// `expected_batches` is `skipped + batches` of the [`Loaded`](crate::Loaded)
/// that the load returned for the whole dump with `every` 1. The caller has to
/// know that the dump was complete and that no run of the load rejected a
/// record, because the store cannot tell.
///
/// The disk is checked before each large step, if there is one. Progress goes
/// to standard error. If this is interrupted, call it again with the same
/// number, and it goes on with the first step that is missing. On a store that
/// is ready it only vacuums and checks again.
///
/// It uses little memory, and gives the session its settings back at the end.
/// The connection must not be in a transaction. If the future is dropped, drop
/// the connection too, because it still holds the lock against a load.
///
/// # Errors
/// Returns an error if batches are missing or are not the expected ones, if a
/// load or another finish is running, if the disk gets full, or if a statement
/// fails. Nothing is changed if the batches are wrong at the start.
pub async fn finish_load(
	db: &mut PgConnection,
	expected_batches: i64,
	disk: Option<&Disk>,
) -> Result<()> {
	finish(db, Some(expected_batches), disk).await
}

/// Like [`finish_load`], but without a number it finishes whatever is stored.
pub(crate) async fn finish(
	db: &mut PgConnection,
	expected: Option<i64>,
	disk: Option<&Disk>,
) -> Result<()> {
	ensure!(
		expected.is_none_or(|batches| batches > 0),
		"a load has at least 1 batch"
	);
	ensure_idle_connection(db).await?;
	let installed: bool = sqlx::query_scalar("SELECT to_regclass('galaxy.progress') IS NOT NULL")
		.fetch_one(&mut *db)
		.await?;
	ensure!(installed, "there is no galaxy store in this database");
	lock(db).await?;
	let result = with_settings(db, expected, disk).await;
	let unlocked = sqlx::query("SELECT pg_advisory_unlock($1)")
		.bind(LOAD_LOCK)
		.execute(db)
		.await;
	result?;
	unlocked?;
	Ok(())
}

/// Keeps loads out. They hold the same lock, shared, in every session.
async fn lock(db: &mut PgConnection) -> Result<()> {
	for _ in 0..PATIENCE {
		let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
			.bind(LOAD_LOCK)
			.fetch_one(&mut *db)
			.await?;
		if locked {
			return Ok(());
		}
		tokio::time::sleep(PAUSE).await;
	}
	bail!(
		"a load or another finish is running, or the server has not noticed yet that one was \
		interrupted; pg_stat_activity shows its sessions"
	);
}

async fn with_settings(
	db: &mut PgConnection,
	expected: Option<i64>,
	disk: Option<&Disk>,
) -> Result<()> {
	let (memory, workers): (String, String) = sqlx::query_as(
		"SELECT current_setting('maintenance_work_mem'),
			current_setting('max_parallel_maintenance_workers')",
	)
	.fetch_one(&mut *db)
	.await?;
	if expected.is_some() {
		// Workers share this memory. It is safe on a server with 4 GiB.
		let fewer = workers.parse::<i32>()?.min(2).to_string();
		set(db, "256MB", &fewer).await?;
	} else {
		set(db, "1GB", "4").await?;
	}
	let result = steps(db, expected, disk).await;
	let restored = set(db, &memory, &workers).await;
	result?;
	restored
}

async fn set(db: &mut PgConnection, memory: &str, workers: &str) -> Result<()> {
	sqlx::query(
		"SELECT set_config('maintenance_work_mem', $1, false),
			set_config('max_parallel_maintenance_workers', $2, false)",
	)
	.bind(memory)
	.bind(workers)
	.execute(db)
	.await?;
	Ok(())
}

async fn steps(db: &mut PgConnection, expected: Option<i64>, disk: Option<&Disk>) -> Result<()> {
	let has_room = || disk.map_or(Ok(()), Disk::check);
	has_room()?;
	if let Some(expected) = expected {
		eprintln!("[1/6] checking that all {expected} batches are stored");
		if !is_ready(db).await? {
			no_old_loader(db).await?;
		}
		stored_batches(db).await?.check(expected)?;
	} else {
		eprintln!("[1/6] not checking the batches, because --expect-batches is not given");
	}

	eprintln!("[2/6] building keys and indexes; a large one can take an hour");
	build_indexes(db, |statement| {
		has_room()?;
		eprintln!("  {}", first_line(statement));
		Ok(())
	})
	.await?;

	eprintln!("[3/6] restoring the everyday settings of the tables");
	after_load(db).await?;

	eprintln!("[4/6] valuing the bodies");
	has_room()?;
	fill_values(db).await?;

	eprintln!("[5/6] vacuuming and analyzing");
	for table in tables() {
		has_room()?;
		eprintln!("  {table}");
		// Few rows are dead, so more processes would only take memory.
		db.execute(sqlx::AssertSqlSafe(format!(
			"VACUUM (FREEZE, ANALYZE, PARALLEL 0) galaxy.{table}"
		)))
		.await?;
	}

	eprintln!("[6/6] checking the result");
	let unusable = unusable_indexes(db).await?;
	ensure!(
		unusable.is_empty(),
		"indexes are missing or invalid: {}",
		unusable.join(", ")
	);
	ensure!(is_ready(db).await?, "the galaxy schema is not complete");
	if let Some(expected) = expected {
		// Loaders from before the lock could still have written.
		stored_batches(db).await?.check(expected)?;
		eprintln!("  {}", read_back(db).await?);
	}
	Ok(())
}

/// The part of a statement that says what it does, without the comments.
fn first_line(statement: &str) -> &str {
	statement
		.lines()
		.find(|line| !line.starts_with("--"))
		.unwrap_or_default()
}

/// The steps of a load that are in the store.
#[derive(Clone, Copy, Debug)]
struct Batches {
	count: i64,
	/// The lowest number and the highest one. The first batch has 0.
	ends: Option<(i64, i64)>,
}

impl Batches {
	/// The numbers are all different, so together with the lowest and the highest
	/// one the count tells whether any is missing.
	fn check(self, expected: i64) -> Result<()> {
		let Self { count, ends } = self;
		ensure!(expected > 0, "a load has at least 1 batch");
		let Some((first, last)) = ends else {
			bail!("no batch of a load is stored");
		};
		ensure!(
			first == 0 && last == count - 1,
			"{count} batches are stored, but their numbers go from {first} to {last}, so some are missing: \
			the load was interrupted or took a sample. Run it again with the same dump and without \
			a sample"
		);
		ensure!(
			count >= expected,
			"only {count} of {expected} batches are stored. Run the load again with the same dump"
		);
		ensure!(
			count == expected,
			"{count} batches are stored, and not {expected}. Give the sum of `skipped` and \
			`batches` that the last run of the load printed"
		);
		Ok(())
	}
}

async fn stored_batches(db: &mut PgConnection) -> Result<Batches> {
	let (count, first, last): (i64, Option<i64>, Option<i64>) = sqlx::query_as(
		"SELECT count(*), min(step), max(step) FROM galaxy.progress WHERE task = 'load'",
	)
	.fetch_one(db)
	.await?;
	Ok(Batches {
		count,
		ends: first.zip(last),
	})
}

/// Refuses while a loader runs that is too old to hold the lock. It is known by
/// the name of its sessions, or by what it is writing.
pub(crate) async fn no_old_loader(db: &mut PgConnection) -> Result<()> {
	let mut sessions: Vec<i32> = Vec::new();
	for _ in 0..PATIENCE {
		sessions = sqlx::query_scalar(
			"SELECT pid FROM pg_stat_activity
			WHERE datname = current_database() AND pid <> pg_backend_pid() AND application_name = ANY($1)
			UNION
			SELECT l.pid FROM pg_locks AS l JOIN pg_class AS c ON c.oid = l.relation
			WHERE l.database = (SELECT oid FROM pg_database WHERE datname = current_database())
				AND l.locktype = 'relation' AND l.mode = 'RowExclusiveLock' AND l.granted
				AND l.pid <> pg_backend_pid()
				AND c.relnamespace = 'galaxy'::regnamespace AND c.relkind = 'r'",
		)
		.bind(OLD_LOADERS)
		.fetch_all(&mut *db)
		.await?;
		if sessions.is_empty() {
			return Ok(());
		}
		tokio::time::sleep(PAUSE).await;
	}
	bail!(
		"another program is loading or using the store. Wait until it has ended. Its sessions in \
		pg_stat_activity: {sessions:?}"
	);
}

/// A system with its place, and a body in it with its class.
type Example = (
	i64,
	Option<String>,
	f32,
	f32,
	f32,
	Option<i16>,
	Option<String>,
);

/// Reads one system and body with their types, by key as searches do, and says
/// what it found.
async fn read_back(db: &mut PgConnection) -> Result<String> {
	let example: Option<Example> = sqlx::query_as(
		"SELECT s.address, galaxy.system_name(s.address, s.region, s.name), s.x, s.y, s.z,
			b.body_id, t.name
		FROM galaxy.system AS s
			LEFT JOIN galaxy.body AS b ON b.system_address = s.address
			LEFT JOIN galaxy.term AS t ON t.vocabulary = 'body_class' AND t.code = b.class
		WHERE s.address = coalesce((SELECT system_address FROM galaxy.body LIMIT 1),
			(SELECT address FROM galaxy.system LIMIT 1))
		ORDER BY b.body_id LIMIT 1",
	)
	.fetch_optional(db)
	.await?;
	let Some((address, name, x, y, z, body, class)) = example else {
		bail!("no system could be read back from the store");
	};
	ensure!(
		SystemAddress::from_i64(address).is_some() && [x, y, z].iter().all(|at| at.is_finite()),
		"the system {address} at ({x}, {y}, {z}) could not be read back"
	);
	let name = name.unwrap_or_else(|| address.to_string());
	let body = body.map_or_else(String::new, |body| {
		let class = class.as_deref().unwrap_or("of unknown class");
		format!(", with body {body} ({class})")
	});
	Ok(format!("read back {name} at ({x}, {y}, {z}){body}"))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn check(steps: &[i64], expected: i64) -> Result<(), String> {
		let batches = Batches {
			count: i64::try_from(steps.len()).unwrap(),
			ends: steps.iter().copied().min().zip(steps.iter().copied().max()),
		};
		batches.check(expected).map_err(|error| error.to_string())
	}

	#[test]
	fn only_a_complete_load_can_be_finished() {
		assert_eq!(check(&[0], 1), Ok(()));
		assert_eq!(check(&[2, 0, 1], 3), Ok(()));
		for (steps, expected, reason) in [
			(&[][..], 3, "no batch"),
			(&[], 0, "at least 1"),
			(&[0], 0, "at least 1"),
			(&[0], -1, "at least 1"),
			// The load ended early, or left a gap because it has several workers.
			(&[0, 1], 3, "only 2 of 3"),
			(&[0, 2], 3, "some are missing"),
			(&[1, 2], 2, "some are missing"),
			(&[-1, 0, 1], 3, "some are missing"),
			(&[-1, 1, 2], 3, "some are missing"),
			// A sample has as many batches as it says, but not the first ones.
			(&[0, 100, 200], 3, "some are missing"),
			(&[0, 1, 2], 2, "and not 2"),
		] {
			let refused = check(steps, expected).unwrap_err();
			assert!(refused.contains(reason), "{steps:?}: {refused}");
		}
	}

	#[test]
	fn a_statement_is_named_without_its_comments() {
		assert_eq!(
			first_line("-- Why.\n-- More.\nCREATE INDEX a ON b (c)\n\tWHERE d;"),
			"CREATE INDEX a ON b (c)"
		);
		assert_eq!(first_line("-- Nothing."), "");
	}

	/// The first load of a server runs it beside other work.
	#[test]
	fn other_threads_can_finish_a_load() {
		fn sendable<'a, F: Future + Send + 'a>(
			_: impl Fn(&'a mut PgConnection, i64, Option<&'a Disk>) -> F,
		) {
		}
		sendable(finish_load);
	}
}
