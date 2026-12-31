//! The database session during an audit: its settings, and who may run one.
use crate::RebindLimits;
use anyhow::{Result, ensure};
use sqlx::{PgConnection, Row};
use std::time::{Duration, Instant};

/// The settings of the caller's transaction that [`prepare`] changes.
pub(super) struct SessionSettings {
	search_path: String,
	statement_timeout: String,
	lock_timeout: String,
	time_zone: String,
	bytea_output: String,
	extra_float_digits: String,
}

impl SessionSettings {
	pub(super) async fn read(db: &mut PgConnection) -> Result<Self> {
		let row = sqlx::query(
			"SELECT pg_catalog.current_setting('search_path') AS path,\
			pg_catalog.current_setting('statement_timeout') AS statement,\
			pg_catalog.current_setting('lock_timeout') AS lock,\
			pg_catalog.current_setting('TimeZone') AS zone,\
			pg_catalog.current_setting('bytea_output') AS bytea,\
			pg_catalog.current_setting('extra_float_digits') AS digits",
		)
		.fetch_one(db)
		.await?;
		Ok(Self {
			search_path: row.get("path"),
			statement_timeout: row.get("statement"),
			lock_timeout: row.get("lock"),
			time_zone: row.get("zone"),
			bytea_output: row.get("bytea"),
			extra_float_digits: row.get("digits"),
		})
	}

	/// Sets them again. If the audit runs inside a transaction of the caller, that would
	/// otherwise go on with the settings of the audit.
	pub(super) async fn restore(&self, db: &mut PgConnection) -> Result<()> {
		sqlx::query(
			"SELECT pg_catalog.set_config('search_path',$1,true),\
			pg_catalog.set_config('statement_timeout',$2,true),\
			pg_catalog.set_config('lock_timeout',$3,true),\
			pg_catalog.set_config('TimeZone',$4,true),\
			pg_catalog.set_config('bytea_output',$5,true),\
			pg_catalog.set_config('extra_float_digits',$6,true)",
		)
		.bind(&self.search_path)
		.bind(&self.statement_timeout)
		.bind(&self.lock_timeout)
		.bind(&self.time_zone)
		.bind(&self.bytea_output)
		.bind(&self.extra_float_digits)
		.execute(db)
		.await?;
		Ok(())
	}
}

/// Makes the database write every value in the same way for each audit, since the digests
/// depend on it, and lets no statement run past the time limit.
pub(super) async fn prepare(
	db: &mut PgConnection,
	limits: &RebindLimits,
	started: Instant,
) -> Result<()> {
	for setting in [
		"SET LOCAL search_path=pg_catalog,pg_temp",
		"SET LOCAL TimeZone='UTC'",
		"SET LOCAL bytea_output='hex'",
		"SET LOCAL extra_float_digits=3",
	] {
		sqlx::query(setting).execute(&mut *db).await?;
	}
	let remaining = Duration::from_secs(u64::from(limits.max_seconds))
		.saturating_sub(started.elapsed())
		.as_millis();
	ensure!(
		remaining > 0,
		"commander backup deadline exceeded before SQL audit"
	);
	sqlx::query(
		"SELECT pg_catalog.set_config('statement_timeout',$1,true),\
		pg_catalog.set_config('lock_timeout',$2,true)",
	)
	.bind(format!("{}ms", remaining.min(5000)))
	.bind(format!("{}ms", remaining.min(2000)))
	.execute(db)
	.await?;
	Ok(())
}

/// Refuses a database user who is not an operator. This includes the user who logged in,
/// if the session has taken another role since.
pub(super) async fn ensure_operator(db: &mut PgConnection) -> Result<()> {
	let operator: bool = sqlx::query_scalar(
		"SELECT pg_catalog.bool_and(r.rolsuper OR \
		pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) \
		FROM pg_catalog.pg_roles r \
		WHERE r.rolname IN(current_user,session_user)",
	)
	.fetch_one(db)
	.await?;
	ensure!(
		operator,
		"commander backup requires current and session operator authority"
	);
	Ok(())
}
