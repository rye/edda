//! Migration 0059 renames the retained system record tables.
use anyhow::{Context, Result};
use edda_galaxy::{migrate, migrate_online};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};
use std::time::{Duration, Instant};

// Each test binary uses a different part of the fixture.
#[allow(dead_code)]
mod historical;

type Ledger = Vec<(i32, String, Value, String)>;

const POINT_READ: &str = "SELECT c.payload,s.ordinal FROM edda_galaxy.baseline_system s JOIN edda_galaxy.baseline_chunk c ON c.hash=s.chunk WHERE s.address=$1";

/// The documented rollback, taken from the operator guide so that it stays correct.
fn rollback_sql() -> Result<&'static str> {
	let guide = include_str!("../../docs/GALAXY-SYNC.md");
	let (_, section) = guide
		.split_once("## Rename the system record tables")
		.context("rename section")?;
	let (_, sql) = section.split_once("```sql\n").context("rollback block")?;
	Ok(sql.split_once("```").context("rollback block end")?.0)
}

async fn ledger(db: &mut PgConnection) -> Result<Ledger> {
	Ok(sqlx::query_as(
		"SELECT version,checksum,shape,xmin::text FROM edda_galaxy.migration ORDER BY version",
	)
	.fetch_all(db)
	.await?)
}

/// Names of every relation and constraint in the schema, with its relation kind.
async fn names(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT c.relkind::text||' '||c.relname FROM pg_class c
		 WHERE c.relnamespace='edda_galaxy'::regnamespace
		 UNION ALL
		 SELECT 'constraint '||t.conname FROM pg_constraint t
		 WHERE t.connamespace='edda_galaxy'::regnamespace
		 ORDER BY 1",
	)
	.fetch_all(db)
	.await?)
}

/// Storage identity of both tables and their indexes. It changes on a rewrite.
async fn storage(db: &mut PgConnection, like: &str) -> Result<Vec<(i64, i64)>> {
	Ok(sqlx::query_as(
		"SELECT c.oid::bigint,c.relfilenode::bigint FROM pg_class c
		 WHERE c.relnamespace='edda_galaxy'::regnamespace AND c.relkind IN ('r','i')
		   AND c.relname LIKE $1 ORDER BY 1",
	)
	.bind(like)
	.fetch_all(db)
	.await?)
}

