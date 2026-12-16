//! Migration 0064 drops the X/Y index and the old record table names online.
use anyhow::Result;
use edda_galaxy::{migrate, migrate_online};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::Value;
use sqlx::{Connection, PgConnection};

// Each test binary uses a different part of the fixture.
#[allow(dead_code)]
mod historical;

type Ledger = Vec<(i32, String, Value, String)>;
const OLD_READ: &str = "SELECT count(*) FROM edda_galaxy.baseline_system s JOIN edda_galaxy.baseline_chunk c ON c.hash=s.chunk";
const XY_INDEX: &str = "CREATE INDEX galaxy_system_xy ON edda_galaxy.entity USING gist (point((data->'coords'->>0)::float8,(data->'coords'->>1)::float8)) WHERE world='live' AND kind='system' AND data ? 'coords'";

async fn ledger(db: &mut PgConnection) -> Result<Ledger> {
	Ok(sqlx::query_as(
		"SELECT version,checksum,shape,xmin::text FROM edda_galaxy.migration WHERE version<>64 ORDER BY version",
	)
	.fetch_all(db)
	.await?)
}

/// Whether 0064 is recorded as complete, if it has started.
async fn complete(db: &mut PgConnection) -> Result<Option<bool>> {
	Ok(sqlx::query_scalar(
		"SELECT NOT shape ? 'pending' FROM edda_galaxy.migration WHERE version=64",
	)
	.fetch_optional(db)
	.await?)
}

/// Relations that are there, with definitions, owners and privileges.
async fn catalog(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT concat_ws(' ', c.relkind, c.relname, pg_get_userbyid(c.relowner),
			(SELECT string_agg(item::text, ',' ORDER BY item::text) FROM unnest(c.relacl) item),
			CASE c.relkind WHEN 'i' THEN pg_get_indexdef(c.oid) || (SELECT indisvalid::text FROM pg_index WHERE indexrelid=c.oid) WHEN 'v' THEN pg_get_viewdef(c.oid) END)
		 FROM pg_class c WHERE relnamespace='edda_galaxy'::regnamespace AND relkind IN ('r','i','v')
		 ORDER BY c.relname::text COLLATE \"C\"",
	)
	.fetch_all(db)
	.await?)
}

