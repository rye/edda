//! Indexes on systems that were built while the store was in use: what a build
//! that stopped halfway leaves behind, and how the next one goes on.
use super::undo_drop;
use crate::{ingest_spansh_chunk, migrate, migrate_online};
use anyhow::Result;
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::{Connection, PgConnection};

async fn one_system(db: &mut PgConnection) -> Result<()> {
	let system =
		json!({"id64":1,"name":"Alpha One","coords":[0,9999,0],"date":"2025-01-02T00:00:00Z"});
	ingest_spansh_chunk(db, &[system], "fixture").await?;
	Ok(())
}

async fn drop_search_indexes(db: &mut PgConnection) -> Result<()> {
	undo_drop(db).await?;
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_settled_xz, edda_galaxy.galaxy_system_described_xz;
		 DELETE FROM edda_galaxy.migration WHERE version=62",
	)
	.execute(db)
	.await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL recovery of a two-index online migration"]
async fn directory_index_migration_resumes_partial_build() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	undo_drop(&mut db).await?;
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_settled_xz,edda_galaxy.galaxy_system_described_xz;
		 DELETE FROM edda_galaxy.migration WHERE version=62;
		 UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_system_xz'::regclass;
		 UPDATE edda_galaxy.migration
		 SET shape=jsonb_build_object('pending',(SELECT shape FROM edda_galaxy.migration WHERE version=46))
		 WHERE version=50"
	).execute(&mut db).await?;
	let oid_sql = "SELECT 'edda_galaxy.galaxy_system_prefix'::regclass::oid::bigint,
		'edda_galaxy.galaxy_system_xz'::regclass::oid::bigint";
	let before: (i64, i64) = sqlx::query_as(oid_sql).fetch_one(&mut db).await?;
	migrate_online(&mut db).await?;
	let after: (i64, i64) = sqlx::query_as(oid_sql).fetch_one(&mut db).await?;
	assert_eq!(before.0, after.0);
	assert_ne!(before.1, after.1);
	undo_drop(&mut db).await?;
	let mut tx = db.begin().await?;
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_settled_xz,edda_galaxy.galaxy_system_described_xz;
		 DELETE FROM edda_galaxy.migration WHERE version IN (50,62)",
	)
	.execute(&mut *tx)
	.await?;
	let error = format!("{:#}", migrate(&mut tx).await.unwrap_err());
	assert!(
		error.contains("galaxy schema drift"),
		"untracked indexes must be refused: {error}"
	);
	tx.rollback().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL recovery after a canceled concurrent build"]
async fn directory_index_build_canceled_by_old_snapshot_resumes() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	one_system(&mut db).await?;
	// Model an upgraded store before 0050.
	undo_drop(&mut db).await?;
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_prefix,edda_galaxy.galaxy_system_xz,
			edda_galaxy.galaxy_system_settled_xz,
			edda_galaxy.galaxy_system_described_xz;
		 DELETE FROM edda_galaxy.migration WHERE version IN (50,62)",
	)
	.execute(&mut db)
	.await?;

	// An open snapshot stalls the final concurrent-build wait past the lock timeout.
	let mut old = database.connect().await?;
	let mut snapshot = old.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
		.execute(&mut *snapshot)
		.await?;
	sqlx::query("SELECT count(*) FROM edda_galaxy.entity")
		.execute(&mut *snapshot)
		.await?;
	let error = migrate_online(&mut db)
		.await
		.expect_err("an old snapshot must cancel the build");
	assert!(format!("{error:#}").contains("lock timeout"), "{error:#}");
	snapshot.rollback().await?;

	let pending: serde_json::Value =
		sqlx::query_scalar("SELECT shape FROM edda_galaxy.migration WHERE version=50")
			.fetch_one(&mut db)
			.await?;
	assert!(pending.get("pending").is_some());
	let invalid: bool = sqlx::query_scalar(
		"SELECT NOT indisvalid FROM pg_index WHERE indexrelid='edda_galaxy.galaxy_system_prefix'::regclass",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(invalid);
	// The current binary still starts against the recorded intent.
	migrate(&mut db).await?;

	migrate_online(&mut db).await?;
	let valid: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM pg_index WHERE indisvalid AND indisready AND indislive
		 AND indexrelid IN ('edda_galaxy.galaxy_system_prefix'::regclass,'edda_galaxy.galaxy_system_xz'::regclass)",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(valid, 2);
	let recorded: serde_json::Value =
		sqlx::query_scalar("SELECT shape FROM edda_galaxy.migration WHERE version=50")
			.fetch_one(&mut db)
			.await?;
	assert!(recorded.get("pending").is_none());
	drop(old);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL recovery of the system search indexes"]
async fn search_index_migration_resumes_and_refuses_untracked_indexes() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	one_system(&mut db).await?;

	// An upgraded store before 0062 starts, then resumes a build that an open
	// snapshot canceled.
	drop_search_indexes(&mut db).await?;
	migrate(&mut db).await?;
	let mut old = database.connect().await?;
	let mut snapshot = old.begin().await?;
	sqlx::raw_sql(
		"SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM edda_galaxy.entity",
	)
	.execute(&mut *snapshot)
	.await?;
	let error = migrate_online(&mut db).await.unwrap_err();
	assert!(format!("{error:#}").contains("lock timeout"), "{error:#}");
	snapshot.rollback().await?;
	migrate(&mut db).await?;
	migrate_online(&mut db).await?;

	// A valid first index survives the rebuild of an invalid second one.
	undo_drop(&mut db).await?;
	sqlx::raw_sql(
		"UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_system_described_xz'::regclass;
		 UPDATE edda_galaxy.migration
		 SET shape=jsonb_build_object('pending',(SELECT shape FROM edda_galaxy.migration WHERE version=50))
		 WHERE version=62",
	)
	.execute(&mut db)
	.await?;
	let oids = "SELECT 'edda_galaxy.galaxy_system_settled_xz'::regclass::oid::bigint,
		'edda_galaxy.galaxy_system_described_xz'::regclass::oid::bigint";
	let before: (i64, i64) = sqlx::query_as(oids).fetch_one(&mut db).await?;
	migrate_online(&mut db).await?;
	let after: (i64, i64) = sqlx::query_as(oids).fetch_one(&mut db).await?;
	assert_eq!(before.0, after.0);
	assert_ne!(before.1, after.1);
	undo_drop(&mut db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("DELETE FROM edda_galaxy.migration WHERE version=62")
		.execute(&mut *tx)
		.await?;
	let error = format!("{:#}", migrate(&mut tx).await.unwrap_err());
	assert!(
		error.contains("galaxy schema drift"),
		"untracked indexes must be refused: {error}"
	);
	tx.rollback().await?;

	// The documented rollback leaves a store that migrates again.
	drop_search_indexes(&mut db).await?;
	migrate_online(&mut db).await?;
	pg.stop().await?;
	Ok(())
}
