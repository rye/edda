//! Narrow cross-owner SQL capabilities. No source paths/manifests cross this port.
use crate::{Request, lock};
use anyhow::{Result, ensure};
use edda_domain::SystemId;
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};

/// # Errors
/// Returns an error if the work request or interest is invalid, or the database refuses the
/// update.
pub async fn enqueue_interest(
	db: &mut PgConnection,
	request: &Request,
	key: &str,
	priority: u32,
	valid_until: &str,
) -> Result<Value> {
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
	let result = sqlx::query_scalar(
		"SELECT edda_ingestion.enqueue_interest($1,$2,$3,($4::text)::timestamptz)",
	)
	.bind(serde_json::to_value(request)?)
	.bind(key)
	.bind(i32::try_from(priority)?)
	.bind(valid_until)
	.fetch_one(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(result)
}
/// # Errors
/// Returns an error if the database cannot withdraw the interest.
pub async fn withdraw_interest(db: &mut PgConnection, key: &str) -> Result<()> {
	withdraw_interests(db, &[key.to_owned()]).await
}
/// # Errors
/// Returns an error if the key count exceeds the withdrawal bound or the database operation
/// fails.
pub async fn withdraw_interests(db: &mut PgConnection, keys: &[String]) -> Result<()> {
	ensure!(keys.len() <= 512, "interest withdrawal exceeds bound");
	sqlx::query("SELECT edda_ingestion.withdraw_interests($1)")
		.bind(keys)
		.execute(db)
		.await?;
	Ok(())
}
/// # Errors
/// Returns an error if the job set exceeds its bound or the database operation fails.
pub async fn retain_interest_jobs(db: &mut PgConnection, key: &str, ids: &[String]) -> Result<()> {
	ensure!(ids.len() <= 64, "interest set exceeds bound");
	sqlx::query("SELECT edda_ingestion.retain_interest_jobs($1,$2)")
		.bind(key)
		.bind(ids)
		.execute(db)
		.await?;
	Ok(())
}
/// # Errors
/// Returns an error if there are too many identifiers, a job identifier is invalid, or the
/// query fails.
pub async fn work_states(db: &mut PgConnection, ids: &[String]) -> Result<Vec<(String, String)>> {
	ensure!(ids.len() <= 64, "work read exceeds bound");
	for id in ids {
		uuid::Uuid::parse_str(id)?;
	}
	Ok(sqlx::query("SELECT * FROM edda_ingestion.work_states($1)")
		.bind(ids)
		.fetch_all(db)
		.await?
		.into_iter()
		.map(|r| (r.get("id"), r.get("state")))
		.collect())
}
pub(crate) async fn refresh(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SELECT edda_ingestion.refresh_work_interests()")
		.execute(db)
		.await?;
	Ok(())
}
/// # Errors
/// Returns an error if leased systems cannot be queried or decoded.
pub async fn active_lease_systems(db: &mut PgConnection) -> Result<Vec<SystemId>> {
	let ids: Vec<i64> = sqlx::query_scalar("SELECT edda_ingestion.active_lease_systems()")
		.fetch_one(db)
		.await?;
	ids.into_iter().map(SystemId::new).collect()
}
