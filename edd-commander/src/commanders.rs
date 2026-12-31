//! Which commander a connection works with, once the database holds several.
//!
//! The database shows a session one commander at a time: the one in its setting
//! `edda.commander`, or the only one. Before migration 90 it holds one at most,
//! and the setting has no effect.
use crate::RebindLimits;
use crate::repository::{METADATA_LOCK, WRITER_LOCK, sha};
use anyhow::{Context, Result, bail, ensure};
use edd_domain::CommanderId;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::path::Path;
use std::time::Instant;
use uuid::Uuid;

const MIGRATION: &str = include_str!("../../migrations/0090_several_commanders.sql");

/// A commander whose profile is in the database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrolledCommander {
	/// The name of the commander:
	/// [`CommanderProfile::commander_id`](crate::CommanderProfile::commander_id).
	pub commander_id: CommanderId,
	/// The ID that [`use_commander`] takes:
	/// [`CommanderProfile::profile_id`](crate::CommanderProfile::profile_id).
	pub profile_id: Uuid,
}

/// Whether the database can hold several commanders: whether [`setup_several_commanders`]
/// was done.
///
/// # Errors
///
/// Returns an error if the database cannot be queried.
pub async fn several_commanders(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.profile_all') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}

/// Every commander in the database, in the order in which they were added.
///
/// The list is empty if [`migrate`](crate::migrate) was not called yet.
///
/// # Errors
///
/// Returns an error if the database user is not an operator, or if a query fails.
pub async fn enrolled_commanders(db: &mut PgConnection) -> Result<Vec<EnrolledCommander>> {
	let sql = if several_commanders(&mut *db).await? {
		"SELECT commander_id,id::pg_catalog.text \
		FROM edda_commander.profile_all ORDER BY number"
	} else if sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.profile') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?
	{
		"SELECT commander_id,id::pg_catalog.text FROM edda_commander.profile"
	} else {
		return Ok(Vec::new());
	};
	let rows: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(db).await?;
	rows.into_iter()
		.map(|(commander_id, profile_id)| {
			Ok(EnrolledCommander {
				commander_id: commander_id.parse()?,
				profile_id: profile_id.parse()?,
			})
		})
		.collect()
}

/// Makes the connection work with the commander of this profile from now on.
///
/// A database with several commanders shows a connection only one of them. Until this is
/// called, every function that needs a commander fails there. In a database for one
/// commander it has no effect.
///
/// It does not check that the profile exists, or that the database user may use it. If
/// not, the next call fails.
///
/// # Errors
///
/// Returns an error if the setting cannot be changed.
pub async fn use_commander(db: &mut PgConnection, profile_id: Uuid) -> Result<()> {
	sqlx::query("SELECT pg_catalog.set_config('edda.commander',$1,false)")
		.bind(profile_id.to_string())
		.execute(db)
		.await?;
	Ok(())
}

/// Makes the connection work with the commander whose name is `named`, or with the only
/// one.
///
/// `named` is an [`EnrolledCommander::commander_id`]. The result is the chosen commander,
/// or `None` if the database holds no commander and none is named.
///
/// # Errors
///
/// Returns an error if the named commander is not in the database, or if there are
/// several and none is named.
pub async fn choose_commander(
	db: &mut PgConnection,
	named: Option<&str>,
) -> Result<Option<EnrolledCommander>> {
	let chosen = select(enrolled_commanders(&mut *db).await?, named)?;
	if let Some(chosen) = &chosen {
		use_commander(db, chosen.profile_id).await?;
	}
	Ok(chosen)
}

fn select(
	mut enrolled: Vec<EnrolledCommander>,
	named: Option<&str>,
) -> Result<Option<EnrolledCommander>> {
	let ids = enrolled
		.iter()
		.map(|commander| commander.commander_id.as_str())
		.collect::<Vec<_>>()
		.join(", ");
	if let Some(named) = named {
		let position = enrolled
			.iter()
			.position(|commander| commander.commander_id.as_str() == named)
			.with_context(|| {
				format!("commander {named} is not in this database; it holds: {ids}")
			})?;
		return Ok(Some(enrolled.swap_remove(position)));
	}
	if enrolled.len() > 1 {
		bail!("this database holds several commanders; name one with --commander: {ids}");
	}
	Ok(enrolled.pop())
}

/// Checks that this profile is in the database already, or that there is room for it.
///
/// # Errors
///
/// Returns an error if the database holds another commander and cannot hold several.
pub async fn ensure_enrollable(db: &mut PgConnection, profile_id: Uuid) -> Result<()> {
	ensure!(
		several_commanders(&mut *db).await?
			|| enrolled_commanders(db)
				.await?
				.iter()
				.all(|commander| commander.profile_id == profile_id),
		"this database holds one commander; run `runtime commander setup-several` before you enroll another"
	);
	Ok(())
}

/// Keeps other connections from changing this commander's data until the transaction
/// ends.
///
/// The functions of this crate that change something take this lock themselves. Use it
/// for changes of your own. It only works between programs that take it, and it does not
/// keep anybody from reading.
///
/// # Errors
///
/// Returns an error if the connection has not chosen one of several commanders, or if the
/// lock is not free within the `lock_timeout` of the connection.
pub async fn lock_commander_metadata(db: &mut PgConnection) -> Result<()> {
	let key = lock_key(&mut *db, METADATA_LOCK).await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock($1)")
		.bind(key)
		.execute(db)
		.await?;
	Ok(())
}

/// The key of an advisory lock for the commander of this connection.
pub(crate) async fn lock_key(db: &mut PgConnection, lock: i32) -> Result<i64> {
	if several_commanders(&mut *db).await? {
		Ok(sqlx::query_scalar("SELECT edda_commander.lock_key($1)")
			.bind(lock)
			.fetch_one(db)
			.await?)
	} else {
		Ok(i64::from(lock))
	}
}

/// Whether this session holds the commander's writer lock, or with `others`,
/// whether another session holds it.
pub(crate) async fn writer_lock_held(db: &mut PgConnection, others: bool) -> Result<bool> {
	let key = lock_key(&mut *db, WRITER_LOCK).await?;
	Ok(sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype='advisory' \
		AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE \
		datname=pg_catalog.current_database()) AND \
		((l.classid::pg_catalog.int8<<32)|l.objid::pg_catalog.int8)=$1 AND l.objsubid=1 \
		AND l.mode='ExclusiveLock' AND l.granted AND \
		(l.pid<>pg_catalog.pg_backend_pid())=$2)",
	)
	.bind(key)
	.bind(others)
	.fetch_one(db)
	.await?)
}

