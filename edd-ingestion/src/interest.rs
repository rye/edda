//! Requests that stay valid only as long as somebody wants the result.
use crate::{Request, lock};
use anyhow::{Result, ensure};
use edd_domain::{SystemId, WorkState};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{Connection, PgConnection, types::Json};

/// The job that an interest was attached to.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InterestReceipt {
	/// The job.
	pub job_id: String,
	/// Its state after the call.
	pub work_state: WorkState,
	/// Its priority: the highest of the interests that are still valid, and of plain requests
	/// for the job.
	///
	/// Interests don't change it any more while a worker has the job, or once it ended.
	pub priority: u32,
}

/// Asks for systems for as long as an interest is valid.
///
/// An *interest* is a caller's name for somebody or something that wants data: `key`, 64
/// hexadecimal digits. One interest can want several jobs, and several interests the same
/// job. A job that exists only because of interests fails with the error `interest_expired`
/// when the last one ends, unless a worker has it at that moment. A new interest brings it
/// back.
///
/// `priority` is from 0 to 100 and counts instead of [`Request::priority`]. `valid_until` is
/// a time that PostgreSQL can read, for example in RFC 3339, in the future and at most a day
/// ahead. Call the function again to extend it.
///
/// For an existing job the rules of [`Request`] apply.
///
/// # Errors
///
/// Returns an error if the request, the key, the priority or the time is not valid, or the
/// database refuses the change, for example because there are too many jobs or interests.
pub async fn enqueue_interest(
	db: &mut PgConnection,
	request: &Request,
	key: &str,
	priority: u32,
	valid_until: &str,
) -> Result<InterestReceipt> {
	request.validate()?;
	ensure!(
		key.len() == 64
			&& key.bytes().all(|b| b.is_ascii_hexdigit())
			&& priority <= 100
			&& valid_until.len() <= 64,
		"invalid job interest"
	);
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let Json(receipt) = sqlx::query_scalar(
		"SELECT edda_ingestion.enqueue_interest($1,$2,$3,($4::text)::timestamptz)",
	)
	.bind(serde_json::to_value(request)?)
	.bind(key)
	.bind(i32::try_from(priority)?)
	.bind(valid_until)
	.fetch_one(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(receipt)
}
/// Withdraws an interest from all its jobs.
///
/// See [`withdraw_interests`].
///
/// # Errors
/// Returns an error if the database cannot withdraw the interest.
pub async fn withdraw_interest(db: &mut PgConnection, key: &str) -> Result<()> {
	withdraw_interests(db, &[key.to_owned()]).await
}
/// Withdraws up to 512 interests from all their jobs.
///
/// A job that has not begun and that nobody else wants fails. See [`enqueue_interest`].
///
/// # Errors
///
/// Returns an error if there are more keys, one is not 64 hexadecimal digits, or the database
/// fails.
pub async fn withdraw_interests(db: &mut PgConnection, keys: &[String]) -> Result<()> {
	ensure!(keys.len() <= 512, "interest withdrawal exceeds bound");
	sqlx::query("SELECT edda_ingestion.withdraw_interests($1)")
		.bind(keys)
		.execute(db)
		.await?;
	Ok(())
}
/// Withdraws an interest from all its jobs except those in `ids`, at most 64.
///
/// Use it after the caller has asked again for all that it still wants.
///
/// # Errors
///
/// Returns an error if there are more jobs, the key or a job's ID is malformed, or the
/// database fails.
pub async fn retain_interest_jobs(db: &mut PgConnection, key: &str, ids: &[String]) -> Result<()> {
	ensure!(ids.len() <= 64, "interest set exceeds bound");
	sqlx::query("SELECT edda_ingestion.retain_interest_jobs($1,$2)")
		.bind(key)
		.bind(ids)
		.execute(db)
		.await?;
	Ok(())
}
/// Returns the states of up to 64 jobs.
///
/// They are in the order of the job IDs, not in that of `ids`. IDs without a job are left
/// out, so the result doesn't say which state belongs to which job if some are missing.
///
/// # Errors
///
/// Returns an error if there are more IDs, one is not a UUID, or the database fails.
pub async fn work_states(db: &mut PgConnection, ids: &[String]) -> Result<Vec<WorkState>> {
	ensure!(ids.len() <= 64, "work read exceeds bound");
	for id in ids {
		uuid::Uuid::parse_str(id)?;
	}
	let states: Vec<String> =
		sqlx::query_scalar("SELECT state FROM edda_ingestion.work_states($1)")
			.bind(ids)
			.fetch_all(db)
			.await?;
	let states = states.into_iter().map(Value::String);
	Ok(states
		.map(serde_json::from_value)
		.collect::<Result<_, _>>()?)
}
pub(crate) async fn refresh(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SELECT edda_ingestion.refresh_work_interests()")
		.execute(db)
		.await?;
	Ok(())
}
/// Lists the systems that a worker has a valid lease for and that the catalog already knows.
///
/// They have the IDs of the catalog, not the addresses of the game.
///
/// # Errors
///
/// Returns an error if the database fails, or there are more than 128 systems.
pub async fn active_lease_systems(db: &mut PgConnection) -> Result<Vec<SystemId>> {
	let ids: Vec<i64> = sqlx::query_scalar("SELECT edda_ingestion.active_lease_systems()")
		.fetch_one(db)
		.await?;
	ids.into_iter().map(SystemId::new).collect()
}
