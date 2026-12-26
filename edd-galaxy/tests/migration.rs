#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy::{grant_reader, migrate};
use edd_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection, raw_sql};

async fn versions(db: &mut PgConnection) -> Result<Vec<i32>> {
	let rows = sqlx::query_scalar("SELECT version FROM edda_galaxy.migration ORDER BY version");
	Ok(rows.fetch_all(db).await?)
}

/// Makes the schema look like one that an earlier build created.
async fn forget(db: &mut PgConnection) -> Result<()> {
	raw_sql(
		"UPDATE edda_galaxy.migration SET version = 82, checksum = 'old', shape = '{}';
		INSERT INTO edda_galaxy.migration VALUES (36, 'old', '{}'), (67, 'old', '{}');
		CREATE TABLE edda_galaxy.shard_import (shard integer)",
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn refusal(db: &mut PgConnection) -> String {
	format!("{:#}", migrate(db).await.unwrap_err())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn the_schema_is_created_once_and_checked_afterwards() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let (mut one, mut two) = (database.connect().await?, database.connect().await?);
	let (first, second) = tokio::join!(migrate(&mut one), migrate(&mut two));
	first?;
	second?;
	assert_eq!(versions(&mut one).await?, [85]);

	let mut tx = one.begin().await?;
	raw_sql("ALTER TABLE edda_galaxy.write_timing SET (autovacuum_vacuum_scale_factor = 0.01)")
		.execute(&mut *tx)
		.await?;
	migrate(&mut tx).await?;
	raw_sql("ALTER TABLE edda_galaxy.write_timing ADD COLUMN extra integer")
		.execute(&mut *tx)
		.await?;
	assert!(refusal(&mut tx).await.contains("drift"));
	tx.rollback().await?;

	let mut tx = one.begin().await?;
	raw_sql("INSERT INTO edda_galaxy.migration VALUES (1000, '', '{}')")
		.execute(&mut *tx)
		.await?;
	assert!(refusal(&mut tx).await.contains("newer program"));
	tx.rollback().await?;

	let mut other = pg.create_database().await?.connect().await?;
	raw_sql("CREATE SCHEMA edda_galaxy")
		.execute(&mut other)
		.await?;
	assert!(refusal(&mut other).await.contains("untracked"));
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn a_schema_without_the_replaced_tables_is_taken_over() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	raw_sql("INSERT INTO edda_galaxy.maintenance_status (phase) VALUES ('idle')")
		.execute(&mut db)
		.await?;
	forget(&mut db).await?;

	for (change, message) in [
		("DROP INDEX edda_galaxy.galaxy_query_window_end", "differs"),
		(
			"DELETE FROM edda_galaxy.migration WHERE version = 82",
			"unknown galaxy migration",
		),
		("CREATE TABLE edda_galaxy.entity ()", "drop-retained"),
	] {
		let mut tx = db.begin().await?;
		raw_sql(change).execute(&mut *tx).await?;
		let refusal = refusal(&mut tx).await;
		assert!(refusal.contains(message), "{refusal}");
		tx.rollback().await?;
	}

	for _ in 0..2 {
		migrate(&mut db).await?;
		assert_eq!(versions(&mut db).await?, [36, 67, 82, 85]);
	}
	let (phase, trial): (String, bool) = sqlx::query_as(
		"SELECT phase, to_regnamespace('edd_galaxy_expected') IS NOT NULL
		FROM edda_galaxy.maintenance_status",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!((&*phase, trial), ("idle", false));
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn a_reader_gets_the_map_tiles_and_nothing_else() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	raw_sql("CREATE ROLE \"galaxy reader\"; CREATE ROLE powerful CREATEDB")
		.execute(&mut db)
		.await?;
	assert!(grant_reader(&mut db, "galaxy reader").await.is_err());
	migrate(&mut db).await?;
	assert!(grant_reader(&mut db, "powerful").await.is_err());
	grant_reader(&mut db, "galaxy reader").await?;
	let readable: Vec<String> = sqlx::query_scalar(
		"SELECT relname::text FROM pg_class
		WHERE relnamespace = 'edda_galaxy'::regnamespace AND relkind = 'r'
			AND has_table_privilege('galaxy reader', oid, 'SELECT') ORDER BY 1",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(readable, ["explorer_generation", "explorer_tile"]);
	assert!(
		raw_sql("SET ROLE \"galaxy reader\"; DELETE FROM edda_galaxy.explorer_tile")
			.execute(&mut db)
			.await
			.is_err()
	);
	pg.stop().await
}
