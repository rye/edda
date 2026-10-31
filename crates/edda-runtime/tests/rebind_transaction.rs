#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::ensure_idle_rebind_connection;
use edda_test_support::IsolatedPostgres;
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
