//! Lead-owned additive registration. No backfill, activation or live role grant.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use sha2::{Digest, Sha256};

const SQL: &str = include_str!("../../../migrations/0039_galaxy_tiered.sql");
const RECOVERY_SQL: &str = include_str!("../../../migrations/0040_galaxy_import_recovery.sql");
const CONVERSION_SQL: &str = include_str!("../../../migrations/0041_galaxy_legacy_conversion.sql");
const RESIDENCY_SQL: &str = include_str!("../../../migrations/0043_galaxy_system_residency.sql");
const FIRST_VERSION: i32 = 39;
pub const TIERED_SCHEMA_VERSION: i32 = 43;
// Version 42 belongs to the separate catalog registry.
const REGISTERED_VERSIONS: [i32; 4] = [FIRST_VERSION, 40, 41, TIERED_SCHEMA_VERSION];

fn checksum(version: i32) -> String {
	let sql = match version {
		39 => SQL,
		40 => RECOVERY_SQL,
		41 => CONVERSION_SQL,
		TIERED_SCHEMA_VERSION => RESIDENCY_SQL,
		_ => unreachable!("unregistered migration"),
	};
	format!("{:x}", Sha256::digest(sql.as_bytes()))
}
async fn shape(db: &mut PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar(include_str!("shape.sql"))
		.fetch_one(db)
		.await?)
}
/// Remove precisely the registered 0041 delta; never rewrite the saved 0040
/// shape or accept other simultaneous object changes as part of this upgrade.
fn without_conversion_binding(current: &Value) -> Result<Value> {
	let mut previous = current.clone();
	let columns = previous["columns"]
		.as_array_mut()
		.context("missing shape columns")?;
	let matching: Vec<usize> = columns
		.iter()
		.enumerate()
		.filter_map(|(i, c)| {
			(c[0] == "edda_galaxy_v1"
				&& c[1] == "conversion_progress"
				&& c[2] == "conversion_binding")
				.then_some(i)
		})
		.collect();
	ensure!(
		matching.len() == 1,
		"missing/duplicate conversion binding column"
	);
	let c = columns.remove(matching[0]);
	ensure!(
		c.as_array().is_some_and(|a| a.len() == 11)
			&& c[3] == "bytea"
			&& c[4] == false
			&& c[5] == "x"
			&& c[6] == ""
			&& c[7] == ""
			&& c[8] == ""
			&& c[9] == "-"
			&& c[10].is_null(),
		"conversion binding column drift"
	);
	let constraints = previous["constraints"]
		.as_array_mut()
		.context("missing shape constraints")?;
	let matching: Vec<usize> = constraints
		.iter()
		.enumerate()
		.filter_map(|(i, c)| {
			(c[0] == "edda_galaxy_v1"
				&& c[1] == "conversion_progress_binding_sha256"
				&& c[2] == "conversion_progress")
				.then_some(i)
		})
		.collect();
	ensure!(
		matching.len() == 1,
		"missing/duplicate conversion binding check"
	);
	let c = constraints.remove(matching[0]);
	let definition: String = c[3]
		.as_str()
		.context("invalid binding check")?
		.chars()
		.filter(|c| !c.is_ascii_whitespace() && !matches!(c, '(' | ')'))
		.collect();
	ensure!(
		c.as_array().is_some_and(|a| a.len() == 5)
			&& c[4] == true
			&& definition == "CHECKconversion_bindingISNULLORoctet_lengthconversion_binding=32",
		"conversion binding check drift"
	);
	Ok(previous)
}
// Compare with the saved predecessor after removing the new relation and
// restoring the old function entry. The live function body must come from 0043.
fn without_system_residency(current: &Value, previous: &Value) -> Result<Value> {
	let mut restored = current.clone();
	for (field, object_name, added) in [
		(
			"relations",
			1,
			&[
				"system_packed",
				"system_packed_pkey",
				"system_packed_region",
			][..],
		),
		("columns", 1, &["system_packed"][..]),
		("constraints", 2, &["system_packed"][..]),
		(
			"indexes",
			1,
			&["system_packed_pkey", "system_packed_region"][..],
		),
		("types", 1, &["system_packed", "_system_packed"][..]),
	] {
		restored[field]
			.as_array_mut()
			.context("missing shape entries")?
			.retain(|row| {
				row[0] != "edda_galaxy_v1"
					|| !row[object_name]
						.as_str()
						.is_some_and(|name| added.contains(&name))
			});
	}
	let functions = restored["routines"]
		.as_array_mut()
		.context("missing routines")?;
	let is_guard = |row: &Value| {
		row[0] == "edda_galaxy_v1" && row[1] == "assert_chunk" && row[2] == "w text, c bytea"
	};
	let guard = functions
		.iter_mut()
		.find(|row| is_guard(row))
		.context("missing residency guard")?;
	let predecessor = previous["routines"]
		.as_array()
		.context("missing predecessor routines")?
		.iter()
		.find(|row| is_guard(row))
		.context("missing predecessor guard")?;
	let source = |sql: &'static str| {
		sql.split_once("FUNCTION edda_galaxy_v1.assert_chunk")
			.unwrap()
			.1
			.split_once(" AS $$")
			.unwrap()
			.1
			.split_once("$$;")
			.unwrap()
			.0
	};
	let mut expected = predecessor.clone();
	let definition = predecessor[3]
		.as_str()
		.context("invalid predecessor guard")?;
	ensure!(
		definition.contains(source(SQL)),
		"historical chunk guard drift"
	);
	expected[3] = json!(definition.replacen(source(SQL), source(RESIDENCY_SQL), 1));
	ensure!(*guard == expected, "system residency guard drift");
	*guard = predecessor.clone();
	Ok(restored)
}

