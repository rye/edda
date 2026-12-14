//! Migration 0066 and the tuning options that the schema check leaves alone.
use anyhow::Result;
use edda_galaxy::{migrate, migrate_online};
use edda_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection};

async fn options(db: &mut PgConnection, table: &str) -> Result<Option<Vec<String>>> {
	Ok(
		sqlx::query_scalar("SELECT reloptions FROM pg_class WHERE oid=$1::regclass")
			.bind(table)
			.fetch_one(db)
			.await?,
	)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL entity analyze migration proof"]
async fn entity_analyze_migration_is_bounded_and_leaves_tuning_alone() -> Result<()> {
	const ENTITY: &str = "edda_galaxy.entity";
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let scale = "autovacuum_analyze_scale_factor=0.02";
	assert_eq!(options(&mut db, ENTITY).await?.unwrap(), [scale]);

	// A store from before this migration.
	let rollback = "ALTER TABLE edda_galaxy.entity RESET (autovacuum_analyze_scale_factor);
		DELETE FROM edda_galaxy.migration WHERE version=66";
	sqlx::raw_sql(rollback).execute(&mut db).await?;
	assert_eq!(options(&mut db, ENTITY).await?, None);

	// VACUUM, ANALYZE and concurrent index builds hold this lock.
	let mut other = database.connect().await?;
	let mut maintenance = other.begin().await?;
	sqlx::query("LOCK TABLE edda_galaxy.entity IN SHARE UPDATE EXCLUSIVE MODE")
		.execute(&mut *maintenance)
		.await?;
	let error = migrate(&mut db).await.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("migration 66 (entity analyze threshold) requires a brief entity table lock")
	);
	assert_eq!(options(&mut db, ENTITY).await?, None);
	maintenance.rollback().await?;

	// An open write does not block it.
	let mut write = other.begin().await?;
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key) VALUES('live','body','1')")
		.execute(&mut *write)
		.await?;
	migrate(&mut db).await?;
	write.commit().await?;
	assert_eq!(options(&mut db, ENTITY).await?.unwrap(), [scale]);

	// Tuning autovacuum is not schema drift; other options are.
	sqlx::raw_sql(
		"ALTER TABLE edda_galaxy.entity SET (autovacuum_analyze_scale_factor=0.05);
		ALTER TABLE edda_galaxy.body_signal SET (autovacuum_vacuum_scale_factor=0.1);
		ALTER TABLE edda_galaxy.system_record_location SET (autovacuum_enabled=true)",
	)
	.execute(&mut db)
	.await?;
	migrate_online(&mut db).await?;
	assert_eq!(
		options(&mut db, ENTITY).await?.unwrap(),
		["autovacuum_analyze_scale_factor=0.05"]
	);
	sqlx::query("ALTER TABLE edda_galaxy.body_signal SET (fillfactor=90)")
		.execute(&mut db)
		.await?;
	assert_eq!(
		migrate(&mut db).await.unwrap_err().to_string(),
		"galaxy schema drift: body signals"
	);
	other.close().await?;
	db.close().await?;
	pg.stop().await
}
