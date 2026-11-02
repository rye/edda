//! Lead-owned additive registration. No backfill, activation or live role grant.
use super::*;
use sha2::{Digest, Sha256};

const SQL: &str = include_str!("../../../../migrations/0039_galaxy_tiered.sql");
const RECOVERY_SQL: &str = include_str!("../../../../migrations/0040_galaxy_import_recovery.sql");
const FIRST_VERSION: i32 = 39;
const LATEST_VERSION: i32 = 40;

fn checksum(version: i32) -> String {
	let sql = match version {
		39 => SQL,
		40 => RECOVERY_SQL,
		_ => unreachable!("unregistered migration"),
	};
	format!("{:x}", Sha256::digest(sql.as_bytes()))
}
async fn shape(db: &mut PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar(include_str!("shape.sql"))
		.fetch_one(db)
		.await?)
}
async fn check(db: &mut PgConnection) -> Result<()> {
	let rows: Vec<(i32, String, Value)> = sqlx::query_as(
		"SELECT version,checksum,shape FROM edda_galaxy_v1.migration ORDER BY version",
	)
	.fetch_all(&mut *db)
	.await?;
	ensure!(
		!rows.is_empty() && rows.len() <= (LATEST_VERSION - FIRST_VERSION + 1) as usize,
		"unknown/untracked tiered migration history"
	);
	for (index, (version, stored_checksum, _)) in rows.iter().enumerate() {
		ensure!(
			*version == FIRST_VERSION + index as i32,
			"unknown/untracked tiered migration history"
		);
		ensure!(
			*stored_checksum == checksum(*version),
			"tiered migration checksum drift"
		);
	}
	let current = shape(db).await?;
	ensure!(
		current == rows.last().expect("nonempty history").2,
		"tiered schema drift"
	);
	ensure!(
		current["public_acl"].is_null(),
		"unsafe tiered PUBLIC capabilities"
	);
	let compression:Vec<(String,String)>=sqlx::query_as("SELECT attcompression::text,attstorage::text FROM pg_attribute WHERE attrelid IN ('edda_galaxy_v1.chunk'::regclass,'edda_market.observation'::regclass) AND attname='payload'").fetch_all(db).await?;
	ensure!(
		compression.len() == 2 && compression.iter().all(|(c, s)| c == "l" && s == "x"),
		"tiered details require LZ4/EXTENDED support"
	);
	Ok(())
}

/// Dedicated idle connection only. The complete DDL/ledger transaction rolls
/// back on failure/cancellation; pre-existing unregistered objects are refused.
/// Historical galaxy migrations are installed/audited without rewriting them.
pub async fn migrate_tiered(db: &mut PgConnection) -> Result<()> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SELECT set_config('search_path','pg_catalog,public',true),set_config('lock_timeout','2s',true),set_config('statement_timeout','30s',true)").execute(&mut *tx).await?;
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(3671360036)")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(locked, "another galaxy schema migration is running");
	// Reuse the historical checksum/shape audit under its own re-entrant lock.
	crate::migration::migrate(&mut tx).await?;
	let pending: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_galaxy.migration WHERE shape ? 'pending')",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		!pending,
		"complete the pending legacy online migration first"
	);
	let server: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::integer")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		server >= 140000,
		"tiered storage requires PostgreSQL 14+ with LZ4 support"
	);
	let schemas: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM pg_namespace WHERE nspname IN ('edda_galaxy_v1','edda_market')",
	)
	.fetch_one(&mut *tx)
	.await?;
	let ledger: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy_v1.migration') IS NOT NULL")
			.fetch_one(&mut *tx)
			.await?;
	if schemas > 0 {
		ensure!(
			schemas == 2 && ledger,
			"untracked tiered schemas; refusing adoption"
		);
		check(&mut tx).await?;
	} else {
		let cube_schema:Option<String>=sqlx::query_scalar("SELECT n.nspname FROM pg_extension e JOIN pg_namespace n ON n.oid=e.extnamespace WHERE e.extname='cube'").fetch_optional(&mut *tx).await?;
		ensure!(
			cube_schema.as_deref().is_none_or(|s| s == "public"),
			"cube extension must be installed in public"
		);
		sqlx::raw_sql(SQL).execute(&mut *tx).await?;
		sqlx::query("INSERT INTO edda_market.control(singleton,budget_bytes,clock_high_water,head_count) SELECT true,1073741824,to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z',0").execute(&mut *tx).await?;
		let baseline = shape(&mut tx).await?;
		ensure!(
			baseline["public_acl"].is_null(),
			"unsafe tiered PUBLIC capabilities"
		);
		sqlx::query("INSERT INTO edda_galaxy_v1.migration VALUES($1,$2,$3)")
			.bind(FIRST_VERSION)
			.bind(checksum(FIRST_VERSION))
			.bind(baseline)
			.execute(&mut *tx)
			.await?;
		check(&mut tx).await?;
	}
	let latest: i32 = sqlx::query_scalar("SELECT max(version) FROM edda_galaxy_v1.migration")
		.fetch_one(&mut *tx)
		.await?;
	if latest < LATEST_VERSION {
		let excluded: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
			.bind(import_protocol::IMPORT_ADVISORY_LOCK)
			.fetch_one(&mut *tx)
			.await?;
		ensure!(excluded, "an import is active; recovery migration refused");
		sqlx::raw_sql(RECOVERY_SQL).execute(&mut *tx).await?;
		let baseline = shape(&mut tx).await?;
		sqlx::query("INSERT INTO edda_galaxy_v1.migration VALUES($1,$2,$3)")
			.bind(LATEST_VERSION)
			.bind(checksum(LATEST_VERSION))
			.bind(baseline)
			.execute(&mut *tx)
			.await?;
		check(&mut tx).await?;
	}
	tx.commit().await?;
	Ok(())
}

