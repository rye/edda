use anyhow::Result;
use edda_galaxy::{migrate, migrate_online};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

// Each test binary uses a different part of the fixture.
#[allow(dead_code)]
mod historical;

async fn install_historical_index(db: &mut PgConnection, version: i32, sql: &str) -> Result<()> {
	sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
		.execute(&mut *db)
		.await?;
	let shape: Value = sqlx::query_scalar(include_str!("../src/shape.sql"))
		.bind(36)
		.fetch_one(&mut *db)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy.migration VALUES($1,$2,$3)")
		.bind(version)
		.bind(format!("{:x}", Sha256::digest(sql.as_bytes())))
		.bind(shape)
		.execute(db)
		.await?;
	Ok(())
}

async fn restore_version_38_intent(db: &mut PgConnection) -> Result<()> {
	historical::undo_drop(db).await?;
	// Recreate an interruption before 38 was finalized or 46 started.
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_record_location_chunk, edda_galaxy.galaxy_system_prefix, edda_galaxy.galaxy_system_xz, edda_galaxy.galaxy_system_settled_xz, edda_galaxy.galaxy_system_described_xz;
		DELETE FROM edda_galaxy.migration WHERE version IN (46,50,62);
		UPDATE edda_galaxy.migration
		SET shape=jsonb_build_object('pending',(SELECT shape FROM edda_galaxy.migration WHERE version=37))
		WHERE version=38",
	)
	.execute(db)
	.await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL online DDL lifecycle proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn online_keys_migration() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut writer = database.connect().await?;
	migrate(&mut db).await?;
	let settings: (String,String,String) = sqlx::query_as("SELECT current_setting('lock_timeout'),current_setting('statement_timeout'),current_setting('search_path')").fetch_one(&mut db).await?;
	let old: (String, Value) =
		sqlx::query_as("SELECT checksum,shape FROM edda_galaxy.migration WHERE version=36")
			.fetch_one(&mut db)
			.await?;
	let volatility: String = sqlx::query_scalar("SELECT provolatile::text FROM pg_proc WHERE oid='jsonb_path_query_array(jsonb,jsonpath,jsonb,boolean)'::regprocedure").fetch_one(&mut db).await?;
	assert_eq!(volatility, "i");
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES('live','station','1',$1),('legacy','station','2',$1),('live','system','3',$1)").bind(json!({"market":{"commodities":{"gold":{"stock":10,"buyPrice":123},"silver":{"stock":20}}}})).execute(&mut db).await?;
	// No adoption even of an exact valid index without persisted intent.
	sqlx::raw_sql(include_str!(
		"../../migrations/0037_galaxy_commodity_keys.sql"
	))
	.execute(&mut db)
	.await?;
	assert!(migrate_online(&mut db).await.is_err());
	sqlx::query("DROP INDEX CONCURRENTLY edda_galaxy.galaxy_station_commodity_keys")
		.execute(&mut db)
		.await?;
	// A writer spanning the concurrent build forces a bounded, recoverable failure.
	let mut tx = writer.begin().await?;
	sqlx::query("UPDATE edda_galaxy.entity SET data=data WHERE key='1'")
		.execute(&mut *tx)
		.await?;
	assert!(migrate_online(&mut db).await.is_err());
	let restored: (String,String,String) = sqlx::query_as("SELECT current_setting('lock_timeout'),current_setting('statement_timeout'),current_setting('search_path')").fetch_one(&mut db).await?;
	assert_eq!(settings, restored);
	let invalid: bool = sqlx::query_scalar("SELECT NOT indisvalid FROM pg_index WHERE indexrelid='edda_galaxy.galaxy_station_commodity_keys'::regclass").fetch_one(&mut db).await?;
	assert!(invalid);
	tx.rollback().await?;
	// Pending target intent never masks invalidity of an older tracked index.
	let mut tx = db.begin().await?;
	sqlx::query("UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_system_name'::regclass").execute(&mut *tx).await?;
	assert!(migrate(&mut tx).await.is_err());
	tx.rollback().await?;
	migrate_online(&mut db).await?;
	restore_version_38_intent(&mut db).await?;
	migrate_online(&mut db).await?;
	migrate(&mut db).await?;
	let retained: (String, Value) =
		sqlx::query_as("SELECT checksum,shape FROM edda_galaxy.migration WHERE version=36")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(old, retained);
	let count = "SELECT count(*) FROM edda_galaxy.entity WHERE world='live' AND kind='station' AND jsonb_path_query_array(data,'$.market.commodities ? (@.type() == \"object\").keyvalue().key'::jsonpath) ? $1";
	for (symbol, expected) in [("gold", 1i64), ("silver", 1), ("123", 0), ("stock", 0)] {
		assert_eq!(
			sqlx::query_scalar::<_, i64>(count)
				.bind(symbol)
				.fetch_one(&mut db)
				.await?,
			expected
		);
	}
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key) SELECT 'live','station','filler-'||g FROM generate_series(1,3000) g").execute(&mut db).await?;
	sqlx::query("ANALYZE edda_galaxy.entity")
		.execute(&mut db)
		.await?;
	sqlx::query("SET enable_seqscan=off")
		.execute(&mut db)
		.await?;
	let plan: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"EXPLAIN (FORMAT JSON) {count}"
	)))
	.bind("gold")
	.fetch_one(&mut db)
	.await?;
	assert!(
		plan.to_string().contains("galaxy_station_commodity_keys"),
		"{plan}"
	);
	for commodities in [json!({"silver":{"stock":999}}), json!({}), Value::Null] {
		sqlx::query("UPDATE edda_galaxy.entity SET data=jsonb_build_object('market',jsonb_build_object('commodities',$1::jsonb)) WHERE key='1'").bind(commodities).execute(&mut db).await?;
		assert_eq!(
			sqlx::query_scalar::<_, i64>(count)
				.bind("gold")
				.fetch_one(&mut db)
				.await?,
			0
		);
	}
	// Genuine drift and invalid metadata are not silently repaired.
	sqlx::query("CREATE INDEX unrelated ON edda_galaxy.entity(key)")
		.execute(&mut db)
		.await?;
	assert!(migrate_online(&mut db).await.is_err());
	sqlx::query("DROP INDEX edda_galaxy.unrelated")
		.execute(&mut db)
		.await?;
	let mut tx = db.begin().await?;
	assert!(migrate_online(&mut tx).await.is_err());
	tx.rollback().await?;
	migrate(&mut db).await?;
	sqlx::query("BEGIN").execute(&mut db).await?;
	sqlx::query("UPDATE edda_galaxy.entity SET data='{}' WHERE key='2'")
		.execute(&mut db)
		.await?;
	assert!(migrate_online(&mut db).await.is_err());
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	let preserved: bool =
		sqlx::query_scalar("SELECT data <> '{}'::jsonb FROM edda_galaxy.entity WHERE key='2'")
			.fetch_one(&mut db)
			.await?;
	assert!(preserved);
	drop(db);
	drop(writer);
	drop(database);
	drop(pg);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL online DDL lifecycle proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn online_address_migration() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut writer = database.connect().await?;
	migrate(&mut db).await?;
	// Install the historical 0037 shape exactly as an existing deployment did.
	install_historical_index(
		&mut db,
		37,
		include_str!("../../migrations/0037_galaxy_commodity_keys.sql"),
	)
	.await?;
	let history: Vec<(i32, String, Value)> =
		sqlx::query_as("SELECT version,checksum,shape FROM edda_galaxy.migration ORDER BY version")
			.fetch_all(&mut db)
			.await?;
	sqlx::raw_sql(
		"SET lock_timeout='731ms'; SET statement_timeout='43s'; SET search_path='public, pg_catalog'",
	)
	.execute(&mut db)
	.await?;
	let settings: (String,String,String) = sqlx::query_as("SELECT current_setting('lock_timeout'),current_setting('statement_timeout'),current_setting('search_path')").fetch_one(&mut db).await?;
	// Even an exact valid address index is unowned without the ledger intent.
	sqlx::raw_sql(include_str!(
		"../../migrations/0038_galaxy_station_address.sql"
	))
	.execute(&mut db)
	.await?;
	assert!(migrate_online(&mut db).await.is_err());
	sqlx::query("DROP INDEX CONCURRENTLY edda_galaxy.galaxy_station_address")
		.execute(&mut db)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES('live','station','a','{\"position\":{\"systemAddress\":\"18446744073709551615\"}}'),('legacy','station','b','{\"position\":{\"systemAddress\":\"18446744073709551615\"}}')").execute(&mut db).await?;
	let mut tx = writer.begin().await?;
	sqlx::query("UPDATE edda_galaxy.entity SET data=data WHERE key='a'")
		.execute(&mut *tx)
		.await?;
	assert!(migrate_online(&mut db).await.is_err());
	let invalid: bool = sqlx::query_scalar("SELECT NOT indisvalid FROM pg_index WHERE indexrelid='edda_galaxy.galaxy_station_address'::regclass").fetch_one(&mut db).await?;
	assert!(invalid);
	tx.rollback().await?;
	// A pending 0038 must not conceal damage to the older 0037 index.
	let mut tx = db.begin().await?;
	sqlx::query("UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_station_commodity_keys'::regclass").execute(&mut *tx).await?;
	assert!(migrate(&mut tx).await.is_err());
	tx.rollback().await?;
	// A similarly named INVALID object with a different definition is never dropped.
	sqlx::query("DROP INDEX CONCURRENTLY edda_galaxy.galaxy_station_address")
		.execute(&mut db)
		.await?;
	sqlx::query("CREATE INDEX galaxy_station_address ON edda_galaxy.entity(key)")
		.execute(&mut db)
		.await?;
	sqlx::query("UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_station_address'::regclass").execute(&mut db).await?;
	assert!(migrate_online(&mut db).await.is_err());
	let wrong: String = sqlx::query_scalar(
		"SELECT pg_get_indexdef('edda_galaxy.galaxy_station_address'::regclass)",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(wrong.contains("(key)"));
	sqlx::query("DROP INDEX CONCURRENTLY edda_galaxy.galaxy_station_address")
		.execute(&mut db)
		.await?;
	// Retry an owned exact INVALID build, then finalize a valid interrupted build.
	sqlx::raw_sql(include_str!(
		"../../migrations/0038_galaxy_station_address.sql"
	))
	.execute(&mut db)
	.await?;
	sqlx::query("UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_station_address'::regclass").execute(&mut db).await?;
	migrate_online(&mut db).await?;
	restore_version_38_intent(&mut db).await?;
	let oid: i64 =
		sqlx::query_scalar("SELECT 'edda_galaxy.galaxy_station_address'::regclass::oid::bigint")
			.fetch_one(&mut db)
			.await?;
	migrate_online(&mut db).await?;
	assert_eq!(
		oid,
		sqlx::query_scalar::<_, i64>(
			"SELECT 'edda_galaxy.galaxy_station_address'::regclass::oid::bigint"
		)
		.fetch_one(&mut db)
		.await?
	);
	let retained: Vec<(i32, String, Value)> = sqlx::query_as(
		"SELECT version,checksum,shape FROM edda_galaxy.migration WHERE version NOT IN (38,46,50,62,64) ORDER BY version",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(history, retained);
	let restored: (String,String,String) = sqlx::query_as("SELECT current_setting('lock_timeout'),current_setting('statement_timeout'),current_setting('search_path')").fetch_one(&mut db).await?;
	assert_eq!(settings, restored);
	// Altered historical shapes are detected even when the latest catalog matches.
	let mut tx = db.begin().await?;
	sqlx::query(
		"UPDATE edda_galaxy.migration SET shape=jsonb_set(shape,'{indexes}','[]') WHERE version=37",
	)
	.execute(&mut *tx)
	.await?;
	assert!(migrate(&mut tx).await.is_err());
	tx.rollback().await?;
	sqlx::query("SET enable_seqscan=off")
		.execute(&mut db)
		.await?;
	let query = "SELECT key FROM edda_galaxy.entity WHERE world='live' AND kind='station' AND data->'position'->>'systemAddress'=$1";
	let plan: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"EXPLAIN (FORMAT JSON) {query}"
	)))
	.bind("18446744073709551615")
	.fetch_one(&mut db)
	.await?;
	assert!(
		plan.to_string().contains("galaxy_station_address"),
		"{plan}"
	);
	let keys: Vec<String> = sqlx::query_scalar(query)
		.bind("18446744073709551615")
		.fetch_all(&mut db)
		.await?;
	assert_eq!(keys, ["a"]);
	// Literal BEGIN must retain both transaction-local settings and writes.
	sqlx::raw_sql(
		"BEGIN; SET LOCAL lock_timeout='911ms'; UPDATE edda_galaxy.entity SET data='{}' WHERE key='a'",
	)
	.execute(&mut db)
	.await?;
	assert!(migrate_online(&mut db).await.is_err());
	assert_eq!(
		sqlx::query_scalar::<_, String>("SHOW lock_timeout")
			.fetch_one(&mut db)
			.await?,
		"911ms"
	);
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	assert_eq!(
		sqlx::query_scalar::<_, String>(query)
			.bind("18446744073709551615")
			.fetch_one(&mut db)
			.await?,
		"a"
	);
	migrate(&mut db).await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL online DDL lifecycle proof"]