async fn fill(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.baseline_chunk(hash,payload,raw_bytes,raw_system_bytes,entries,refs)
		SELECT 'chunk-'||n, decode('1f8b','hex'), 2, 1, 2, 1 FROM generate_series(1,64) n;
		INSERT INTO edda_galaxy.baseline_system(address,chunk,ordinal)
		SELECT n::text, 'chunk-'||n, 0 FROM generate_series(1,64) n",
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn timing(db: &mut PgConnection, process: &str, phase: &str) -> Result<()> {
	sqlx::query(
		"INSERT INTO edda_galaxy.write_timing
		SELECT w, w + interval '60 seconds', $1, '/synthetic', 'import', $2, 1, 1, 1, 1, 1, 1, 0,
			array_fill(0::bigint, ARRAY[32])
		FROM date_trunc('minute', now()) w",
	)
	.bind(process)
	.bind(phase)
	.execute(db)
	.await?;
	Ok(())
}

async fn timings(db: &mut PgConnection) -> Result<Vec<(String, String)>> {
	Ok(
		sqlx::query_as("SELECT process,phase FROM edda_galaxy.write_timing ORDER BY process,phase")
			.fetch_all(db)
			.await?,
	)
}

/// Statements from the release before the rename: importer, compaction, reads
/// and the maintenance preview.
async fn old_statements(db: &mut PgConnection) -> Result<()> {
	let (payload, ordinal): (Vec<u8>, i32) = sqlx::query_as(POINT_READ)
		.bind("1")
		.fetch_one(&mut *db)
		.await?;
	assert_eq!((payload.as_slice(), ordinal), (&[0x1f, 0x8b][..], 0));
	for expected in [1, 0] {
		let stored = sqlx::query("INSERT INTO edda_galaxy.baseline_chunk(hash,payload,raw_bytes,raw_system_bytes,entries) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
			.bind("new").bind(vec![1u8]).bind(1).bind(1).bind(2).execute(&mut *db).await?;
		assert_eq!(stored.rows_affected(), expected);
	}
	for chunk in ["chunk-2", "new"] {
		let written = sqlx::query(
			"INSERT INTO edda_galaxy.baseline_system(address,chunk,ordinal,source_digest,source_batch)
			 SELECT m.address,$2,m.ordinal-1,decode(i.digest,'hex'),CASE WHEN m.address=$5 THEN $6::text[] END
			 FROM unnest($1::text[]) WITH ORDINALITY AS m(address,ordinal)
			 LEFT JOIN unnest($3::text[], $4::text[]) i(address,digest) USING (address)
			 ON CONFLICT(address) DO UPDATE SET chunk=excluded.chunk,ordinal=excluded.ordinal,
			 source_digest=excluded.source_digest,source_batch=excluded.source_batch",
		)
		.bind(vec!["900", "901"])
		.bind(chunk)
		.bind(vec!["900"])
		.bind(vec!["ab"])
		.bind("900")
		.bind(vec!["batch", "evidence", "cutoff"])
		.execute(&mut *db)
		.await?;
		assert_eq!(written.rows_affected(), 2);
	}
	let (digest, batch): (Vec<u8>, Vec<String>) = sqlx::query_as(
		"SELECT source_digest,source_batch FROM edda_galaxy.baseline_system WHERE address='900'",
	)
	.fetch_one(&mut *db)
	.await?;
	assert_eq!((digest.as_slice(), batch.len()), (&[0xab][..], 3));
	let updated = sqlx::query(
		"UPDATE edda_galaxy.baseline_chunk c SET refs=c.refs+d.delta
		 FROM unnest($1::text[],$2::integer[]) d(hash,delta) WHERE c.hash=d.hash",
	)
	.bind(vec!["new"])
	.bind(vec![1])
	.execute(&mut *db)
	.await?;
	assert_eq!(updated.rows_affected(), 1);
	// Compaction: pick a fragmented chunk, move its members, and drop it.
	let fragmented: Vec<String> = sqlx::query_scalar("SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs>0 AND refs<entries ORDER BY hash LIMIT $1")
		.bind(100_i64).fetch_all(&mut *db).await?;
	assert_eq!(fragmented.len(), 65);
	let moved = sqlx::query(
		"UPDATE edda_galaxy.baseline_system s SET chunk=$2,ordinal=m.ordinal-1
		 FROM unnest($1::text[]) WITH ORDINALITY AS m(address,ordinal)
		 WHERE s.address=m.address",
	)
	.bind(vec!["900", "901"])
	.bind("chunk-1")
	.execute(&mut *db)
	.await?;
	assert_eq!(moved.rows_affected(), 2);
	sqlx::query("UPDATE edda_galaxy.baseline_chunk SET refs=refs+$2 WHERE hash=$1")
		.bind("new")
		.bind(-1)
		.execute(&mut *db)
		.await?;
	let deleted = sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE hash IN (SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs=0 ORDER BY hash LIMIT 100)")
		.execute(&mut *db).await?;
	assert_eq!(deleted.rows_affected(), 1);
	Ok(())
}

async fn undo_old_statements(db: &mut PgConnection) -> Result<()> {
	sqlx::query(
		"DELETE FROM edda_galaxy.system_record_location WHERE address = ANY('{900,901}'::text[])",
	)
	.execute(db)
	.await?;
	Ok(())
}

/// Drop what migrations after 0059 added, so that a rolled back store can be
/// compared with the earlier schema.
async fn drop_later_relations(db: &mut PgConnection, earlier: &[String]) -> Result<()> {
	// Migration 0061 only adds this column, and migration 0066 only sets this option.
	sqlx::raw_sql(
		"ALTER TABLE edda_galaxy.eddn_worker_status DROP COLUMN outcomes;
		ALTER TABLE edda_galaxy.entity RESET (autovacuum_analyze_scale_factor)",
	)
	.execute(&mut *db)
	.await?;
	for (prefix, kind) in [("r ", "TABLE"), ("i ", "INDEX")] {
		for name in names(db).await? {
			let Some(relation) = name.strip_prefix(prefix) else {
				continue;
			};
			if !earlier.contains(&name) {
				sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
					"DROP {kind} IF EXISTS edda_galaxy.{relation} CASCADE"
				)))
				.execute(&mut *db)
				.await?;
			}
		}
	}
	Ok(())
}