/// The writer lock of one commander, held by one session for one operation.
pub(crate) struct WriterLock(i64);
impl WriterLock {
	/// `None` if another session holds it.
	pub(crate) async fn try_acquire(db: &mut PgConnection) -> Result<Option<Self>> {
		let key = lock_key(&mut *db, WRITER_LOCK).await?;
		let acquired: bool = sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock($1)")
			.bind(key)
			.fetch_one(db)
			.await?;
		Ok(acquired.then_some(Self(key)))
	}
	/// Releases exactly the level that `try_acquire` took. An error of the
	/// operation takes precedence over one of the release.
	pub(crate) async fn release<T>(self, db: &mut PgConnection, result: Result<T>) -> Result<T> {
		let released = sqlx::query_scalar::<_, bool>("SELECT pg_catalog.pg_advisory_unlock($1)")
			.bind(self.0)
			.fetch_one(db)
			.await;
		let value = result?;
		ensure!(released?, "the commander writer lock was not owned");
		Ok(value)
	}
}

/// Lets the database hold several commanders. If it can do so already, it changes
/// nothing.
///
/// It changes the tables, but no data: it compares all of it before and after, and undoes
/// everything if there is a difference.
/// [`setup_parser_upgrade`](crate::setup_parser_upgrade) must have been done before. The
/// tables are locked for the whole change and the second comparison, which takes seconds
/// to minutes for a long history. `limits` apply to each comparison, but not to the
/// change between them.
///
/// Afterwards, [set up](crate#setting-up-a-commander) each new commander with an archive
/// folder of its own. Each also needs its own [`OnlineArchive`](crate::OnlineArchive) and
/// connection for writing. The setups for the maintenance are for the whole database, so
/// do not repeat them for each commander. Generations, the policy for them and everything
/// else are separate for each commander. A backup fails while one is not completely set up.
///
/// It is an [audited operation](crate#audited-operations) on the archive in `path`, that
/// of the commander who is there already. The result is a JSON report, with `changed` and
/// the time for which the tables were locked, `locked_ms`.
///
/// # Errors
///
/// Returns an error, for example, if a requirement of an audited operation is not met, if
/// an earlier setup is missing, or if the data would change.
pub async fn setup_several_commanders(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<Value> {
	edd_pg_session::ensure_idle_connection(db).await?;
	limits.validate()?;
	if several_commanders(&mut *db).await? {
		check_installed(&mut *db).await?;
		return Ok(json!({"status":"several_commanders_ready","changed":false}));
	}
	crate::rebind::operator(db).await?;
	let (root, held) = crate::rebind::root_lock(path)?;
	let lock = WriterLock::try_acquire(db)
		.await?
		.context("another writer session prevents this change")?;
	let result = async {
		let before = crate::verify_backup_archive(db, &root, &held, limits, None).await?;
		ensure!(
			before.migrations.last().is_some_and(|m| m.version == 86),
			"set up the checkpoint lifecycle, abandoned builds and parser upgrades first"
		);
		let mut tx = db.begin().await?;
		let started = Instant::now();
		let installed = async {
			install(&mut tx).await?;
			let mut after =
				crate::verify_backup_archive(&mut tx, &root, &held, limits, None).await?;
			after.migrations.clone_from(&before.migrations);
			ensure!(
				after == before,
				"the change would alter the commander's data"
			);
			Ok::<_, anyhow::Error>(())
		}
		.await;
		match installed {
			Ok(()) => tx.commit().await?,
			Err(error) => {
				tx.rollback().await?;
				return Err(error);
			}
		}
		Ok(json!({"status":"several_commanders_ready","changed":true,
			"profile_id":before.profile.profile_id,"locked_ms":started.elapsed().as_millis()}))
	}
	.await;
	lock.release(db, result).await
}

async fn install(tx: &mut PgConnection) -> Result<()> {
	crate::repository::lock(&mut *tx).await?;
	// The indexes of a long history take longer than one ordinary statement.
	sqlx::raw_sql("SET LOCAL synchronous_commit=on;SET LOCAL statement_timeout='30min'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT edda_commander.generation_assert_operator()")
		.execute(&mut *tx)
		.await?;
	sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
	sqlx::query("INSERT INTO edda_commander.schema_migration VALUES(90,$1)")
		.bind(sha(MIGRATION))
		.execute(tx)
		.await?;
	Ok(())
}

async fn check_installed(db: &mut PgConnection) -> Result<()> {
	let hash: Option<String> =
		sqlx::query_scalar("SELECT sha256 FROM edda_commander.schema_migration WHERE version=90")
			.fetch_optional(db)
			.await?;
	ensure!(
		hash.as_deref() == Some(sha(MIGRATION).as_str()),
		"several-commanders migration checksum differs"
	);
	Ok(())
}

/// Takes the lock that lets one enrollment run at a time.
pub(crate) async fn lock_enrollment(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock($1)")
		.bind(i64::from(METADATA_LOCK))
		.execute(db)
		.await?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn enrolled(ids: &[&str]) -> Vec<EnrolledCommander> {
		ids.iter()
			.map(|id| EnrolledCommander {
				commander_id: id.parse().unwrap(),
				profile_id: Uuid::new_v4(),
			})
			.collect()
	}

	#[test]
	fn one_commander_needs_no_name_and_several_do() {
		assert_eq!(select(vec![], None).unwrap(), None);
		let one = enrolled(&["F1"]);
		assert_eq!(select(one.clone(), None).unwrap().as_ref(), one.first());
		assert_eq!(
			select(one.clone(), Some("F1")).unwrap().as_ref(),
			one.first()
		);
		select(one, Some("F2")).unwrap_err();

		let two = enrolled(&["F1", "F2"]);
		let error = select(two.clone(), None).unwrap_err().to_string();
		assert!(error.contains("--commander: F1, F2"), "{error}");
		assert_eq!(
			select(two.clone(), Some("F2")).unwrap().as_ref(),
			two.last()
		);
	}
}