async fn check(db: &mut PgConnection) -> Result<i32> {
	let rows: Vec<(i32, String, Value)> = sqlx::query_as(
		"SELECT version,checksum,shape FROM edda_galaxy_v1.migration ORDER BY version",
	)
	.fetch_all(&mut *db)
	.await?;
	ensure!(
		!rows.is_empty() && rows.len() <= REGISTERED_VERSIONS.len(),
		"unknown/untracked tiered migration history"
	);
	for (index, (version, stored_checksum, _)) in rows.iter().enumerate() {
		ensure!(
			*version == REGISTERED_VERSIONS[index],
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
	if rows.len() >= 3 {
		ensure!(
			without_conversion_binding(&rows[2].2)? == rows[1].2,
			"0041 is not the exact registered delta from saved 0040"
		);
	}
	ensure!(
		current["public_acl"].is_null(),
		"unsafe tiered PUBLIC capabilities"
	);
	let residency = rows
		.last()
		.is_some_and(|row| row.0 == TIERED_SCHEMA_VERSION);
	if residency {
		ensure!(
			without_system_residency(&current, &rows[2].2)? == rows[2].2,
			"0043 is not the registered delta from saved 0041"
		);
	}
	let compression:Vec<(String,String)>=sqlx::query_as("SELECT attcompression::text,attstorage::text FROM pg_attribute WHERE attrelid IN ('edda_galaxy_v1.chunk'::regclass,'edda_market.observation'::regclass,to_regclass('edda_galaxy_v1.system_packed')) AND attname='payload'").fetch_all(db).await?;
	ensure!(
		compression.len() == 2 + usize::from(residency)
			&& compression.iter().all(|(c, s)| c == "l" && s == "x"),
		"tiered details require LZ4/EXTENDED support"
	);
	Ok(rows.last().expect("nonempty history").0)
}

/// Dedicated idle connection only. The complete DDL/ledger transaction rolls
/// back on failure/cancellation; pre-existing unregistered objects are refused.
/// Historical galaxy migrations are installed/audited without rewriting them.
///
/// # Errors
/// Returns an error if the migration history, installed shape, or database operation is invalid.
pub async fn migrate_tiered(db: &mut PgConnection) -> Result<()> {
	migrate_tiered_through(db, TIERED_SCHEMA_VERSION).await
}

/// Install or upgrade the tiered schema through one registered version.
///
/// This never downgrades an existing installation. Runtime entry points still
/// require [`TIERED_SCHEMA_VERSION`]; an earlier target serves components that
/// remain frozen to a historical schema, such as the schema-41 backup prototype.
///
/// # Errors
/// Returns an error if `target` is not a registered tiered version, or if the
/// migration history, installed shape, or database operation is invalid.
#[expect(
	clippy::too_many_lines,
	reason = "schema transitions and checks follow one ordered migration transaction"
)]
pub async fn migrate_tiered_through(db: &mut PgConnection, target: i32) -> Result<()> {
	ensure!(
		REGISTERED_VERSIONS.contains(&target),
		"unregistered tiered schema target {target}"
	);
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
		server >= 140_000,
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
	for pair in REGISTERED_VERSIONS.windows(2) {
		let (predecessor, version) = (pair[0], pair[1]);
		if version <= latest || version > target {
			continue;
		}
		let excluded: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
			.bind(import_protocol::IMPORT_ADVISORY_LOCK)
			.fetch_one(&mut *tx)
			.await?;
		ensure!(excluded, "an import is active; tiered upgrade refused");
		if matches!(version, 41 | TIERED_SCHEMA_VERSION) {
			let excluded: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(3671360037)")
				.fetch_one(&mut *tx)
				.await?;
			ensure!(
				excluded,
				"a system record write is active; tiered upgrade refused"
			);
		}
		// Audit the installed predecessor before applying each immutable delta.
		check(&mut tx).await?;
		let ddl = match version {
			40 => RECOVERY_SQL,
			41 => CONVERSION_SQL,
			TIERED_SCHEMA_VERSION => RESIDENCY_SQL,
			_ => unreachable!(),
		};
		sqlx::raw_sql(ddl).execute(&mut *tx).await?;
		let baseline = shape(&mut tx).await?;
		if version >= 41 {
			let previous: Value =
				sqlx::query_scalar("SELECT shape FROM edda_galaxy_v1.migration WHERE version=$1")
					.bind(predecessor)
					.fetch_one(&mut *tx)
					.await?;
			ensure!(
				(if version == 41 {
					without_conversion_binding(&baseline)?
				} else {
					without_system_residency(&baseline, &previous)?
				}) == previous,
				"unexpected {version:04} shape delta"
			);
		}
		sqlx::query("INSERT INTO edda_galaxy_v1.migration VALUES($1,$2,$3)")
			.bind(version)
			.bind(checksum(version))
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
///
/// # Errors
/// Returns an error if the installed schema fails its audit or the database cannot be queried.
pub async fn audit_tiered(db: &mut PgConnection) -> Result<()> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT set_config('search_path','pg_catalog,public',true),set_config('statement_timeout','10s',true)").execute(&mut *tx).await?;
	crate::migration::check(&mut tx).await?;
	let version = check(&mut tx).await?;
	ensure!(
		version == TIERED_SCHEMA_VERSION,
		"tiered schema {version} requires upgrade to {TIERED_SCHEMA_VERSION}"
	);
	tx.commit().await?;
	Ok(())
}

#[path = "snapshot_audit.rs"]
mod snapshot_audit;
pub use snapshot_audit::{SNAPSHOT_TIERED_SCHEMA_VERSION, audit_tiered_snapshot_tx};

#[cfg(test)]
#[path = "migration_conversion_tests.rs"]
mod conversion_tests;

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
		assert_eq!(
			CONVERSION_SQL
				.strip_prefix(
					"-- Lead-owned registration of the additive retained-conversion binding.\n"
				)
				.unwrap(),
			include_str!("../../../edda-galaxy-contract/sql/legacy_conversion.sql")
		);
		assert_eq!(
			RESIDENCY_SQL
				.strip_prefix("-- Registration of the additive system residency contract.\n")
				.unwrap(),
			include_str!("../../../edda-galaxy-contract/sql/system_residency.sql")
		);
	}

	#[tokio::test]
	#[ignore = "explicit owned PostgreSQL additive migration/audit proof; 256 MiB/120 seconds"]
	async fn additive_registration_audits_and_refusals() -> Result<()> {
		tokio::time::timeout(std::time::Duration::from_secs(120), proof()).await??;
		Ok(())
	}
	#[expect(
		clippy::too_many_lines,
		reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
	)]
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
		migrate_tiered_through(&mut db, 41).await?;
		// Legacy telemetry and concurrent indexes can all predate tiered 0043.
		crate::migrate_online(&mut db).await?;
		let legacy_ledger =
			"SELECT version,checksum,shape FROM edda_galaxy.migration ORDER BY version";
		let legacy_before: Vec<(i32, String, Value)> =
			sqlx::query_as(legacy_ledger).fetch_all(&mut db).await?;
		assert!(legacy_before.iter().map(|row| row.0).eq([
			36, 37, 38, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 56, 57, 58, 59, 60, 61, 62, 63,
			64, 65, 66, 67
		]));
		assert!(
			audit_tiered(&mut db)
				.await
				.unwrap_err()
				.to_string()
				.contains("requires upgrade")
		);
		let predecessor: Value =
			sqlx::query_scalar("SELECT shape FROM edda_galaxy_v1.migration WHERE version=41")
				.fetch_one(&mut db)
				.await?;
		migrate_tiered(&mut db).await?;
		migrate_tiered(&mut db).await?;
		// Version 42 belongs to the catalog registry; earlier targets never downgrade.
		assert!(migrate_tiered_through(&mut db, 42).await.is_err());
		migrate_tiered_through(&mut db, 41).await?;
		crate::migrate_online(&mut db).await?;
		audit_tiered(&mut db).await?;
		// Tuning autovacuum is not schema drift; other options are.
		let table = "ALTER TABLE edda_galaxy_v1.conversion_progress";
		for (option, value, accepted) in [
			("autovacuum_analyze_scale_factor", "0.02", true),
			("fillfactor", "90", false),
		] {
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
				"{table} SET ({option}={value})"
			)))
			.execute(&mut db)
			.await?;
			assert_eq!(audit_tiered(&mut db).await.is_ok(), accepted, "{option}");
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{table} RESET ({option})")))
				.execute(&mut db)
				.await?;
		}
		audit_tiered(&mut db).await?;
		let legacy_after: Vec<(i32, String, Value)> =
			sqlx::query_as(legacy_ledger).fetch_all(&mut db).await?;
		assert_eq!(legacy_before, legacy_after);
		let kept_predecessor: Value =
			sqlx::query_scalar("SELECT shape FROM edda_galaxy_v1.migration WHERE version=41")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(kept_predecessor, predecessor);
		let restored:(String,String,String)=sqlx::query_as("SELECT current_setting('search_path'),current_setting('lock_timeout'),current_setting('statement_timeout')").fetch_one(&mut db).await?;
		assert_eq!(settings, restored);
		let retained: (String, Value) =
			sqlx::query_as("SELECT checksum,shape FROM edda_galaxy.migration WHERE version=36")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(old, retained);
		let versions: Vec<i32> =
			sqlx::query_scalar("SELECT version FROM edda_galaxy_v1.migration ORDER BY version")
				.fetch_all(&mut db)
				.await?;
		assert_eq!(versions, [39, 40, 41, 43]);
		let directory_rows: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.system_index")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(directory_rows, 0);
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
		assert_eq!(
			budget,
			i64::try_from(MARKET_BUDGET_BYTES).expect("bounded fixture value")
		);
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
				"ALTER TABLE edda_galaxy_v1.system_packed ALTER COLUMN payload SET COMPRESSION pglz",
				"ALTER TABLE edda_galaxy_v1.system_packed ALTER COLUMN payload SET COMPRESSION lz4",
			),
			(
				"DROP INDEX edda_galaxy_v1.system_packed_region",
				"CREATE INDEX system_packed_region ON edda_galaxy_v1.system_packed(world,region)",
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
				for version in REGISTERED_VERSIONS {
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
		sqlx::raw_sql(r"
			CREATE FUNCTION public.fixture_ddl_fault() RETURNS event_trigger LANGUAGE plpgsql AS $$
			BEGIN
				IF to_regclass('edda_market.position') IS NOT NULL THEN
					RAISE EXCEPTION 'owned fixture DDL interruption';
				END IF;
			END $$;
			CREATE EVENT TRIGGER fixture_ddl_fault ON ddl_command_end EXECUTE FUNCTION public.fixture_ddl_fault();
		").execute(&mut fault).await?;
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