async fn upgraded_store(pg: &IsolatedPostgres) -> Result<(IsolatedDatabase, PgConnection)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	historical::install(&mut db, 58).await?;
	for version in [37, 38, 46, 50] {
		historical::install_online(&mut db, version).await?;
	}
	fill(&mut db).await?;
	Ok((database, db))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system record rename proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one store is followed through upgrade, old clients, rollback and repeat"
)]
async fn upgrade_keeps_storage_privileges_and_old_clients_and_rolls_back() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql(
		"CREATE ROLE record_reader NOLOGIN; CREATE ROLE \"record maintenance\" NOLOGIN;
		CREATE ROLE record_outsider NOLOGIN;
		CREATE SCHEMA edda_runtime;
		CREATE TABLE edda_runtime.role_binding(singleton boolean PRIMARY KEY, roles jsonb);
		INSERT INTO edda_runtime.role_binding VALUES(true,'{\"public_reader\":\"record_reader\"}')",
	)
	.execute(&mut db)
	.await?;
	historical::install(&mut db, 58).await?;
	for version in [37, 38, 46, 50] {
		historical::install_online(&mut db, version).await?;
	}
	fill(&mut db).await?;
	sqlx::raw_sql(
		"GRANT USAGE ON SCHEMA edda_galaxy TO \"record maintenance\", record_outsider;
		GRANT SELECT, INSERT, UPDATE, DELETE ON edda_galaxy.baseline_chunk TO \"record maintenance\";
		GRANT SELECT, INSERT, UPDATE ON edda_galaxy.baseline_system TO \"record maintenance\"",
	)
	.execute(&mut db)
	.await?;
	for phase in [
		"baseline_chunk",
		"baseline_system",
		"baseline_maintenance",
		"baseline_rebuild_partial",
		"baseline_rebuild_full",
		"commit",
	] {
		timing(&mut db, "a", phase).await?;
	}
	timing(&mut db, "both", "baseline_chunk").await?;
	timing(&mut db, "both", "record_chunk").await?;
	let old_timings = timings(&mut db).await?;
	let old_ledger = ledger(&mut db).await?;
	let old_names = names(&mut db).await?;
	let old_storage = storage(&mut db, "%baseline%").await?;
	assert_eq!(old_storage.len(), 7);
	// A client that connected before the migration, with a cached statement.
	let mut client = database.connect().await?;
	sqlx::query(POINT_READ)
		.bind("1")
		.fetch_one(&mut client)
		.await?;

	migrate(&mut db).await?;
	migrate_online(&mut db).await?;
	// Old clients and the rollback below need what migration 0064 dropped.
	historical::undo_drop(&mut db).await?;

	let current = ledger(&mut db).await?;
	assert!(current.iter().any(|row| row.0 == 59));
	assert!(old_ledger.iter().all(|row| current.contains(row)));
	let remaining: Vec<_> = names(&mut db)
		.await?
		.into_iter()
		.filter(|name| name.contains("baseline"))
		.collect();
	assert_eq!(remaining, ["v baseline_chunk", "v baseline_system"]);
	assert_eq!(storage(&mut db, "%system_record%").await?, old_storage);
	assert_eq!(
		timings(&mut db).await?,
		[
			("a", "commit"),
			("a", "record_chunk"),
			("a", "record_location"),
			("a", "record_maintenance"),
			("a", "record_rebuild_full"),
			("a", "record_rebuild_partial"),
			("both", "baseline_chunk"),
			("both", "record_chunk"),
		]
		.map(|(process, phase)| (process.to_owned(), phase.to_owned()))
	);
	migrate(&mut db).await?;
	assert_eq!(ledger(&mut db).await?, current);

	// Old clients keep working as the owner and with only their table grants.
	sqlx::query(POINT_READ)
		.bind("1")
		.fetch_one(&mut client)
		.await?;
	old_statements(&mut client).await?;
	undo_old_statements(&mut db).await?;
	let privileges = "SELECT bool_and(has_table_privilege(relation, p.privilege))
		FROM (VALUES
			('edda_galaxy.baseline_chunk', ARRAY['SELECT','INSERT','UPDATE','DELETE']),
			('edda_galaxy.baseline_system', ARRAY['SELECT','UPDATE'])
		) AS required(relation, privileges)
		CROSS JOIN LATERAL unnest(privileges) AS p(privilege)";
	for (role, writes, reads) in [
		("record maintenance", true, true),
		("record_reader", false, true),
		("record_outsider", false, false),
	] {
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("SET ROLE \"{role}\"")))
			.execute(&mut client)
			.await?;
		let allowed: bool = sqlx::query_scalar(privileges)
			.fetch_one(&mut client)
			.await?;
		assert_eq!(allowed, writes, "{role}");
		let read = sqlx::query(POINT_READ)
			.bind("1")
			.fetch_one(&mut client)
			.await;
		assert_eq!(read.is_ok(), reads, "{role}");
		if writes {
			old_statements(&mut client).await?;
			undo_old_statements(&mut db).await?;
		} else {
			assert!(
				sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE refs=0")
					.execute(&mut client)
					.await
					.is_err()
			);
		}
		sqlx::raw_sql("RESET ROLE").execute(&mut client).await?;
	}
	// Maintenance commands skip a view: they succeed without any effect.
	sqlx::raw_sql("VACUUM (ANALYZE) edda_galaxy.baseline_chunk")
		.execute(&mut client)
		.await?;
	let analyzed: bool = sqlx::query_scalar(
		"SELECT last_analyze IS NOT NULL FROM pg_stat_user_tables WHERE relname='system_record_chunk'",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(!analyzed);

	// The documented rollback restores the recorded state exactly.
	sqlx::raw_sql(rollback_sql()?).execute(&mut db).await?;
	let mut restored = ledger(&mut db).await?;
	restored.retain(|row| old_ledger.iter().any(|old| old.0 == row.0));
	assert_eq!(restored, old_ledger);
	assert_eq!(storage(&mut db, "%baseline%").await?, old_storage);
	assert_eq!(timings(&mut db).await?, old_timings);
	let mut tx = db.begin().await?;
	drop_later_relations(&mut tx, &old_names).await?;
	assert_eq!(names(&mut tx).await?, old_names);
	for version in historical::TRANSACTIONAL.into_iter().skip(1) {
		let (_, _, shape, _) = old_ledger
			.iter()
			.find(|row| row.0 == version)
			.context("recorded version")?;
		assert_eq!(historical::shape(&mut tx, version).await?, *shape);
	}
	assert_eq!(
		historical::shape(&mut tx, 36).await?,
		old_ledger
			.iter()
			.find(|row| row.0 == 50)
			.context("recorded version")?
			.2
	);
	tx.rollback().await?;
	old_statements(&mut client).await?;
	migrate(&mut db).await?;
	let repeated = ledger(&mut db).await?;
	let content = |rows: &Ledger| -> Vec<_> {
		rows.iter()
			.map(|row| (row.0, row.1.clone(), row.2.clone()))
			.collect()
	};
	assert_eq!(content(&repeated), content(&current));
	client.close().await?;
	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system record rename proof"]
async fn fresh_and_upgraded_stores_record_the_same_schema() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (_upgraded_database, mut upgraded) = upgraded_store(&pg).await?;
	migrate_online(&mut upgraded).await?;
	let fresh_database = pg.create_database().await?;
	let mut fresh = fresh_database.connect().await?;
	migrate_online(&mut fresh).await?;
	assert_eq!(names(&mut fresh).await?, names(&mut upgraded).await?);
	let strip = |rows: Ledger| -> Vec<_> {
		rows.into_iter()
			.map(|(version, checksum, shape, _)| (version, checksum, shape))
			.collect()
	};
	assert_eq!(
		strip(ledger(&mut fresh).await?),
		strip(ledger(&mut upgraded).await?)
	);
	fresh.close().await?;
	upgraded.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system record rename proof"]
async fn the_table_owner_keeps_access_when_another_role_migrates() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (_database, mut db) = upgraded_store(&pg).await?;
	sqlx::raw_sql(
		"CREATE ROLE \"record owner\";
		GRANT USAGE ON SCHEMA edda_galaxy TO \"record owner\";
		ALTER TABLE edda_galaxy.baseline_chunk OWNER TO \"record owner\";
		ALTER TABLE edda_galaxy.baseline_system OWNER TO \"record owner\"",
	)
	.execute(&mut db)
	.await?;
	migrate(&mut db).await?;
	sqlx::raw_sql("SET ROLE \"record owner\"")
		.execute(&mut db)
		.await?;
	old_statements(&mut db).await?;
	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system record rename proof"]
async fn partly_renamed_stores_are_refused() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (_database, mut db) = upgraded_store(&pg).await?;
	// New names without a recorded version, in whole or in part.
	let unrecorded = historical::migration(59)?;
	for change in [
		unrecorded.as_str(),
		"ALTER TABLE edda_galaxy.baseline_chunk RENAME TO system_record_chunk",
		"ALTER INDEX edda_galaxy.galaxy_baseline_unused RENAME TO galaxy_system_record_chunk_unused",
		"ALTER INDEX edda_galaxy.galaxy_baseline_system_chunk RENAME TO galaxy_system_record_location_chunk",
		"ALTER TABLE edda_galaxy.baseline_system RENAME CONSTRAINT baseline_system_chunk_fkey TO system_record_location_chunk_fkey",
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(change))
			.execute(&mut *tx)
			.await?;
		let error = migrate(&mut tx).await.unwrap_err().to_string();
		assert_eq!(
			error, "untracked galaxy system record names schema",
			"{change}"
		);
		tx.rollback().await?;
	}
	migrate(&mut db).await?;
	// A recorded version whose names or views are not all in place.
	let rollback = rollback_sql()?
		.replace("BEGIN;", "")
		.replace("COMMIT;", "")
		.replace("DELETE FROM edda_galaxy.migration WHERE version = 59;", "");
	for change in [
		rollback.as_str(),
		"ALTER INDEX edda_galaxy.galaxy_system_record_chunk_unused RENAME TO galaxy_baseline_unused",
		"ALTER INDEX edda_galaxy.galaxy_system_record_location_chunk RENAME TO galaxy_baseline_system_chunk",
		"ALTER TABLE edda_galaxy.system_record_location RENAME CONSTRAINT system_record_location_chunk_fkey TO baseline_system_chunk_fkey",
		"DROP VIEW edda_galaxy.baseline_system",
		"CREATE OR REPLACE VIEW edda_galaxy.baseline_chunk AS SELECT hash, payload, raw_bytes, raw_system_bytes, entries, refs FROM edda_galaxy.system_record_chunk WHERE refs>0",
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(change))
			.execute(&mut *tx)
			.await?;
		let error = migrate(&mut tx).await.unwrap_err().to_string();
		assert_eq!(
			error, "galaxy schema drift: system record names",
			"{change}"
		);
		tx.rollback().await?;
	}
	// The earlier recorded shapes still cover the renamed tables.
	for change in [
		"ALTER TABLE edda_galaxy.system_record_chunk ALTER COLUMN payload SET STORAGE EXTENDED",
		"CREATE INDEX extra ON edda_galaxy.system_record_chunk(refs)",
		"ALTER TABLE edda_galaxy.system_record_location DROP CONSTRAINT system_record_location_chunk_fkey, ADD CONSTRAINT system_record_location_chunk_fkey FOREIGN KEY(chunk) REFERENCES edda_galaxy.system_record_chunk(hash) ON DELETE CASCADE",
	] {
		let mut tx = db.begin().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(change))
			.execute(&mut *tx)
			.await?;
		let error = migrate(&mut tx).await.unwrap_err().to_string();
		assert_eq!(error, "galaxy schema drift", "{change}");
		tx.rollback().await?;
	}
	migrate(&mut db).await?;
	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system record rename proof"]
