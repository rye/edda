#![cfg(unix)]
//! `scripts/galaxy-backup.py` between two databases of a server of the test's own.
use anyhow::{Context, Result, ensure};
use edda_galaxy_model::{report::SystemReport, spansh};
use edda_galaxy_store::Writer;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use std::{
	collections::BTreeMap,
	path::Path,
	process::{Command, Output},
};

const ADDRESS: u64 = 2_557_351_138_058;

fn script(pg: &IsolatedPostgres, action: &str, database: &str, bundle: &Path) -> Result<Output> {
	let mut path = pg.bin_dir().as_os_str().to_owned();
	path.push(":");
	path.push(std::env::var_os("PATH").context("PATH")?);
	let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/galaxy-backup.py");
	Ok(Command::new("python3")
		.arg(script)
		.args([action, "--database", database, "--bundle"])
		.arg(bundle)
		.args(["--max-bytes", "16777216", "--timeout-seconds", "60"])
		.env_clear()
		.env("PATH", path)
		.env("HOME", pg.root())
		.env("PGHOST", pg.socket_dir())
		.env("PGPORT", pg.options().get_port().to_string())
		.env("PGUSER", pg.options().get_username())
		.output()?)
}

fn success(pg: &IsolatedPostgres, action: &str, database: &str, bundle: &Path) -> Result<Value> {
	let output = script(pg, action, database, bundle)?;
	ensure!(
		output.status.success(),
		"{action} failed: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(serde_json::from_slice(&output.stdout)?)
}

/// The definition of every relation, column, index, constraint and function of
/// both schemas, the values of the sequences, and every row.
async fn contents(db: &mut PgConnection) -> Result<BTreeMap<String, String>> {
	let definitions: Vec<(String, Option<String>)> = sqlx::query_as(
		"WITH relations AS (
			SELECT c.oid AS relation, n.nspname || '.' || c.relname AS name, c.relkind, c.reloptions
			FROM pg_class AS c JOIN pg_namespace AS n ON n.oid = c.relnamespace
			WHERE n.nspname IN ('edda_galaxy', 'galaxy')
		)
		SELECT 'relation ' || name, concat_ws(' ', relkind, reloptions, obj_description(relation, 'pg_class'))
		FROM relations
		UNION ALL SELECT 'view ' || name, pg_get_viewdef(relation) FROM relations WHERE relkind = 'v'
		UNION ALL SELECT 'index ' || name, pg_get_indexdef(relation) FROM relations WHERE relkind = 'i'
		UNION ALL SELECT 'column ' || name || '.' || attname, concat_ws(' ',
				format_type(atttypid, atttypmod), attnotnull, attidentity, attgenerated,
				attstorage, attcompression, pg_get_expr(adbin, adrelid), col_description(relation, attnum))
			FROM relations JOIN pg_attribute ON attrelid = relation AND attnum > 0 AND NOT attisdropped
			LEFT JOIN pg_attrdef ON adrelid = relation AND adnum = attnum
		UNION ALL SELECT 'constraint ' || name || '.' || conname, pg_get_constraintdef(c.oid)
			FROM relations JOIN pg_constraint AS c ON conrelid = relation
		UNION ALL SELECT 'function ' || p.oid::regprocedure, pg_get_functiondef(p.oid)
			FROM pg_proc AS p JOIN pg_namespace AS n ON n.oid = pronamespace
			WHERE nspname IN ('edda_galaxy', 'galaxy')
		UNION ALL SELECT 'sequence ' || schemaname || '.' || sequencename, last_value::text
			FROM pg_sequences WHERE schemaname IN ('edda_galaxy', 'galaxy')",
	)
	.fetch_all(&mut *db)
	.await?;
	let mut contents: BTreeMap<String, String> = definitions
		.into_iter()
		.map(|(name, text)| (name, text.unwrap_or_default()))
		.collect();
	let tables: Vec<String> = sqlx::query_scalar(
		"SELECT format('%I.%I', schemaname, tablename) FROM pg_tables
		WHERE schemaname IN ('edda_galaxy', 'galaxy')",
	)
	.fetch_all(&mut *db)
	.await?;
	for table in tables {
		let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
			"SELECT coalesce(string_agg(t::text, E'\\n' ORDER BY t::text), '') FROM {table} AS t"
		)))
		.fetch_one(&mut *db)
		.await?
		.get(0);
		contents.insert(format!("rows {table}"), rows);
	}
	Ok(contents)
}

