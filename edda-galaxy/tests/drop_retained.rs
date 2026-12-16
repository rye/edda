//! Migration 0082 drops the retained tables, but only when it is asked to.
use anyhow::Result;
use edda_galaxy::{
	RETAINED_TABLES, drop_retained, ensure_droppable, ensure_retained, is_retained_dropped,
	migrate, migrate_online, retained_tables,
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::time::{Duration, Instant};

async fn relations(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT relname::text FROM pg_class WHERE relnamespace = 'edda_galaxy'::regnamespace
			AND relkind IN ('r', 'v', 'i', 'S') ORDER BY 1",
	)
	.fetch_all(db)
	.await?)
}

async fn refuses(db: &mut PgConnection, change: &str, reason: &str) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(change))
		.execute(&mut *tx)
		.await?;
	let error = format!(
		"{:#}",
		drop_retained(&mut tx, &Value::Null).await.unwrap_err()
	);
	assert!(error.contains(reason), "{change}: {error}");
	tx.rollback().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL proof of dropping the retained tables"]
async fn the_tables_go_only_on_request_and_migrate_still_finds_drift() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	// The second store has the views that only the online migrations drop.
	for online in [true, false] {
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		assert!(!is_retained_dropped(&mut db).await?);
		migrate(&mut db).await?;
		if online {
			migrate_online(&mut db).await?;
		}
		let before = relations(&mut db).await?;
		migrate(&mut db).await?;
		assert_eq!(relations(&mut db).await?, before);
		ensure_retained(&mut db).await?;
		ensure_droppable(&mut db).await?;
		assert_eq!(retained_tables(&mut db).await?.len(), RETAINED_TABLES.len());

		refuses(
			&mut db,
			"DELETE FROM edda_galaxy.migration WHERE version = 67",
			"run migrate first",
		)
		.await?;
		refuses(
			&mut db,
			"CREATE SCHEMA edda_market",
			"has the tiered layout",
		)
		.await?;
		refuses(
			&mut db,
			"ALTER TABLE edda_galaxy.entity ADD COLUMN more int",
			"schema drift",
		)
		.await?;
		refuses(
			&mut db,
			"CREATE VIEW public.more AS SELECT * FROM edda_galaxy.entity",
			"other objects depend on",
		)
		.await?;
		assert_eq!(relations(&mut db).await?, before);

		drop_retained(&mut db, &json!({"why": "test"})).await?;
		let after = relations(&mut db).await?;
		for table in RETAINED_TABLES {
			assert!(!after.iter().any(|name| name == table), "{table}");
		}
		for table in [
			"migration",
			"eddn_worker_status",
			"coverage_snapshot",
			"explorer_tile",
		] {
			assert!(after.iter().any(|name| name == table), "{table}");
		}
		let recorded: Value =
			sqlx::query_scalar("SELECT shape FROM edda_galaxy.migration WHERE version = 82")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(recorded, json!({"dropped": {"why": "test"}}));

		migrate(&mut db).await?;
		migrate_online(&mut db).await?;
		assert_eq!(relations(&mut db).await?, after);
		assert_eq!(retained_tables(&mut db).await?, [] as [Value; 0]);
		for error in [
			ensure_retained(&mut db).await.unwrap_err(),
			drop_retained(&mut db, &Value::Null).await.unwrap_err(),
		] {
			assert!(error.to_string().contains("migration 82"), "{error:#}");
		}

		// The rest is still compared with what was recorded.
		for change in [
			"CREATE TABLE edda_galaxy.entity (key text)",
			"CREATE TABLE edda_galaxy.body_signal (address bigint)",
			"CREATE VIEW edda_galaxy.baseline_chunk AS SELECT 1 AS hash",
			"ALTER TABLE edda_galaxy.eddn_worker_status ADD COLUMN more int",
			"DROP TABLE edda_galaxy.explorer_tile CASCADE",
			"ALTER TABLE edda_galaxy.archive_receipt ADD COLUMN more int",
			"DELETE FROM edda_galaxy.migration WHERE version = 82",
			"UPDATE edda_galaxy.migration SET checksum = 'other' WHERE version = 82",
		] {
			let mut tx = db.begin().await?;
			sqlx::raw_sql(change).execute(&mut *tx).await?;
			let error = format!("{:#}", migrate(&mut tx).await.unwrap_err());
			assert!(error.contains("drift"), "{change}: {error}");
			tx.rollback().await?;
		}
	}
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL proof of dropping the retained tables"]
async fn a_table_in_use_stops_the_drop_and_holds_nobody_up() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let before = relations(&mut db).await?;

	let mut reader = database.connect().await?;
	let mut held = reader.begin().await?;
	sqlx::query("SELECT count(*) FROM edda_galaxy.body_value")
		.execute(&mut *held)
		.await?;
	let mut other = database.connect().await?;
	sqlx::raw_sql("SET lock_timeout = '500ms'")
		.execute(&mut other)
		.await?;
	let started = Instant::now();
	// Other readers and writers go on while it tries.
	let others = async {
		loop {
			for statement in [
				"SELECT count(*) FROM edda_galaxy.body_value",
				"INSERT INTO edda_galaxy.coverage_snapshot (kind, observed_at, complete, data)
					VALUES ('store', now(), true, '{}')",
				"SELECT count(*) FROM edda_galaxy.eddn_worker_status",
			] {
				sqlx::raw_sql(statement).execute(&mut other).await?;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	};
	let result: Result<()> = tokio::select! {
		result = drop_retained(&mut db, &Value::Null) => result,
		result = others => result,
	};
	let error = format!("{:#}", result.unwrap_err());
	assert!(error.contains("nothing has changed"), "{error}");
	assert!(started.elapsed() < Duration::from_secs(10));
	assert_eq!(relations(&mut db).await?, before);
	assert!(!is_retained_dropped(&mut db).await?);

	held.rollback().await?;
	drop_retained(&mut db, &Value::Null).await?;
	assert!(is_retained_dropped(&mut db).await?);
	pg.stop().await
}
