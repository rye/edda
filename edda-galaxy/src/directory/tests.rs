use super::{BOX, PREFIX, directory_box, directory_prefix};
use crate::{ingest_spansh_chunk, migrate, migrate_online, migration::undo_drop};
use anyhow::Result;
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use std::time::Instant;

async fn fixture(db: &mut PgConnection) -> Result<()> {
	let systems = [
		json!({"id64":1,"name":"Alpha One","coords":[0,9999,0],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":2,"name":"Alpha Two","coords":[2,0,0],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":3,"name":"Alpha Three","coords":[0,0,8],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":4,"name":"Alpha%literal","coords":[-3,0,5],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":5,"name":"Nearby outside","coords":[0,0,-1],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":8,"name":"Corner on edge","coords":[4,0,9],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":9,"name":"Under_score","coords":[100,0,100],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":10,"name":"UnderXscore","coords":[100,0,100],"date":"2025-01-02T00:00:00Z"}),
		json!({"id64":11,"name":"Back\\slash","coords":[100,0,100],"date":"2025-01-02T00:00:00Z"}),
	];
	ingest_spansh_chunk(db, &systems, "fixture").await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data)
		VALUES ('legacy','system','6','{\"name\":\"Alpha Legacy\",\"coords\":[0,0,0]}'),
		       ('live','station','7','{\"name\":\"Alpha Station\",\"coords\":[0,0,0]}')",
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn names(db: &mut PgConnection, prefix: &str) -> Result<Vec<String>> {
	Ok(directory_prefix(db, prefix, 50)
		.await?
		.into_iter()
		.map(|r| r.name)
		.collect())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL directory verification"]
async fn directory_queries_use_prefix_and_xz_indexes() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	fixture(&mut db).await?;
	migrate_online(&mut db).await?;
	let prefix = directory_prefix(&mut db, "aLpHa ", 2).await?;
	assert_eq!(prefix.len(), 2);
	assert_eq!(prefix[0].name, "Alpha One");
	assert_eq!(
		prefix[0].observed_at.as_deref(),
		Some("2025-01-02T00:00:00.000000000Z")
	);
	assert_eq!(names(&mut db, "Alpha%").await?, ["Alpha%literal"]);
	assert_eq!(names(&mut db, "under_").await?, ["Under_score"]);
	assert_eq!(names(&mut db, "BACK\\").await?, ["Back\\slash"]);
	assert_eq!(names(&mut db, "Back\\s%").await?, Vec::<String>::new());
	assert!(directory_prefix(&mut db, "", 50).await.is_err());
	let rows = directory_box(&mut db, [-4.0, 0.0, 4.0, 9.0], 50).await?;
	// Inclusive edges; Y is ignored; nearest the box center first.
	assert_eq!(
		rows.iter().map(|r| r.address.as_str()).collect::<Vec<_>>(),
		["4", "3", "1", "2", "8"]
	);
	assert!(
		directory_box(&mut db, [4.0, 0.0, -4.0, 9.0], 50)
			.await
			.is_err()
	);
	assert!(
		directory_box(&mut db, [0.0, 0.0, 0.0, 9.0], 50)
			.await
			.is_err()
	);

	// The tiny fixture would otherwise favor a sequential scan.
	sqlx::query("SET enable_seqscan=off")
		.execute(&mut db)
		.await?;
	let prefix_plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {PREFIX}"))
		.bind("Alpha%")
		.bind(50_i64)
		.fetch_all(&mut db)
		.await?;
	assert!(
		prefix_plan
			.iter()
			.any(|line| line.contains("galaxy_system_prefix") && line.contains("Index"))
	);
	let box_plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {BOX}"))
		.bind(-4.0)
		.bind(0.0)
		.bind(4.0)
		.bind(8.0)
		.bind(50_i64)
		.fetch_all(&mut db)
		.await?;
	assert!(
		box_plan
			.iter()
			.any(|line| line.contains("galaxy_system_xz") && line.contains("Index"))
	);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit release-build synthetic directory index cost measurement"]
async fn directory_index_cost() -> Result<()> {
	const ROWS: i64 = 131_072;
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	undo_drop(&mut db).await?;
	sqlx::query("SET statement_timeout='60s'")
		.execute(&mut db)
		.await?;
	// Model an upgraded store before 0050, with the earlier indexes retained.
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_prefix,edda_galaxy.galaxy_system_xz,
			edda_galaxy.galaxy_system_settled_xz,
			edda_galaxy.galaxy_system_described_xz;
		 DELETE FROM edda_galaxy.migration WHERE version IN (50,62)",
	)
	.execute(&mut db)
	.await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data)
		SELECT 'live','system',n::text,jsonb_build_object(
			'name','Fixture ' || lpad(n::text,8,'0'),
			'coords',jsonb_build_array(n % 500, n % 150, n / 500))
		FROM generate_series(1::bigint,$1) n",
	)
	.bind(ROWS)
	.execute(&mut db)
	.await?;

	let start = Instant::now();
	migrate_online(&mut db).await?;
	let elapsed = start.elapsed();
	let bytes: (i64, i64) = sqlx::query_as(
		"SELECT pg_relation_size('edda_galaxy.galaxy_system_prefix'),
		        pg_relation_size('edda_galaxy.galaxy_system_xz')",
	)
	.fetch_one(&mut db)
	.await?;
	println!(
		"rows={ROWS} elapsed_seconds={:.6} prefix_xz_bytes={bytes:?}",
		elapsed.as_secs_f64()
	);
	pg.stop().await?;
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
	fixture(&mut db).await?;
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
	assert_eq!(names(&mut db, "alpha one").await?, ["Alpha One"]);
	drop(old);
	pg.stop().await?;
	Ok(())
}
