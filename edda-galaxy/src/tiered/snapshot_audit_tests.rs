use super::*;
use crate::test_footprint as footprint;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use std::time::Duration;

async fn begin(db: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY; SET LOCAL search_path=pg_catalog,public; SET LOCAL statement_timeout='10s'; SET LOCAL lock_timeout='2s'; SET LOCAL row_security=off").execute(&mut *tx).await?;
	Ok(tx)
}
async fn context(db: &mut PgConnection) -> Result<(String, Option<String>, Settings)> {
	let snapshot:(String,Option<String>)=sqlx::query_as("SELECT pg_catalog.pg_current_snapshot()::pg_catalog.text,pg_catalog.pg_current_xact_id_if_assigned()::pg_catalog.text").fetch_one(&mut *db).await?;
	Ok((
		snapshot.0,
		snapshot.1,
		sqlx::query_as(SETTINGS).fetch_one(db).await?,
	))
}
async fn state(db: &mut PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('legacy',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(m) ORDER BY version) FROM edda_galaxy.migration m),'tiered',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(m) ORDER BY version) FROM edda_galaxy_v1.migration m),'control',(SELECT pg_catalog.to_jsonb(c) FROM edda_market.control c),'sequence',(SELECT pg_catalog.jsonb_build_array(last_value,is_called) FROM edda_galaxy_v1.source_descriptor_id_seq))").fetch_one(db).await?)
}
#[tokio::test]
#[ignore = "owned typed-snapshot structural audit; <=64 generated metadata rows, 256MiB/120s"]
async fn snapshot_transaction_audit_preserves_context_and_refuses_unsafe_inputs() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();
		let monitor=footprint::Monitor::start(root.clone(),pg.data_dir().join("pg_wal"));
		let result=tokio::select!{r=proof(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("owned audit fixture allocation bound"))};
		let summary=monitor.summary();drop(monitor);let stopped=pg.stop().await;drop(pg);
		let cleaned=!root.exists();println!("{}",json!({"proof":"typed_snapshot_audit","cluster":summary,"cleanup_confirmed":cleaned,"limits":"periodic samples, not quota/absolute peak; no capture or physical reservation"}));
		stopped?;ensure!(cleaned,"owned fixture cleanup incomplete");result
	}).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof(pg: &IsolatedPostgres) -> Result<()> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
	migrate_tiered_through(&mut db, 41).await?;
	check(&mut db).await?;
	let baseline = state(&mut db).await?;
	let metadata:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy.migration)+(SELECT count(*) FROM edda_galaxy_v1.migration)+(SELECT count(*) FROM edda_market.control),(SELECT sum(pg_column_size(shape)) FROM edda_galaxy_v1.migration)").fetch_one(&mut db).await?;
	ensure!(
		metadata.0 <= 64 && metadata.1 <= 2 * 1024 * 1024,
		"generated metadata fixture bound"
	);
	for isolation in [
		"SET TRANSACTION ISOLATION LEVEL REPEATABLE READ",
		"SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
	] {
		let mut tx = begin(&mut db).await?;
		sqlx::query(isolation).execute(&mut *tx).await?;
		let before = context(&mut tx).await?;
		assert!(before.1.is_none());
		assert!(audit_tiered(&mut tx).await.is_err());
		audit_tiered_snapshot_tx(&mut tx).await?;
		assert_eq!(before, context(&mut tx).await?);
		let mut nested = tx.begin().await?;
		audit_tiered_snapshot_tx(&mut nested).await?;
		nested.rollback().await?;
		assert_eq!(before, context(&mut tx).await?);
		tx.rollback().await?;
	}
	assert_eq!(state(&mut db).await?, baseline);
	// Exact imported snapshot remains in use; a new caller sees committed drift.
	{
		let mut keeper = begin(&mut db).await?;
		let exported: String = sqlx::query_scalar("SELECT pg_catalog.pg_export_snapshot()")
			.fetch_one(&mut *keeper)
			.await?;
		ensure!(
			!exported.is_empty() && exported.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
			"unexpected owned export token"
		);
		let mut actor = database.connect().await?;
		let mut tx = begin(&mut actor).await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"SET TRANSACTION SNAPSHOT '{exported}'"
		)))
		.execute(&mut *tx)
		.await?;
		let before = context(&mut tx).await?;
		let mut owner = database.connect().await?;
		let checksum: String =
			sqlx::query_scalar("SELECT checksum FROM edda_galaxy_v1.migration WHERE version=39")
				.fetch_one(&mut owner)
				.await?;
		sqlx::query("UPDATE edda_galaxy_v1.migration SET checksum=$1 WHERE version=39")
			.bind("ab".repeat(32))
			.execute(&mut owner)
			.await?;
		audit_tiered_snapshot_tx(&mut tx).await?;
		assert_eq!(context(&mut tx).await?, before);
		{
			let mut fresh = begin(&mut owner).await?;
			assert!(audit_tiered_snapshot_tx(&mut fresh).await.is_err());
			fresh.rollback().await?;
		}
		sqlx::query("UPDATE edda_galaxy_v1.migration SET checksum=$1 WHERE version=39")
			.bind(checksum)
			.execute(&mut owner)
			.await?;
		tx.rollback().await?;
		keeper.rollback().await?;
		actor.close().await?;
		owner.close().await?;
	}
	assert_eq!(state(&mut db).await?, baseline);
	for change in [
		"SET TRANSACTION READ WRITE",
		"SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
		"SET LOCAL row_security=on",
		"SET LOCAL statement_timeout=0",
		"SET LOCAL lock_timeout=0",
		"SET LOCAL search_path=absent,pg_catalog,public",
		"SET LOCAL session_replication_role=replica",
	] {
		let mut tx = begin(&mut db).await?;
		sqlx::raw_sql(change).execute(&mut *tx).await?;
		assert!(audit_tiered_snapshot_tx(&mut tx).await.is_err());
		assert_eq!(
			sqlx::query_scalar::<_, i32>("SELECT 1")
				.fetch_one(&mut *tx)
				.await?,
			1
		);
		tx.rollback().await?;
	}
	// Implicit pg_temp comes before the explicit path for relation lookup.
	{
		let mut temp = database.connect().await?;
		sqlx::raw_sql("CREATE TEMP TABLE pg_class(owned integer)")
			.execute(&mut temp)
			.await?;
		let mut tx = begin(&mut temp).await?;
		assert!(audit_tiered_snapshot_tx(&mut tx).await.is_err());
		assert_eq!(
			sqlx::query_scalar::<_, i32>("SELECT 1")
				.fetch_one(&mut *tx)
				.await?,
			1
		);
		tx.rollback().await?;
		temp.close().await?;
	}
	// A typed handle cannot bless an autocommit backend after literal COMMIT.
	{
		let mut stale = database.connect().await?;
		sqlx::raw_sql("SET default_transaction_isolation='repeatable read';SET default_transaction_read_only=on;SET search_path=pg_catalog,public;SET row_security=off;SET statement_timeout='10s';SET lock_timeout='2s'").execute(&mut stale).await?;
		let mut tx = stale.begin().await?;
		sqlx::query("COMMIT").execute(&mut *tx).await?;
		assert!(valid(&sqlx::query_as(SETTINGS).fetch_one(&mut *tx).await?).is_ok());
		assert!(audit_tiered_snapshot_tx(&mut tx).await.is_err());
		tx.rollback().await?;
		stale.close().await?;
	}
	// Pending online intent remains permitted by the historical idle audit only.
	let saved: Value =
		sqlx::query_scalar("SELECT shape FROM edda_galaxy.migration WHERE version=36")
			.fetch_one(&mut db)
			.await?;
	let legacy_checksum = format!(
		"{:x}",
		Sha256::digest(
			include_str!("../../../migrations/0037_galaxy_commodity_keys.sql").as_bytes()
		)
	);
	sqlx::query("INSERT INTO edda_galaxy.migration VALUES(37,$1,$2)")
		.bind(legacy_checksum)
		.bind(json!({"pending":saved}))
		.execute(&mut db)
		.await?;
	check(&mut db).await?;
	{
		let mut tx = begin(&mut db).await?;
		assert!(audit_tiered_snapshot_tx(&mut tx).await.is_err());
		tx.rollback().await?;
	}
	sqlx::query("DELETE FROM edda_galaxy.migration WHERE version=37")
		.execute(&mut db)
		.await?;
	// A valid historical 40 remains eligible for migration.
	sqlx::raw_sql("BEGIN;ALTER TABLE edda_galaxy_v1.conversion_progress DROP COLUMN conversion_binding;DELETE FROM edda_galaxy_v1.migration WHERE version=41;COMMIT").execute(&mut db).await?;
	check(&mut db).await?;
	{
		let mut tx = begin(&mut db).await?;
		assert!(audit_tiered_snapshot_tx(&mut tx).await.is_err());
		tx.rollback().await?;
	}
	migrate_tiered_through(&mut db, 41).await?;
	assert_eq!(state(&mut db).await?, baseline);
	cancellation(&database, &mut db).await?;
	assert_eq!(state(&mut db).await?, baseline);
	check(&mut db).await?;
	// The frozen inventory refuses a later schema until it has its own proof.
	migrate_tiered(&mut db).await?;
	{
		let mut tx = begin(&mut db).await?;
		let refusal = audit_tiered_snapshot_tx(&mut tx).await.unwrap_err();
		assert!(refusal.to_string().contains("registered tiered schema 41"));
		tx.rollback().await?;
	}
	db.close().await?;
	Ok(())
}
async fn cancellation(database: &IsolatedDatabase, owner: &mut PgConnection) -> Result<()> {
	let relation: i64 =
		sqlx::query_scalar("SELECT 'edda_galaxy_v1.migration'::regclass::oid::bigint")
			.fetch_one(&mut *owner)
			.await?;
	let mut blocker = database.connect().await?;
	let mut gate = blocker.begin().await?;
	sqlx::query("LOCK edda_galaxy_v1.migration IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *gate)
		.await?;
	let mut actor = database.connect().await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut actor)
		.await?;
	let local = tokio::task::LocalSet::new();
	local
		.run_until(async {
			let job = tokio::task::spawn_local(async move {
				let mut tx = begin(&mut actor).await?;
				audit_tiered_snapshot_tx(&mut tx).await?;
				tx.rollback().await?;
				actor.close().await?;
				Ok::<_, anyhow::Error>(())
			});
			tokio::time::timeout(Duration::from_secs(1), async {
				loop {
					let waiting: bool = sqlx::query_scalar(
						"SELECT EXISTS(SELECT 1 FROM pg_locks WHERE pid=$1 AND relation::bigint=$2 AND NOT granted)",
					)
					.bind(pid)
					.bind(relation)
					.fetch_one(&mut *owner)
					.await?;
					if waiting {
						break Ok::<_, anyhow::Error>(());
					}
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
			})
			.await??;
			job.abort();
			assert!(job.await.unwrap_err().is_cancelled());
			gate.rollback().await?;
			tokio::time::timeout(Duration::from_secs(5), async {
				loop {
					let exists: bool = sqlx::query_scalar(
						"SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1)",
					)
					.bind(pid)
					.fetch_one(&mut *owner)
					.await?;
					if !exists {
						break Ok::<_, anyhow::Error>(());
					}
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
			})
			.await??;
			Ok::<_, anyhow::Error>(())
		})
		.await?;
	blocker.close().await?;
	Ok(())
}