async fn a_busy_table_or_writer_leaves_the_store_unchanged() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (database, mut db) = upgraded_store(&pg).await?;
	timing(&mut db, "a", "baseline_chunk").await?;
	let before = (ledger(&mut db).await?, names(&mut db).await?);
	let mut other = database.connect().await?;
	let mut reader = database.connect().await?;
	for busy in [
		"SELECT pg_advisory_xact_lock(3671360037)",
		"LOCK TABLE edda_galaxy.baseline_chunk IN ACCESS SHARE MODE",
		"LOCK TABLE edda_galaxy.baseline_system IN ROW EXCLUSIVE MODE",
		// VACUUM and ANALYZE take this lock.
		"LOCK TABLE edda_galaxy.baseline_system IN SHARE UPDATE EXCLUSIVE MODE",
		"LOCK TABLE edda_galaxy.write_timing IN ROW EXCLUSIVE MODE",
	] {
		let mut tx = other.begin().await?;
		sqlx::raw_sql(busy).execute(&mut *tx).await?;
		let started = Instant::now();
		let (error, slowest) = tokio::join!(migrate(&mut db), async {
			// Reads must not queue behind the waiting migration.
			let mut slowest = Duration::ZERO;
			while started.elapsed() < Duration::from_millis(1500) {
				let read = Instant::now();
				sqlx::query(POINT_READ)
					.bind("1")
					.fetch_one(&mut reader)
					.await?;
				slowest = slowest.max(read.elapsed());
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
			anyhow::Ok(slowest)
		});
		let error = error.unwrap_err();
		assert!(
			error.to_string().contains(
				"migration 59 (system record names) requires a brief system record table lock"
			),
			"{busy}: {error:#}"
		);
		assert_eq!(
			error
				.downcast_ref::<sqlx::Error>()
				.and_then(sqlx::Error::as_database_error)
				.and_then(sqlx::error::DatabaseError::code)
				.as_deref(),
			Some("55P03"),
			"{busy}"
		);
		assert!(started.elapsed() >= Duration::from_secs(2), "{busy}");
		assert!(started.elapsed() < Duration::from_secs(10), "{busy}");
		assert!(slowest? < Duration::from_secs(1), "{busy}");
		tx.rollback().await?;
		assert_eq!((ledger(&mut db).await?, names(&mut db).await?), before);
		assert_eq!(
			timings(&mut db).await?,
			[("a".to_owned(), "baseline_chunk".to_owned())]
		);
	}
	// The attempt succeeds when the other transaction ends within the wait.
	let mut tx = other.begin().await?;
	sqlx::raw_sql("LOCK TABLE edda_galaxy.baseline_system IN ACCESS SHARE MODE")
		.execute(&mut *tx)
		.await?;
	let (migrated, released) = tokio::join!(migrate(&mut db), async {
		tokio::time::sleep(Duration::from_millis(500)).await;
		tx.rollback().await
	});
	migrated?;
	released?;
	reader.close().await?;
	other.close().await?;
	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system record rename proof"]
async fn a_pending_location_index_resumes_after_the_rename() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (_expected_database, mut expected) = upgraded_store(&pg).await?;
	migrate_online(&mut expected).await?;
	let shape = "SELECT shape FROM edda_galaxy.migration WHERE version=$1";
	let recorded: Value = sqlx::query_scalar(shape)
		.bind(50)
		.fetch_one(&mut expected)
		.await?;
	// The intent was recorded by an earlier release, which stopped before the
	// build, during it, or just before recording the finished index.
	for (build, usable) in [(false, false), (true, false), (true, true)] {
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		historical::install(&mut db, 58).await?;
		for version in [37, 38] {
			historical::install_online(&mut db, version).await?;
		}
		fill(&mut db).await?;
		let base = historical::shape(&mut db, 36).await?;
		historical::record(&mut db, 46, serde_json::json!({"pending":base})).await?;
		let mut oid = None;
		if build {
			sqlx::raw_sql(sqlx::AssertSqlSafe(historical::migration(46)?))
				.execute(&mut db)
				.await?;
			sqlx::query("UPDATE pg_index SET indisvalid=$1 WHERE indexrelid='edda_galaxy.galaxy_baseline_system_chunk'::regclass")
				.bind(usable).execute(&mut db).await?;
			oid = Some(
				sqlx::query_scalar::<_, i64>(
					"SELECT 'edda_galaxy.galaxy_baseline_system_chunk'::regclass::oid::bigint",
				)
				.fetch_one(&mut db)
				.await?,
			);
		}
		// The rename does not wait for the index, and tolerates the open intent.
		migrate(&mut db).await?;
		migrate(&mut db).await?;
		let pending: Value = sqlx::query_scalar(shape)
			.bind(46)
			.fetch_one(&mut db)
			.await?;
		assert!(pending.get("pending").is_some());
		migrate_online(&mut db).await?;
		let index = sqlx::query(
			"SELECT indexrelid::bigint,indisvalid AND indisready AND indislive,pg_get_indexdef(indexrelid)
			 FROM pg_index WHERE indexrelid='edda_galaxy.galaxy_system_record_location_chunk'::regclass",
		)
		.fetch_one(&mut db)
		.await?;
		assert!(index.get::<bool, _>(1));
		assert_eq!(
			index.get::<String, _>(2),
			"CREATE INDEX galaxy_system_record_location_chunk ON edda_galaxy.system_record_location USING btree (chunk)"
		);
		assert_eq!(oid == Some(index.get::<i64, _>(0)), usable);
		let complete: Value = sqlx::query_scalar(shape)
			.bind(50)
			.fetch_one(&mut db)
			.await?;
		assert_eq!(complete, recorded);
		assert_eq!(names(&mut db).await?, names(&mut expected).await?);
		db.close().await?;
	}
	expected.close().await?;
	pg.stop().await
}
