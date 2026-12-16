use super::*;
use crate::test_footprint as footprint;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use std::time::Duration;

async fn install_40(db: &mut PgConnection) -> Result<Vec<(i32, String, Value)>> {
	crate::migrate(db).await?;
	sqlx::raw_sql(SQL).execute(&mut *db).await?;
	sqlx::query(
		"INSERT INTO edda_market.control VALUES(true,1073741824,'2026-11-01T00:00:00.000000000Z',0)",
	)
	.execute(&mut *db)
	.await?;
	for (version, delta) in [(39, None), (40, Some(RECOVERY_SQL))] {
		if let Some(delta) = delta {
			sqlx::raw_sql(delta).execute(&mut *db).await?;
		}
		let value = shape(db).await?;
		sqlx::query("INSERT INTO edda_galaxy_v1.migration VALUES($1,$2,$3)")
			.bind(version)
			.bind(checksum(version))
			.bind(value)
			.execute(&mut *db)
			.await?;
	}
	check(db).await?;
	history(db).await
}
async fn history(db: &mut PgConnection) -> Result<Vec<(i32, String, Value)>> {
	Ok(sqlx::query_as(
		"SELECT version,checksum,shape FROM edda_galaxy_v1.migration WHERE version<=40 ORDER BY version",
	)
	.fetch_all(db)
	.await?)
}
async fn still_40(db: &mut PgConnection, before: &[(i32, String, Value)]) -> Result<()> {
	assert_eq!(history(db).await?, before);
	let state:(i64,bool)=sqlx::query_as("SELECT (SELECT max(version) FROM edda_galaxy_v1.migration)::bigint,EXISTS(SELECT FROM pg_attribute WHERE attrelid='edda_galaxy_v1.conversion_progress'::regclass AND attname='conversion_binding' AND NOT attisdropped)").fetch_one(&mut *db).await?;
	assert_eq!(state, (40, false));
	assert_eq!(check(db).await?, 40);
	Ok(())
}
#[tokio::test]
#[ignore = "exact owned 0041 migration rollback proof; <=8 synthetic rows, 256 MiB/120 seconds"]
async fn conversion_binding_upgrade_preserves_history_and_rolls_back() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=IsolatedPostgres::start().await?;
		let monitor=footprint::Monitor::start(pg.root().into(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=proof(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
		println!("{}",json!({"proof":"conversion_binding_migration","cluster":monitor.summary()}));
		drop(monitor);pg.stop().await?;result
	}).await??;
	Ok(())
}
async fn proof(pg: &IsolatedPostgres) -> Result<()> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let before = install_40(&mut db).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.system_index(world,address,name,x,y,z) VALUES('live','1','Synthetic',0,0,0)").execute(&mut db).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.conversion_progress(world,address,legacy_chunk,legacy_ordinal) VALUES('live','1','historical-unverified-token',0)").execute(&mut db).await?;
	let mut blocker = database.connect().await?;
	for lock in [import_protocol::IMPORT_ADVISORY_LOCK, 3_671_360_037] {
		sqlx::query("SELECT pg_advisory_lock($1)")
			.bind(lock)
			.execute(&mut blocker)
			.await?;
		assert!(migrate_tiered(&mut db).await.is_err());
		still_40(&mut db, &before).await?;
		sqlx::query("SELECT pg_advisory_unlock($1)")
			.bind(lock)
			.execute(&mut blocker)
			.await?;
	}
	// Fail after ALTER has taken effect, before a ledger row can be committed.
	sqlx::raw_sql("CREATE FUNCTION public.fixture_conversion_fault() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN IF EXISTS(SELECT FROM pg_attribute WHERE attrelid='edda_galaxy_v1.conversion_progress'::regclass AND attname='conversion_binding' AND NOT attisdropped) THEN RAISE EXCEPTION 'owned 0041 fault'; END IF; END $$; CREATE EVENT TRIGGER fixture_conversion_fault ON ddl_command_end EXECUTE FUNCTION public.fixture_conversion_fault()")
		.execute(&mut db).await?;
	assert!(migrate_tiered(&mut db).await.is_err());
	still_40(&mut db, &before).await?;
	sqlx::raw_sql(
		"DROP EVENT TRIGGER fixture_conversion_fault; DROP FUNCTION public.fixture_conversion_fault()",
	)
	.execute(&mut db)
	.await?;
	cancellation(&database, &mut db, &mut blocker, &before).await?;
	migrate_tiered_through(&mut db, 41).await?;
	migrate_tiered_through(&mut db, 41).await?;
	assert_eq!(history(&mut db).await?, before);
	let row:(String,i32,Option<Vec<u8>>)=sqlx::query_as("SELECT legacy_chunk,legacy_ordinal,conversion_binding FROM edda_galaxy_v1.conversion_progress WHERE world='live' AND address='1'").fetch_one(&mut db).await?;
	assert_eq!(row, ("historical-unverified-token".into(), 0, None));
	// Exactly 32 bytes or NULL, including preexisting unbound rows.
	for bytes in [0usize, 31, 33] {
		assert!(
			sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET conversion_binding=$1")
				.bind(vec![0u8; bytes])
				.execute(&mut db)
				.await
				.is_err()
		);
	}
	sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET conversion_binding=$1")
		.bind(vec![7u8; 32])
		.execute(&mut db)
		.await?;
	assert_eq!(check(&mut db).await?, 41);
	for (alter, undo) in [
		(
			"ALTER TABLE edda_galaxy_v1.conversion_progress ALTER COLUMN conversion_binding SET DEFAULT decode(repeat('ab',32),'hex')",
			"ALTER TABLE edda_galaxy_v1.conversion_progress ALTER COLUMN conversion_binding DROP DEFAULT",
		),
		(
			"ALTER TABLE edda_galaxy_v1.conversion_progress DROP CONSTRAINT conversion_progress_binding_sha256; ALTER TABLE edda_galaxy_v1.conversion_progress ADD CONSTRAINT conversion_progress_binding_sha256 CHECK (conversion_binding IS NULL OR octet_length(conversion_binding)>=32)",
			"ALTER TABLE edda_galaxy_v1.conversion_progress DROP CONSTRAINT conversion_progress_binding_sha256; ALTER TABLE edda_galaxy_v1.conversion_progress ADD CONSTRAINT conversion_progress_binding_sha256 CHECK (conversion_binding IS NULL OR octet_length(conversion_binding)=32)",
		),
	] {
		sqlx::raw_sql(alter).execute(&mut db).await?;
		// Even a forged latest shape cannot bless an altered 0041 transition.
		let forged = shape(&mut db).await?;
		sqlx::query("UPDATE edda_galaxy_v1.migration SET shape=$1 WHERE version=41")
			.bind(forged)
			.execute(&mut db)
			.await?;
		assert!(check(&mut db).await.is_err());
		assert!(migrate_tiered(&mut db).await.is_err());
		sqlx::raw_sql(undo).execute(&mut db).await?;
		let restored = shape(&mut db).await?;
		sqlx::query("UPDATE edda_galaxy_v1.migration SET shape=$1 WHERE version=41")
			.bind(restored)
			.execute(&mut db)
			.await?;
		assert_eq!(check(&mut db).await?, 41);
	}
	println!(
		"{}",
		json!({"old_39_40_rows_unchanged":true,"unbound_rows_preserved":true,"source_and_legacy_lock_refusals":true,"ddl_fault_and_task_cancel_rollback":true,"binding_lengths_checked":true,"exact_41_delta_checked_against_saved_40":true})
	);
	blocker.close().await?;
	db.close().await?;
	Ok(())
}
async fn cancellation(
	database: &IsolatedDatabase,
	db: &mut PgConnection,
	blocker: &mut PgConnection,
	before: &[(i32, String, Value)],
) -> Result<()> {
	const GATE: i64 = 3_671_369_041;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE FUNCTION public.fixture_conversion_pause() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN IF EXISTS(SELECT FROM pg_attribute WHERE attrelid='edda_galaxy_v1.conversion_progress'::regclass AND attname='conversion_binding' AND NOT attisdropped) THEN PERFORM pg_advisory_xact_lock({GATE}); END IF; END $$; CREATE EVENT TRIGGER fixture_conversion_pause ON ddl_command_end EXECUTE FUNCTION public.fixture_conversion_pause()")))
		.execute(&mut *db).await?;
	sqlx::query("SELECT pg_advisory_lock($1)")
		.bind(GATE)
		.execute(&mut *blocker)
		.await?;
	let mut actor = database.connect().await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut actor)
		.await?;
	let local = tokio::task::LocalSet::new();
	local
		.run_until(async {
			let actor = tokio::task::spawn_local(async move { migrate_tiered(&mut actor).await });
			tokio::time::timeout(Duration::from_secs(5), async {
				loop {
					let waiting: bool = sqlx::query_scalar(
						"SELECT EXISTS(SELECT FROM pg_locks WHERE pid=$1 AND locktype='advisory' AND NOT granted)",
					)
					.bind(pid)
					.fetch_one(&mut *blocker)
					.await?;
					if waiting {
						break Ok::<_, anyhow::Error>(());
					}
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
			})
			.await??;
			actor.abort();
			assert!(actor.await.unwrap_err().is_cancelled());
			sqlx::query("SELECT pg_advisory_unlock($1)")
				.bind(GATE)
				.execute(&mut *blocker)
				.await?;
			// Closing the actor socket need not unwind a blocked backend immediately.
			// Once our own gate opens, wait for that owned session to leave before audit.
			tokio::time::timeout(Duration::from_secs(5), async {
				loop {
					let present: bool = sqlx::query_scalar(
						"SELECT EXISTS(SELECT FROM pg_stat_activity WHERE pid=$1)",
					)
					.bind(pid)
					.fetch_one(&mut *blocker)
					.await?;
					if !present {
						break Ok::<_, anyhow::Error>(());
					}
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
			})
			.await??;
			Ok::<_, anyhow::Error>(())
		})
		.await?;
	still_40(db, before).await?;
	sqlx::raw_sql(
		"DROP EVENT TRIGGER fixture_conversion_pause; DROP FUNCTION public.fixture_conversion_pause()",
	)
	.execute(db)
	.await?;
	Ok(())
}