/// One system with a body, and a station whose market sells one commodity.
fn report(at: &str, population: i64) -> Result<SystemReport> {
	let record = json!({
		"id64": ADDRESS, "name": "Col 359 Sector IL-V c3-9", "date": at, "bodyCount": 1,
		"population": population, "allegiance": "Independent", "government": "Democracy",
		"primaryEconomy": "High Tech", "secondaryEconomy": "Refinery", "security": "Low",
		"coords": {"x": -251.25, "y": 130.75, "z": 294.6875},
		"bodies": [{
			"id64": ADDRESS + (1_u64 << 55), "bodyId": 1, "name": "Col 359 Sector IL-V c3-9 1",
			"type": "Planet", "subType": "Rocky body", "updateTime": at, "earthMasses": 0.5,
			"surfaceTemperature": 100.0, "materials": {"Iron": 20.5}, "isLandable": true,
			"stations": [],
		}],
		"stations": [{
			"id": 128_000_000, "name": "Example Port", "type": "Coriolis Starport", "updateTime": at,
			"market": {"updateTime": at, "commodities": [{
				"commodityId": 128_049_204, "symbol": "Explosives", "name": "Explosives",
				"category": "Chemicals", "buyPrice": 0, "sellPrice": 500, "demand": 10, "supply": 0,
			}]},
		}],
	});
	spansh::read(record.to_string().as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_bundle_restores_both_schemas_without_the_retained_tables() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let directory = tempfile::tempdir()?;
	let bundle = directory.path().join("bundle");
	let source = pg.create_database().await?;
	let mut db = source.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	edda_galaxy_store::install(&mut db).await?;
	edda_galaxy::drop_retained(&mut db, &Value::Null).await?;
	Writer::new(source.connect().await?)
		.await?
		.reports(vec![report("2026-12-10T12:00:00Z", 1_000)?])
		.await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.coverage_snapshot (kind, observed_at, complete, data)
			VALUES ('store', now(), true, '{\"schema\": 3}');
		INSERT INTO galaxy.source_position (source, position) VALUES ('eddn', 7)",
	)
	.execute(&mut db)
	.await?;
	let before = contents(&mut db).await?;
	for table in ["system", "body", "station", "market"] {
		ensure!(
			!before[&format!("rows galaxy.{table}")].is_empty(),
			"nothing in galaxy.{table}"
		);
	}

	let written = success(&pg, "backup", source.name(), &bundle)?;
	assert_eq!(written["schemas"], json!(["edda_galaxy", "galaxy"]));
	// A bundle is never replaced.
	assert!(
		!script(&pg, "backup", source.name(), &bundle)?
			.status
			.success()
	);

	let target = pg.create_database().await?;
	let restored = success(&pg, "restore", target.name(), &bundle)?;
	assert_eq!(restored["sha256"], written["sha256"]);
	let mut copy = target.connect().await?;
	assert_eq!(contents(&mut copy).await?, before);

	// The programs go on with the copy where they were.
	assert!(edda_galaxy_store::is_ready(&mut copy).await?);
	edda_galaxy_store::install(&mut copy).await?;
	assert_eq!(contents(&mut copy).await?, before);
	Writer::new(target.connect().await?)
		.await?
		.reports(vec![report("2026-12-11T12:00:00Z", 1_100)?])
		.await?;
	let population: i64 = sqlx::query_scalar("SELECT population FROM galaxy.system")
		.fetch_one(&mut copy)
		.await?;
	assert_eq!(population, 1_100);

	// Either schema in the way refuses the whole restore.
	for schema in ["edda_galaxy", "galaxy"] {
		let taken = pg.create_database().await?;
		let mut db = taken.connect().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
			.execute(&mut db)
			.await?;
		assert!(
			!script(&pg, "restore", taken.name(), &bundle)?
				.status
				.success()
		);
		assert_eq!(
			contents(&mut db).await?,
			BTreeMap::new(),
			"{schema} was there"
		);
	}

	// So does a manifest that promises other schemas than the dump has.
	let path = bundle.join("manifest.json");
	let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
	manifest["schemas"] = json!(["edda_galaxy"]);
	std::fs::write(&path, manifest.to_string())?;
	let empty = pg.create_database().await?;
	assert!(
		!script(&pg, "restore", empty.name(), &bundle)?
			.status
			.success()
	);
	assert!(contents(&mut empty.connect().await?).await?.is_empty());
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_database_without_the_typed_tables_has_a_bundle_too() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let directory = tempfile::tempdir()?;
	let bundle = directory.path().join("bundle");
	let source = pg.create_database().await?;
	let mut db = source.connect().await?;
	// There is nothing to back up yet, and no bundle is left behind.
	assert!(
		!script(&pg, "backup", source.name(), &bundle)?
			.status
			.success()
	);
	sqlx::raw_sql("CREATE SCHEMA galaxy")
		.execute(&mut db)
		.await?;
	assert!(
		!script(&pg, "backup", source.name(), &bundle)?
			.status
			.success()
	);
	sqlx::raw_sql("DROP SCHEMA galaxy").execute(&mut db).await?;
	assert!(std::fs::read_dir(directory.path())?.next().is_none());

	edda_galaxy::migrate_online(&mut db).await?;
	let before = contents(&mut db).await?;
	let written = success(&pg, "backup", source.name(), &bundle)?;
	assert_eq!(written["schemas"], json!(["edda_galaxy"]));

	// The manifest of an older bundle doesn't list the schemas.
	let path = bundle.join("manifest.json");
	let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
	manifest
		.as_object_mut()
		.context("manifest")?
		.remove("schemas");
	std::fs::write(&path, manifest.to_string())?;
	let target = pg.create_database().await?;
	success(&pg, "restore", target.name(), &bundle)?;
	let mut copy = target.connect().await?;
	assert_eq!(contents(&mut copy).await?, before);
	edda_galaxy::migrate_online(&mut copy).await?;
	pg.stop().await
}
