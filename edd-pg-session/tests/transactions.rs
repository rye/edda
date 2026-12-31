//! The checks that refuse a connection with an open transaction, and leave that transaction alone.

#![cfg(unix)]
use anyhow::{Result, ensure};
use edd_pg_session::{ensure_idle_connection, ensure_typed_or_idle_connection};
use edd_test_support::IsolatedPostgres;
use sqlx::Connection;

#[tokio::test]
#[ignore = "explicit owned PostgreSQL read-only idle/outer-transaction VXID proof"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn idle_and_typed_guards_preserve_transaction_ownership_without_global_xid() -> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut db = database.connect().await?;
	for isolation in ["read committed", "repeatable read", "serializable"] {
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"SET default_transaction_isolation='{isolation}'"
		)))
		.execute(&mut db)
		.await?;
		for readonly in ["on", "off"] {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"SET default_transaction_read_only={readonly}"
			)))
			.execute(&mut db)
			.await?;
			ensure_idle_connection(&mut db).await?;
			ensure_typed_or_idle_connection(&mut db).await?;
			let xid: Option<String> = sqlx::query_scalar(
				"SELECT pg_catalog.pg_current_xact_id_if_assigned()::pg_catalog.text",
			)
			.fetch_one(&mut db)
			.await?;
			ensure!(xid.is_none(), "idle probe assigned a global XID");
			sqlx::query("BEGIN").execute(&mut db).await?;
			let before: Option<String> = sqlx::query_scalar(
				"SELECT pg_catalog.pg_current_xact_id_if_assigned()::pg_catalog.text",
			)
			.fetch_one(&mut db)
			.await?;
			ensure!(ensure_idle_connection(&mut db).await.is_err());
			ensure!(
				ensure_typed_or_idle_connection(&mut db).await.is_err(),
				"manual BEGIN escaped a session guard"
			);
			let after: Option<String> = sqlx::query_scalar(
				"SELECT pg_catalog.pg_current_xact_id_if_assigned()::pg_catalog.text",
			)
			.fetch_one(&mut db)
			.await?;
			ensure!(
				before == after && after.is_none(),
				"refused outer transaction was assigned a global XID"
			);
			sqlx::query("ROLLBACK").execute(&mut db).await?;
			let mut tx = db.begin().await?;
			ensure!(
				ensure_idle_connection(&mut tx).await.is_err(),
				"SQLx outer transaction escaped the idle guard"
			);
			ensure_typed_or_idle_connection(&mut tx).await?;
			let mut nested = tx.begin().await?;
			ensure_typed_or_idle_connection(&mut nested).await?;
			ensure!(
				sqlx::query_scalar::<_, i32>("SELECT 1")
					.fetch_one(&mut *nested)
					.await?
					== 1,
				"session guard aborted the caller transaction"
			);
			nested.commit().await?;
			tx.rollback().await?;
		}
	}
	sqlx::query("SET default_transaction_read_only=off")
		.execute(&mut db)
		.await?;
	sqlx::query("CREATE TEMP TABLE sentinel(value integer) ON COMMIT PRESERVE ROWS")
		.execute(&mut db)
		.await?;
	sqlx::query("BEGIN").execute(&mut db).await?;
	sqlx::query("INSERT INTO sentinel VALUES(1)")
		.execute(&mut db)
		.await?;
	ensure!(ensure_typed_or_idle_connection(&mut db).await.is_err());
	ensure!(ensure_idle_connection(&mut db).await.is_err());
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sentinel")
			.fetch_one(&mut db)
			.await?
			== 1,
		"session guard rolled back the caller's work"
	);
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sentinel")
			.fetch_one(&mut db)
			.await?
			== 0,
		"session guard committed the caller's work"
	);
	sqlx::raw_sql(
		"CREATE SCHEMA edd_probe;CREATE FUNCTION edd_probe.mask(text,text) RETURNS \
		boolean LANGUAGE plpgsql \
		SET search_path=pg_catalog AS $$ BEGIN RAISE EXCEPTION \
		'caller operator was evaluated';END $$;CREATE OPERATOR edd_probe.= \
		(LEFTARG=pg_catalog.text,RIGHTARG=pg_catalog.text,FUNCTION=edd_probe.mask)",
	)
	.execute(&mut db)
	.await?;
	sqlx::query("SET search_path=edd_probe,pg_catalog")
		.execute(&mut db)
		.await?;
	ensure_idle_connection(&mut db).await?;
	ensure_typed_or_idle_connection(&mut db).await?;
	sqlx::query("BEGIN READ ONLY").execute(&mut db).await?;
	ensure!(ensure_idle_connection(&mut db).await.is_err());
	ensure!(
		ensure_typed_or_idle_connection(&mut db).await.is_err(),
		"hostile caller operators bypassed the manual transaction guard"
	);
	ensure!(
		sqlx::query_scalar::<_, i32>("SELECT 1")
			.fetch_one(&mut db)
			.await?
			== 1,
		"hostile-path refusal aborted the caller transaction"
	);
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	ensure!(
		sqlx::query_scalar::<_, String>("SELECT pg_catalog.current_setting('search_path')")
			.fetch_one(&mut db)
			.await?
			== "edd_probe, pg_catalog",
		"session guard changed the caller search path"
	);
	Ok(())
}