async fn present(db: &mut PgConnection) -> Result<(bool, bool)> {
	Ok(sqlx::query_as(
		"SELECT to_regclass('edda_galaxy.galaxy_system_xy') IS NOT NULL,
			to_regclass('edda_galaxy.baseline_chunk') IS NOT NULL AND to_regclass('edda_galaxy.baseline_system') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}

/// Leave a store as the release before 0064 does: every other migration is
/// complete, including the transactional ones with a higher number.
async fn install_earlier(db: &mut PgConnection) -> Result<()> {
	historical::install(db, 58).await?;
	for version in [37, 38, 46, 50] {
		historical::install_online(db, version).await?;
	}
	migrate(db).await?;
	for statement in historical::migration(62)?.split_inclusive(";\n") {
		sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
			.execute(&mut *db)
			.await?;
	}
	let shape = sqlx::query_scalar(include_str!("../src/shape.sql"))
		.bind(36)
		.fetch_one(&mut *db)
		.await?;
	historical::record(db, 62, shape).await?;
	let versions: Vec<i32> =
		sqlx::query_scalar("SELECT version FROM edda_galaxy.migration ORDER BY version")
			.fetch_all(db)
			.await?;
	assert!(
		versions.ends_with(&[59, 60, 61, 62, 63, 65, 66, 67]),
		"{versions:?}"
	);
	Ok(())
}

async fn earlier_store(pg: &IsolatedPostgres) -> Result<(IsolatedDatabase, PgConnection)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	install_earlier(&mut db).await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.system_record_chunk VALUES('a','\\x00',1,1,1,1);
		INSERT INTO edda_galaxy.system_record_location(address,chunk,ordinal) VALUES('1','a',0);
		INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES('live','system','1','{\"coords\":[1,2,3]}')",
	)
	.execute(&mut db)
	.await?;
	Ok((database, db))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL proof of dropping superseded relations"]
async fn an_interrupted_drop_keeps_old_programs_working_and_resumes() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (database, mut db) = earlier_store(&pg).await?;
	let mut other = database.connect().await?;
	let before = ledger(&mut db).await?;

	// The ordinary migration command leaves everything in place.
	migrate(&mut db).await?;
	assert_eq!(complete(&mut db).await?, None);
	assert_eq!(present(&mut db).await?, (true, true));

	// A long transaction on the table stops the concurrent drop.
	let mut tx = other.begin().await?;
	sqlx::query("SELECT count(*) FROM edda_galaxy.entity")
		.execute(&mut *tx)
		.await?;
	let error = migrate_online(&mut db).await.unwrap_err();
	assert!(format!("{error:#}").contains("lock timeout"), "{error:#}");
	assert_eq!(complete(&mut db).await?, Some(false));
	migrate(&mut db).await?;
	sqlx::query(OLD_READ).execute(&mut db).await?;
	tx.rollback().await?;

	// A reader of an old name stops the second half. The index is gone, but the
	// views stay for as long as the version is not recorded as complete.
	let mut tx = other.begin().await?;
	sqlx::query(OLD_READ).execute(&mut *tx).await?;
	let error = migrate_online(&mut db).await.unwrap_err();
	assert!(format!("{error:#}").contains("lock timeout"), "{error:#}");
	assert_eq!(complete(&mut db).await?, Some(false));
	assert_eq!(present(&mut db).await?, (false, true));
	migrate(&mut db).await?;
	tx.rollback().await?;

	// Damage is still found while the version is pending.
	for change in [
		"DROP VIEW edda_galaxy.baseline_system",
		"DROP INDEX edda_galaxy.galaxy_system_xz",
		"CREATE INDEX galaxy_system_xy ON edda_galaxy.entity(key)",
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(change).execute(&mut *tx).await?;
		let error = format!("{:#}", migrate(&mut tx).await.unwrap_err());
		assert!(error.contains("galaxy schema drift"), "{change}: {error}");
		tx.rollback().await?;
	}

	migrate_online(&mut db).await?;
	assert_eq!(complete(&mut db).await?, Some(true));
	assert_eq!(present(&mut db).await?, (false, false));
	assert_eq!(ledger(&mut db).await?, before);
	migrate(&mut db).await?;
	migrate_online(&mut db).await?;
	assert!(sqlx::query(OLD_READ).execute(&mut other).await.is_err());

	// And once it is complete, when nothing it dropped may come back.
	for change in [
		"CREATE VIEW edda_galaxy.baseline_chunk AS SELECT * FROM edda_galaxy.system_record_chunk",
		XY_INDEX,
		"DROP INDEX edda_galaxy.galaxy_system_xz",
		"DELETE FROM edda_galaxy.migration WHERE version=64",
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(change).execute(&mut *tx).await?;
		let error = format!("{:#}", migrate(&mut tx).await.unwrap_err());
		assert!(error.contains("galaxy schema drift"), "{change}: {error}");
		tx.rollback().await?;
	}
	other.close().await?;
	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL proof of dropping superseded relations"]
async fn the_documented_rollback_works_from_every_state() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut setup = database.connect().await?;
	let mut other = database.connect().await?;
	sqlx::raw_sql(
		"CREATE ROLE drop_reader NOLOGIN; CREATE SCHEMA edda_runtime;
		CREATE TABLE edda_runtime.role_binding(singleton boolean PRIMARY KEY, roles jsonb);
		INSERT INTO edda_runtime.role_binding VALUES(true,'{\"public_reader\":\"drop_reader\"}')",
	)
	.execute(&mut setup)
	.await?;
	install_earlier(&mut setup).await?;
	let before = (ledger(&mut setup).await?, catalog(&mut setup).await?);
	assert!(
		before
			.1
			.iter()
			.any(|row| row.starts_with("v baseline_chunk") && row.contains("drop_reader=r"))
	);

	for left in [
		"complete",
		"index kept",
		"views kept",
		"build canceled",
		"only index built",
	] {
		let mut tx = other.begin().await?;
		match left {
			"index kept" => {
				sqlx::raw_sql("SELECT count(*) FROM edda_galaxy.entity")
					.execute(&mut *tx)
					.await?;
			}
			"views kept" => {
				sqlx::raw_sql(OLD_READ).execute(&mut *tx).await?;
			}
			_ => {}
		}
		let pending = left.ends_with("kept");
		assert_eq!(migrate_online(&mut setup).await.is_err(), pending, "{left}");
		tx.rollback().await?;
		assert_eq!(complete(&mut setup).await?, Some(!pending), "{left}");
		assert_eq!(
			present(&mut setup).await?,
			(left == "index kept", pending),
			"{left}"
		);
		// What a rollback leaves when it stops in or after the index build.
		if matches!(left, "build canceled" | "only index built") {
			sqlx::raw_sql(XY_INDEX).execute(&mut setup).await?;
			sqlx::query(
				"UPDATE pg_index SET indisvalid=$1 WHERE indexrelid='edda_galaxy.galaxy_system_xy'::regclass",
			)
			.bind(left == "only index built")
			.execute(&mut setup)
			.await?;
		}
		historical::undo_drop(&mut setup).await?;
		assert_eq!(complete(&mut setup).await?, None, "{left}");
		assert_eq!(
			(ledger(&mut setup).await?, catalog(&mut setup).await?),
			before,
			"{left}"
		);
		migrate(&mut setup).await?;
	}
	// Undoing it twice is harmless.
	historical::undo_drop(&mut setup).await?;
	assert_eq!(catalog(&mut setup).await?, before.1);
	other.close().await?;
	setup.close().await?;
	pg.stop().await
}
