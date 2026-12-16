use super::*;
use edda_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection};
use std::time::Duration;

#[test]
fn catalog_preflight_names_and_bounds_are_closed() {
	let mut names = std::collections::BTreeSet::new();
	for name in TABLES
		.iter()
		.map(Table::relation)
		.chain(VIEWS.iter().copied())
		.chain([SEQUENCE])
		.chain(ADDITIVE_RELATIONS.iter().map(|&(_, name, _)| name))
	{
		assert!(names.insert(name));
		assert!(name.len() < 128);
		assert!(
			name.bytes()
				.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
		);
	}
	assert_eq!(names.len(), 60);
	assert_eq!(FUNCTIONS.len(), 4);
	assert_eq!(TABLES.iter().map(|t| t.columns.len()).sum::<usize>(), 171);
}
#[test]
fn additive_relations_track_registered_legacy_migrations() {
	let registered: std::collections::BTreeSet<i32> =
		edda_galaxy::additive_migration_versions().collect();
	let listed: std::collections::BTreeSet<i32> = ADDITIVE_RELATIONS
		.iter()
		.map(|&(version, _, _)| version)
		.collect();
	for version in &registered {
		assert!(
			listed.contains(version),
			"legacy galaxy migration {version} adds relations; register each one in ADDITIVE_RELATIONS by name and kind"
		);
	}
	for version in &listed {
		assert!(
			registered.contains(version),
			"ADDITIVE_RELATIONS lists migration {version}, which edda_galaxy does not register"
		);
	}
	for &(_, name, kind) in ADDITIVE_RELATIONS {
		assert!(name.starts_with("edda_galaxy."));
		assert!(matches!(kind, "r" | "S" | "v"));
	}
}
async fn begin(db: &mut PgConnection) -> anyhow::Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL search_path=pg_catalog,public;SET LOCAL row_security=off;SET LOCAL statement_timeout='10s';SET LOCAL lock_timeout='2s'").execute(&mut *tx).await?;
	Ok(tx)
}
async fn check(db: &mut PgConnection, whole: bool) -> anyhow::Result<bool> {
	let mut tx = begin(db).await?;
	let valid = if whole {
		inspect_catalog_and_privileges(&mut tx).await
	} else {
		inspect(&mut tx).await
	};
	let pass = valid.is_ok();
	if let Err(reason) = valid {
		eprintln!("catalog refusal: {reason}");
	}
	tx.rollback().await?;
	Ok(pass)
}
#[tokio::test]
#[ignore = "owned catalog/privilege prototype; <=64 generated app metadata rows,256MiB/120s"]
async fn catalog_agreement_and_complete_privileges_refuse_drift() -> anyhow::Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();
		let (mut allocated,mut logical,mut samples)=(0u64,0u64,0u64);
		let result={let watch=async {loop {
			let a=pg.allocated_footprint_bytes()?;let l=pg.footprint_bytes()?;allocated=allocated.max(a);logical=logical.max(l);samples+=1;
			if a>268_435_456||l>268_435_456 {return Err::<(),anyhow::Error>(anyhow::anyhow!("owned catalog allocation bound"));}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}};tokio::select!{r=proof(&pg)=>r,r=watch=>r}};
		let stopped=pg.stop().await;drop(pg);let cleanup=!root.exists();println!("{}",serde_json::json!({"proof":"closed_catalog_preflight","allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"cleanup_confirmed":cleanup,"limits":"cooperative periodic scans via existing owned-fixture counters; startup and synchronous pauses unsampled; no quota/absolute peak, extraction or capture"}));stopped?;anyhow::ensure!(cleanup&&samples>0,"owned cleanup/sampling incomplete");result
	}).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn proof(pg: &IsolatedPostgres) -> anyhow::Result<()> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
	edda_galaxy::tiered::migrate_tiered_through(
		&mut db,
		edda_galaxy::tiered::SNAPSHOT_TIERED_SCHEMA_VERSION,
	)
	.await?;
	let metadata: (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy.migration)+(SELECT count(*) FROM edda_galaxy_v1.migration)+(SELECT count(*) FROM edda_market.control),(SELECT sum(pg_column_size(shape)) FROM edda_galaxy_v1.migration)").fetch_one(&mut db).await?;
	anyhow::ensure!(
		metadata.0 <= 64 && metadata.1 <= 2 * 1024 * 1024,
		"generated metadata fixture bound"
	);
	assert!(check(&mut db, true).await?);
	// Physical dropped attribute slots are not logical stored columns.
	sqlx::raw_sql("ALTER TABLE edda_galaxy.entity ADD COLUMN owned_dropped text;ALTER TABLE edda_galaxy.entity DROP COLUMN owned_dropped").execute(&mut db).await?;
	assert!(check(&mut db, true).await?);
	for (change, undo) in [
		(
			"ALTER TABLE edda_galaxy.write_timing SET UNLOGGED",
			"ALTER TABLE edda_galaxy.write_timing SET LOGGED",
		),
		(
			"CREATE VIEW edda_galaxy.unregistered AS SELECT 1 AS v",
			"DROP VIEW edda_galaxy.unregistered",
		),
		(
			"CREATE SEQUENCE edda_galaxy.unregistered_seq",
			"DROP SEQUENCE edda_galaxy.unregistered_seq",
		),
		(
			"ALTER TABLE edda_galaxy.entity ENABLE ROW LEVEL SECURITY",
			"ALTER TABLE edda_galaxy.entity DISABLE ROW LEVEL SECURITY",
		),
		(
			"CREATE TABLE public.owned_inherited() INHERITS(edda_galaxy.entity)",
			"DROP TABLE public.owned_inherited",
		),
		(
			"ALTER TABLE edda_galaxy.system_record_location ADD COLUMN unregistered text",
			"ALTER TABLE edda_galaxy.system_record_location DROP COLUMN unregistered",
		),
		(
			"ALTER TABLE edda_galaxy_v1.source_descriptor ALTER COLUMN id SET GENERATED BY DEFAULT",
			"ALTER TABLE edda_galaxy_v1.source_descriptor ALTER COLUMN id SET GENERATED ALWAYS",
		),
		(
			"ALTER SEQUENCE edda_galaxy_v1.source_descriptor_id_seq CACHE 2",
			"ALTER SEQUENCE edda_galaxy_v1.source_descriptor_id_seq CACHE 1",
		),
	] {
		sqlx::raw_sql(change).execute(&mut db).await?;
		assert!(!check(&mut db, false).await?, "catalog drift accepted");
		sqlx::raw_sql(undo).execute(&mut db).await?;
		assert!(check(&mut db, true).await?);
	}
	// These changes roll back together, preserving the registered stored shape.
	for change in [
		"ALTER TABLE edda_galaxy_v1.source_descriptor ALTER COLUMN source TYPE text COLLATE \"C\"",
		"ALTER TABLE edda_galaxy_v1.station_detail DROP COLUMN parent_stamp",
		"ALTER TABLE edda_galaxy_v1.source_descriptor ALTER COLUMN source TYPE varchar",
		"ALTER TABLE edda_galaxy_v1.source_descriptor ALTER COLUMN source DROP NOT NULL",
		"ALTER TABLE edda_galaxy_v1.conversion_progress DROP CONSTRAINT conversion_progress_world_address_fkey;ALTER TABLE edda_galaxy_v1.conversion_progress ALTER COLUMN world TYPE text USING world::text",
		"ALTER TABLE edda_galaxy.entity DROP CONSTRAINT entity_pkey;ALTER TABLE edda_galaxy.entity ADD PRIMARY KEY(kind,world,key)",
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(change).execute(&mut *tx).await?;
		assert!(inspect(&mut tx).await.is_err());
		tx.rollback().await?;
		assert!(check(&mut db, true).await?);
	}
	// Additive relations are required exactly when their migration is recorded,
	// and surplus relations are reported as unregistered rather than miscounted.
	for (change, reason) in [
		(
			"CREATE TABLE edda_galaxy.unregistered_table(extractor text PRIMARY KEY)",
			"unregistered catalog relation",
		),
		(
			"CREATE VIEW edda_galaxy.unregistered AS SELECT 1 AS v",
			"unregistered catalog relation",
		),
		(
			"DELETE FROM edda_galaxy.migration WHERE version=48",
			"unregistered catalog relation",
		),
		(
			"DROP TABLE edda_galaxy.coverage_import_categories",
			"registered catalog relation missing",
		),
		(
			"ALTER TABLE edda_galaxy.coverage_snapshot ALTER COLUMN id DROP DEFAULT;DROP SEQUENCE edda_galaxy.coverage_snapshot_id_seq",
			"registered catalog relation missing",
		),
		(
			"DROP TABLE edda_galaxy.archive_receipt;CREATE VIEW edda_galaxy.archive_receipt AS SELECT 1 AS v",
			"catalog additive relation mismatch",
		),
		(
			"ALTER TABLE edda_galaxy.shard_import SET UNLOGGED",
			"catalog additive relation mismatch",
		),
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(change).execute(&mut *tx).await?;
		assert_eq!(inspect(&mut tx).await, Err(reason), "{change}");
		tx.rollback().await?;
	}
	assert!(check(&mut db, true).await?);
	// Migration 0064 drops two registered views, which may not come back.
	edda_galaxy::migrate_online(&mut db).await?;
	assert!(check(&mut db, true).await?);
	let mut tx = db.begin().await?;
	sqlx::raw_sql("CREATE VIEW edda_galaxy.baseline_chunk AS SELECT 1 AS v")
		.execute(&mut *tx)
		.await?;
	assert_eq!(inspect(&mut tx).await, Err("unregistered catalog relation"));
	tx.rollback().await?;
	// Effective per-column SELECT is sufficient; a table-level grant is unnecessary.
	sqlx::query("CREATE ROLE fixture_catalog_reader NOLOGIN")
		.execute(&mut db)
		.await?;
	sqlx::query(
		"GRANT USAGE ON SCHEMA edda_galaxy,edda_galaxy_v1,edda_market TO fixture_catalog_reader",
	)
	.execute(&mut db)
	.await?;
	for table in TABLES {
		let columns = table
			.columns
			.iter()
			.map(|c| c.name)
			.collect::<Vec<_>>()
			.join(",");
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"GRANT SELECT({columns}) ON TABLE {} TO fixture_catalog_reader",
			table.relation()
		)))
		.execute(&mut db)
		.await?;
	}
	sqlx::query(
		"GRANT SELECT ON SEQUENCE edda_galaxy_v1.source_descriptor_id_seq TO fixture_catalog_reader",
	)
	.execute(&mut db)
	.await?;
	assert!(role_check(&mut db).await?);
	for (revoke, grant) in [
		(
			"REVOKE SELECT(name) ON edda_galaxy_v1.system_index FROM fixture_catalog_reader",
			"GRANT SELECT(name) ON edda_galaxy_v1.system_index TO fixture_catalog_reader",
		),
		(
			"REVOKE SELECT ON SEQUENCE edda_galaxy_v1.source_descriptor_id_seq FROM fixture_catalog_reader",
			"GRANT SELECT ON SEQUENCE edda_galaxy_v1.source_descriptor_id_seq TO fixture_catalog_reader",
		),
		(
			"REVOKE USAGE ON SCHEMA edda_market FROM fixture_catalog_reader",
			"GRANT USAGE ON SCHEMA edda_market TO fixture_catalog_reader",
		),
		(
			"REVOKE USAGE ON SCHEMA public FROM PUBLIC",
			"GRANT USAGE ON SCHEMA public TO PUBLIC",
		),
		(
			"REVOKE EXECUTE ON FUNCTION public.cube_dim(public.cube) FROM PUBLIC",
			"GRANT EXECUTE ON FUNCTION public.cube_dim(public.cube) TO PUBLIC",
		),
	] {
		sqlx::raw_sql(revoke).execute(&mut db).await?;
		assert!(!role_check(&mut db).await?);
		sqlx::raw_sql(grant).execute(&mut db).await?;
		assert!(role_check(&mut db).await?);
	}
	// Sequence values are not read or certified by this catalog preflight.
	let (last, called): (i64, bool) =
		sqlx::query_as("SELECT last_value,is_called FROM edda_galaxy_v1.source_descriptor_id_seq")
			.fetch_one(&mut db)
			.await?;
	assert_eq!((last, called), (1, false));
	db.close().await?;
	Ok(())
}
async fn role_check(db: &mut PgConnection) -> anyhow::Result<bool> {
	let mut tx = begin(db).await?;
	sqlx::query("SET LOCAL ROLE fixture_catalog_reader")
		.execute(&mut *tx)
		.await?;
	let result = inspect_catalog_and_privileges(&mut tx).await;
	tx.rollback().await?;
	Ok(result.is_ok())
}