async fn online_record_location_migration() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut writer = database.connect().await?;
	migrate(&mut db).await?;
	install_historical_index(
		&mut db,
		37,
		include_str!("../../migrations/0037_galaxy_commodity_keys.sql"),
	)
	.await?;
	install_historical_index(
		&mut db,
		38,
		include_str!("../../migrations/0038_galaxy_station_address.sql"),
	)
	.await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.system_record_chunk(hash,payload,raw_bytes,raw_system_bytes,entries,refs)
		SELECT 'chunk-'||n, decode('00','hex'), 1, 1, 1, 1 FROM generate_series(1,4096) n;
		INSERT INTO edda_galaxy.system_record_location(address,chunk,ordinal)
		SELECT n::text, 'chunk-'||n, 0 FROM generate_series(1,4096) n;
		ANALYZE edda_galaxy.system_record_location",
	)
	.execute(&mut db)
	.await?;

	let index_state = "SELECT indexrelid::bigint, indisvalid AND indisready AND indislive
		FROM pg_index WHERE indexrelid='edda_galaxy.galaxy_system_record_location_chunk'::regclass";
	// Block the concurrent build after it records its intent, leaving an invalid index to retry.
	let mut tx = writer.begin().await?;
	sqlx::query("UPDATE edda_galaxy.system_record_location SET ordinal=0 WHERE address='1'")
		.execute(&mut *tx)
		.await?;
	assert!(migrate_online(&mut db).await.is_err());
	let (invalid_oid, valid): (i64, bool) = sqlx::query_as(index_state).fetch_one(&mut db).await?;
	assert!(!valid);
	tx.rollback().await?;

	migrate_online(&mut db).await?;
	migrate(&mut db).await?;
	let index: (i64, bool) = sqlx::query_as(index_state).fetch_one(&mut db).await?;
	assert!(index.1);
	assert_ne!(index.0, invalid_oid);
	let history_sql =
		"SELECT version,checksum,shape,xmin::text FROM edda_galaxy.migration ORDER BY version";
	let history: Vec<(i32, String, Value, String)> =
		sqlx::query_as(history_sql).fetch_all(&mut db).await?;
	let versions: Vec<_> = history.iter().map(|row| row.0).collect();
	assert_eq!(
		versions,
		[
			36, 37, 38, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 56, 57, 58, 59, 60, 61, 62, 63,
			64, 65, 66, 67
		]
	);

	migrate_online(&mut db).await?;
	let retained: Vec<(i32, String, Value, String)> =
		sqlx::query_as(history_sql).fetch_all(&mut db).await?;
	let retained_index: (i64, bool) = sqlx::query_as(index_state).fetch_one(&mut db).await?;
	assert_eq!(history, retained);
	assert_eq!(index, retained_index);

	let plan: Value = sqlx::query_scalar(
		"EXPLAIN (FORMAT JSON) SELECT 1 FROM edda_galaxy.system_record_location WHERE chunk=$1",
	)
	.bind("chunk-1")
	.fetch_one(&mut db)
	.await?;
	assert!(
		plan.to_string()
			.contains("galaxy_system_record_location_chunk"),
		"{plan}"
	);

	let mut tx = db.begin().await?;
	sqlx::query("UPDATE edda_galaxy.migration SET version=999 WHERE version=46")
		.execute(&mut *tx)
		.await?;
	assert_eq!(
		migrate(&mut tx).await.unwrap_err().to_string(),
		"unknown galaxy migration"
	);
	tx.rollback().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL replay migration lock proof"]
async fn replay_migration_bounds_table_lock_wait() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	historical::install(&mut db, 48).await?;
	let mut reader = database.connect().await?;
	let mut read = reader.begin().await?;
	sqlx::query("LOCK TABLE edda_galaxy.baseline_system IN ACCESS SHARE MODE")
		.execute(&mut *read)
		.await?;
	let error = migrate(&mut db).await.unwrap_err();
	assert!(error.to_string().contains("migration 49 (Spansh replay)"));
	assert_eq!(
		error
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("55P03")
	);
	read.rollback().await?;
	migrate(&mut db).await?;
	let lock_timeout: String = sqlx::query_scalar("SHOW lock_timeout")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(lock_timeout, "500ms");
	reader.close().await?;
	db.close().await?;
	pg.stop().await
}