/// Read-only structural audit with pinned metadata lookup and a stable snapshot.
/// Provision application grants separately; ACLs to named roles are not a
/// structural shape, while any PUBLIC capability is always refused.
pub async fn audit_tiered(db: &mut PgConnection) -> Result<()> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT set_config('search_path','pg_catalog,public',true),set_config('statement_timeout','10s',true)").execute(&mut *tx).await?;
	crate::migration::check(&mut tx).await?;
	check(&mut tx).await?;
	tx.commit().await?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn registered_ddl_matches_frozen_contract() {
		let (_, ddl) = SQL
			.split_once("CREATE EXTENSION IF NOT EXISTS cube WITH SCHEMA public;\n")
			.unwrap();
		assert_eq!(
			ddl,
			concat!(
				include_str!("../../../edda-galaxy-contract/sql/details.sql"),
				"\n",
				include_str!("../../../edda-galaxy-contract/sql/markets.sql")
			)
		);
		assert_eq!(
			RECOVERY_SQL
				.strip_prefix(
					"-- Lead-owned registration of the additive source-run recovery contract.\n"
				)
				.unwrap(),
			include_str!("../../../edda-galaxy-contract/sql/import_recovery.sql")
		);
	}

	#[tokio::test]
	#[ignore = "explicit owned PostgreSQL additive migration/audit proof; 256 MiB/120 seconds"]
	async fn additive_registration_audits_and_refusals() -> Result<()> {
		tokio::time::timeout(std::time::Duration::from_secs(120), proof()).await??;
		Ok(())
	}
	async fn proof() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		crate::migrate(&mut db).await?;
		let old: (String, Value) =
			sqlx::query_as("SELECT checksum,shape FROM edda_galaxy.migration WHERE version=36")
				.fetch_one(&mut db)
				.await?;
		// Reproduce an installed 0039 database, including logged progress and
		// rebuildable old scratch. Upgrade must preserve the former only.
		sqlx::raw_sql(SQL).execute(&mut db).await?;
		sqlx::query("INSERT INTO edda_market.control(singleton,budget_bytes,clock_high_water,head_count) VALUES(true,1073741824,'2026-11-01T00:00:00.000000000Z',0)").execute(&mut db).await?;
		let old_shape = shape(&mut db).await?;
		sqlx::query("INSERT INTO edda_galaxy_v1.migration VALUES(39,$1,$2)")
			.bind(checksum(39))
			.bind(&old_shape)
			.execute(&mut db)
			.await?;
		sqlx::raw_sql("INSERT INTO edda_galaxy_v1.import_run(binding_hash,binding,progress,last_ordinal) VALUES(decode(repeat('ab',32),'hex'),'{\"fixture\":true}','{\"scanned\":7}',7); INSERT INTO edda_galaxy_v1.import_seen VALUES(-1,1,1); INSERT INTO edda_galaxy_v1.import_seen_lease VALUES(true,decode(repeat('ab',32),'hex'),'live')").execute(&mut db).await?;
		let mut importer = database.connect().await?;
		sqlx::query("SELECT pg_advisory_lock($1)")
			.bind(import_protocol::IMPORT_ADVISORY_LOCK)
			.execute(&mut importer)
			.await?;
		assert!(migrate_tiered(&mut db).await.is_err());
		let unchanged: Value =
			sqlx::query_scalar("SELECT shape FROM edda_galaxy_v1.migration WHERE version=39")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(old_shape, unchanged);
		sqlx::query("SELECT pg_advisory_unlock($1)")
			.bind(import_protocol::IMPORT_ADVISORY_LOCK)
			.execute(&mut importer)
			.await?;
		importer.close().await?;
		sqlx::raw_sql(
			"SET search_path='public,pg_catalog'; SET lock_timeout='731ms'; SET statement_timeout='43s'",
		)
		.execute(&mut db)
		.await?;
		let settings:(String,String,String)=sqlx::query_as("SELECT current_setting('search_path'),current_setting('lock_timeout'),current_setting('statement_timeout')").fetch_one(&mut db).await?;
		migrate_tiered(&mut db).await?;
		migrate_tiered(&mut db).await?;
		audit_tiered(&mut db).await?;
		let restored:(String,String,String)=sqlx::query_as("SELECT current_setting('search_path'),current_setting('lock_timeout'),current_setting('statement_timeout')").fetch_one(&mut db).await?;
		assert_eq!(settings, restored);
		let retained: (String, Value) =
			sqlx::query_as("SELECT checksum,shape FROM edda_galaxy.migration WHERE version=36")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(old, retained);
		let counts:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.migration),(SELECT count(*) FROM edda_galaxy_v1.system_index)").fetch_one(&mut db).await?;
		assert_eq!(counts, (2, 0));
		let kept: (Value, Value, i64) =
			sqlx::query_as("SELECT binding,progress,last_ordinal FROM edda_galaxy_v1.import_run")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(kept, (json!({"fixture":true}), json!({"scanned":7}), 7));
		let scratch:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM edda_galaxy_v1.import_seen)+(SELECT count(*) FROM edda_galaxy_v1.import_seen_lease)").fetch_one(&mut db).await?;
		assert_eq!(scratch, 0);
		let layout: Option<String> =
			sqlx::query_scalar("SELECT current_setting('edda.galaxy_layout',true)")
				.fetch_one(&mut db)
				.await?;
		assert!(layout.is_none_or(|v| v.is_empty()));
		let budget: i64 =
			sqlx::query_scalar("SELECT budget_bytes FROM edda_market.control WHERE singleton")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(budget, MARKET_BUDGET_BYTES as i64);
		// Committed drift is refused, not repaired or blessed by migration retry.
		for (alter, undo) in [
			(
				"GRANT SELECT(payload) ON edda_market.observation TO PUBLIC",
				"REVOKE SELECT(payload) ON edda_market.observation FROM PUBLIC",
			),
			(
				"CREATE FUNCTION edda_market.fixture_definer() RETURNS text LANGUAGE sql SECURITY DEFINER AS 'SELECT ''fixture''::text'",
				"DROP FUNCTION edda_market.fixture_definer()",
			),
			(
				"CREATE INDEX fixture_extra ON edda_galaxy_v1.system_index(name)",
				"DROP INDEX edda_galaxy_v1.fixture_extra",
			),
			(
				"ALTER TABLE edda_galaxy_v1.chunk ALTER COLUMN payload SET COMPRESSION pglz",
				"ALTER TABLE edda_galaxy_v1.chunk ALTER COLUMN payload SET COMPRESSION lz4",
			),
			(
				"ALTER TABLE edda_market.control DISABLE TRIGGER market_clock_advance",
				"ALTER TABLE edda_market.control ENABLE TRIGGER market_clock_advance",
			),
			(
				"GRANT SELECT ON edda_market.observation TO PUBLIC",
				"REVOKE SELECT ON edda_market.observation FROM PUBLIC",
			),
			(
				"CREATE TYPE edda_market.fixture_enum AS ENUM('unexpected')",
				"DROP TYPE edda_market.fixture_enum",
			),
			(
				"UPDATE edda_galaxy_v1.migration SET checksum=repeat('0',64)",
				"",
			),
		] {
			sqlx::raw_sql(alter).execute(&mut db).await?;
			assert!(
				audit_tiered(&mut db).await.is_err(),
				"audit accepted {alter}"
			);
			assert!(
				migrate_tiered(&mut db).await.is_err(),
				"migration accepted {alter}"
			);
			if undo.is_empty() {
				let tampered: String = sqlx::query_scalar(
					"SELECT checksum FROM edda_galaxy_v1.migration WHERE version=39",
				)
				.fetch_one(&mut db)
				.await?;
				assert_eq!(tampered, "0".repeat(64));
				for version in FIRST_VERSION..=LATEST_VERSION {
					sqlx::query("UPDATE edda_galaxy_v1.migration SET checksum=$1 WHERE version=$2")
						.bind(checksum(version))
						.bind(version)
						.execute(&mut db)
						.await?;
				}
			} else {
				sqlx::raw_sql(undo).execute(&mut db).await?;
			}
			audit_tiered(&mut db).await?;
		}
		// An outer literal transaction cannot be committed or changed by setup.
		sqlx::query("CREATE TABLE public.fixture_marker(value integer)")
			.execute(&mut db)
			.await?;
		sqlx::raw_sql("BEGIN; INSERT INTO public.fixture_marker VALUES(1)")
			.execute(&mut db)
			.await?;
		assert!(migrate_tiered(&mut db).await.is_err());
		assert!(audit_tiered(&mut db).await.is_err());
		let inside: i64 = sqlx::query_scalar("SELECT count(*) FROM public.fixture_marker")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(inside, 1);
		sqlx::query("ROLLBACK").execute(&mut db).await?;
		let outside: i64 = sqlx::query_scalar("SELECT count(*) FROM public.fixture_marker")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(outside, 0);
		// Exact-looking but unregistered objects are never adopted.
		let other = pg.create_database().await?;
		let mut untracked = other.connect().await?;
		crate::migrate(&mut untracked).await?;
		sqlx::raw_sql("CREATE EXTENSION cube WITH SCHEMA public")
			.execute(&mut untracked)
			.await?;
		sqlx::raw_sql(include_str!(
			"../../../edda-galaxy-contract/sql/details.sql"
		))
		.execute(&mut untracked)
		.await?;
		sqlx::raw_sql(include_str!(
			"../../../edda-galaxy-contract/sql/markets.sql"
		))
		.execute(&mut untracked)
		.await?;
		assert!(migrate_tiered(&mut untracked).await.is_err());
		let ledger: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.migration")
			.fetch_one(&mut untracked)
			.await?;
		assert_eq!(ledger, 0);
		// A fault after most DDL has run still leaves no partial tiered schemas.
		// This event trigger belongs only to a third disposable fixture database.
		let fault_database = pg.create_database().await?;
		let mut fault = fault_database.connect().await?;
		crate::migrate(&mut fault).await?;
		sqlx::raw_sql(r#"
			CREATE FUNCTION public.fixture_ddl_fault() RETURNS event_trigger LANGUAGE plpgsql AS $$
			BEGIN
				IF to_regclass('edda_market.position') IS NOT NULL THEN
					RAISE EXCEPTION 'owned fixture DDL interruption';
				END IF;
			END $$;
			CREATE EVENT TRIGGER fixture_ddl_fault ON ddl_command_end EXECUTE FUNCTION public.fixture_ddl_fault();
		"#).execute(&mut fault).await?;
		assert!(migrate_tiered(&mut fault).await.is_err());
		let partial: i64 = sqlx::query_scalar(
			"SELECT count(*) FROM pg_namespace WHERE nspname IN ('edda_galaxy_v1','edda_market')",
		)
		.fetch_one(&mut fault)
		.await?;
		assert_eq!(partial, 0);
		let historical: (String, Value) =
			sqlx::query_as("SELECT checksum,shape FROM edda_galaxy.migration WHERE version=36")
				.fetch_one(&mut fault)
				.await?;
		assert_eq!(historical, old);
		sqlx::raw_sql(
			"DROP EVENT TRIGGER fixture_ddl_fault; DROP FUNCTION public.fixture_ddl_fault()",
		)
		.execute(&mut fault)
		.await?;
		migrate_tiered(&mut fault).await?;
		audit_tiered(&mut fault).await?;
		pg.assert_storage_bound()?;
		println!(
			"{}",
			json!({"proof":"tiered_additive_migration","historical_checksum_shape_preserved":true,"idempotent":true,"drift_refused":true,"unregistered_refused":true,"outer_transaction_preserved":true,"mid_ddl_fault_rollback":true,"no_activation_or_load":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
		);
		db.close().await?;
		untracked.close().await?;
		fault.close().await?;
		pg.stop().await?;
		Ok(())
	}
}
