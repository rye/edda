use anyhow::{Result, ensure};
use sqlx::{Connection, PgConnection};
use std::fmt;
use uuid::Uuid;

// Shared by writer transactions and acquired exclusively for takeover. Renewal
// touches only the lease row and can proceed during a long writer transaction.
const FENCE_LOCK: i64 = 3_671_360_052;
pub(super) const TTL: i64 = 60;

/// The lease expired or another holder replaced it. Renewal cannot recover.
#[derive(Debug)]
pub(super) struct Lost;

impl fmt::Display for Lost {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("Spansh maintenance lease expired or changed holder")
	}
}

impl std::error::Error for Lost {}

/// A transaction of this holder came after it lost the lease.
#[derive(Debug)]
pub(crate) struct Fenced;

impl fmt::Display for Fenced {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("Spansh maintenance fencing check failed")
	}
}

impl std::error::Error for Fenced {}

#[derive(Clone)]
pub(crate) struct Fence {
	holder: Uuid,
	token: i64,
}

impl Fence {
	pub(crate) async fn acquire(db: &mut PgConnection, host: &str) -> Result<Option<Self>> {
		let mut tx = db.begin().await?;
		let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
			.bind(FENCE_LOCK)
			.fetch_one(&mut *tx)
			.await?;
		if !locked {
			return Ok(None);
		}
		let holder = Uuid::new_v4();
		let token = sqlx::query_scalar(
			"INSERT INTO edda_galaxy.maintenance_lease AS lease (holder, host, expires_at, fencing_token)
			VALUES ($1, $2, clock_timestamp() + make_interval(secs => $3::bigint::float8), 1)
			ON CONFLICT (singleton) DO UPDATE SET holder = EXCLUDED.holder, host = EXCLUDED.host,
				expires_at = clock_timestamp() + make_interval(secs => $3::bigint::float8),
				fencing_token = lease.fencing_token + 1
			WHERE lease.expires_at <= clock_timestamp()
			RETURNING fencing_token",
		)
		.bind(holder)
		.bind(host)
		.bind(TTL)
		.fetch_optional(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok(token.map(|token| Self { holder, token }))
	}

	pub(super) async fn renew(&self, db: &mut PgConnection) -> Result<()> {
		let changed = sqlx::query(
			"UPDATE edda_galaxy.maintenance_lease SET expires_at = clock_timestamp() + make_interval(secs => $3::bigint::float8)
			WHERE holder = $1 AND fencing_token = $2 AND expires_at > clock_timestamp()",
		)
		.bind(self.holder)
		.bind(self.token)
		.bind(TTL)
		.execute(db)
		.await?;
		if changed.rows_affected() == 1 {
			Ok(())
		} else {
			Err(Lost.into())
		}
	}

	pub(super) async fn release(&self, db: &mut PgConnection) -> Result<()> {
		let mut tx = db.begin().await?;
		let released = sqlx::query("UPDATE edda_galaxy.maintenance_lease SET expires_at = clock_timestamp() WHERE holder = $1 AND fencing_token = $2")
			.bind(self.holder)
			.bind(self.token)
			.execute(&mut *tx)
			.await?;
		if released.rows_affected() == 1 {
			sqlx::query(
				"UPDATE edda_galaxy.maintenance_status SET lease_holder = NULL, next_poll = NULL,
				phase = CASE WHEN phase IN ('polling', 'downloading', 'held', 'importing') THEN 'stopped' ELSE phase END
				WHERE singleton AND lease_holder = $1",
			)
			.bind(self.holder)
			.execute(&mut *tx)
			.await?;
		}
		tx.commit().await?;
		Ok(())
	}

	/// Uses a separate read after taking the advisory lock so READ COMMITTED
	/// sees any takeover that completed while the transaction was waiting.
	pub(crate) async fn check(&self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
		sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
			.execute(&mut **tx)
			.await?;
		sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
			.bind(FENCE_LOCK)
			.execute(&mut **tx)
			.await?;
		let current: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM edda_galaxy.maintenance_lease
			WHERE holder = $1 AND fencing_token = $2 AND expires_at > clock_timestamp())",
		)
		.bind(self.holder)
		.bind(self.token)
		.fetch_one(&mut **tx)
		.await?;
		ensure!(current, Fenced);
		Ok(())
	}

	pub(super) fn holder(&self) -> Uuid {
		self.holder
	}
}

#[cfg(all(test, unix))]
mod tests {
	use super::*;
	use edd_test_support::IsolatedPostgres;

	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL lease fixture"]
	async fn expiry_takeover_rejects_stale_writers() -> Result<()> {
		let pg = IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let mut first = database.connect().await?;
		let mut second = database.connect().await?;
		edd_galaxy::migrate(&mut first).await?;
		let former = Fence::acquire(&mut first, "fixture-first").await?.unwrap();
		assert!(
			Fence::acquire(&mut second, "fixture-second")
				.await?
				.is_none()
		);
		former.renew(&mut second).await?;

		let mut writing = first.begin().await?;
		former.check(&mut writing).await?;
		sqlx::query(
			"UPDATE edda_galaxy.maintenance_lease SET expires_at = clock_timestamp() - interval '1 second'",
		)
		.execute(&mut second)
		.await?;
		assert!(
			Fence::acquire(&mut second, "fixture-second")
				.await?
				.is_none()
		);
		writing.commit().await?;
		drop(first);

		let current = Fence::acquire(&mut second, "fixture-second")
			.await?
			.unwrap();
		assert!(current.token > former.token);
		let mut stale = database.connect().await?;
		let mut write = stale.begin().await?;
		let error = former.check(&mut write).await.unwrap_err();
		assert!(error.to_string().contains("fencing check failed"));
		write.rollback().await?;
		let mut write = second.begin().await?;
		current.check(&mut write).await?;
		write.commit().await?;
		Ok(())
	}
}
