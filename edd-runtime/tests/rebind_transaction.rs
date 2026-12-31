//! The check for an idle connection refuses one that is in a transaction.

#![cfg(unix)]
use anyhow::{Result, ensure};
use edd_pg_session::ensure_idle_connection as ensure_idle_rebind_connection;
use edd_test_support::IsolatedPostgres;
use sqlx::Connection;
#[tokio::test]
#[ignore = "explicit owned PostgreSQL compatibility proof for the commander reexport"]
async fn commander_idle_guard_compatibility_reexport_refuses_outer_transactions() -> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut db = database.connect().await?;
	ensure_idle_rebind_connection(&mut db).await?;
	sqlx::query("BEGIN").execute(&mut db).await?;
	ensure!(ensure_idle_rebind_connection(&mut db).await.is_err());
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	let mut tx = db.begin().await?;
	ensure!(ensure_idle_rebind_connection(&mut tx).await.is_err());
	tx.rollback().await?;
	Ok(())
}
