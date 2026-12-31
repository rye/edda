use crate::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

const VERSION: i32 = 85;
const SQL: &str = include_str!("../../migrations/0085_galaxy_operations.sql");
/// Applied after [`SQL`], in order. An applied file is never edited. Programs from before
/// it have to work with the schema after it: what only they use goes in a later release.
/// If that is impossible, the migration sets its `is_breaking` in the ledger.
const LATER: [(i32, &str); 3] = [
	(
		93,
		include_str!("../../migrations/0093_spansh_requests.sql"),
	),
	(94, include_str!("../../migrations/0094_spansh_months.sql")),
	(99, include_str!("../../migrations/0099_map_tile_job.sql")),
];
/// The migration that dropped the tables of the earlier layout.
const DROPPED: i32 = 82;
const SCHEMA: &str = "edda_galaxy";
/// Where the expected tables exist for a moment, to compare a schema from an
/// earlier build with them.
const EXPECTED: &str = "edd_galaxy_expected";

/// Creates the schema `edda_galaxy`, or checks it and adds what is new.
///
/// It does not create the schema `galaxy`, which `edd-galaxy-store` does. Programs that
/// use `edda_galaxy` can keep running. If a newer program has updated it, nothing is
/// changed.
///
/// # Errors
/// Returns an error if the schema is not one that this created or can take over, if a
/// newer program changed it in a way that this one can't work with, or if the database
/// fails. Nothing is changed then.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	// Two programs can start with an empty database at once.
	sqlx::raw_sql(
		"SELECT pg_advisory_xact_lock(3671360036);
		SET LOCAL search_path = pg_catalog, public",
	)
	.execute(&mut *tx)
	.await?;
	let (schema, ledger, entity): (bool, bool, bool) = sqlx::query_as(
		"SELECT to_regnamespace('edda_galaxy') IS NOT NULL,
			to_regclass('edda_galaxy.migration') IS NOT NULL,
			to_regclass('edda_galaxy.entity') IS NOT NULL",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		!entity,
		"this database still has the tables that the typed galaxy schema replaced; \
		 drop them with `edd-galaxy-sync drop-retained` of revision 71796ebc"
	);
	ensure!(
		ledger || !schema,
		"the database has a schema edda_galaxy that Eddington did not create; nothing was changed"
	);
	// Requests of running programs would queue behind a statement that waits for a table.
	sqlx::raw_sql("SET LOCAL lock_timeout = '5s'")
		.execute(&mut *tx)
		.await?;
	if schema {
		check(&mut tx).await?;
	} else {
		sqlx::raw_sql(SQL).execute(&mut *tx).await?;
		let shape = shape(&mut tx, SCHEMA).await?;
		record(&mut tx, VERSION, SQL, &shape).await?;
	}
	for (version, sql) in LATER {
		let applied: Option<String> =
			sqlx::query_scalar("SELECT checksum FROM edda_galaxy.migration WHERE version = $1")
				.bind(version)
				.fetch_optional(&mut *tx)
				.await?;
		if let Some(applied) = applied {
			ensure!(applied == checksum(sql), "galaxy migration checksum drift");
		} else {
			sqlx::raw_sql(sql)
				.execute(&mut *tx)
				.await
				.with_context(|| format!("galaxy migration {version} failed"))?;
			record(&mut tx, version, sql, &Value::Null).await?;
		}
	}
	tx.commit().await?;
	Ok(())
}

/// Whether this program can use the schema that it found.
async fn check(db: &mut PgConnection) -> Result<()> {
	// The first versions of the ledger don't have the last column.
	let applied: Vec<(i32, bool)> = sqlx::query_as(
		"SELECT version, coalesce((to_jsonb(m)->>'is_breaking')::boolean, false)
		FROM edda_galaxy.migration m",
	)
	.fetch_all(&mut *db)
	.await?;
	let contains = |wanted: i32| applied.iter().any(|(version, _)| *version == wanted);
	let latest = LATER.last().map_or(VERSION, |(version, _)| *version);
	let newer: Vec<_> = applied
		.iter()
		.filter(|(version, _)| *version > latest)
		.collect();
	ensure!(
		newer.iter().all(|(_, is_breaking)| !is_breaking),
		"a newer program changed the edda_galaxy schema in a way that this one can't use"
	);
	let found = shape(db, SCHEMA).await?;
	if contains(VERSION) {
		let (checksum, recorded): (String, Value) =
			sqlx::query_as("SELECT checksum, shape FROM edda_galaxy.migration WHERE version = $1")
				.bind(VERSION)
				.fetch_one(&mut *db)
				.await?;
		ensure!(
			checksum == self::checksum(SQL),
			"galaxy migration checksum drift"
		);
		// Only the newer program knows what it added.
		ensure!(
			!newer.is_empty() || recorded == found,
			"galaxy schema drift"
		);
	} else {
		ensure!(contains(DROPPED), "unknown galaxy migration");
		ensure!(
			expected(db).await? == found,
			"the edda_galaxy schema differs from what its migrations create"
		);
		record(db, VERSION, SQL, &found).await?;
	}
	Ok(())
}

/// The shape that [`SQL`] creates, in the server's own words.
async fn expected(db: &mut PgConnection) -> Result<Value> {
	let mut trial = db.begin().await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(SQL.replace(SCHEMA, EXPECTED)))
		.execute(&mut *trial)
		.await?;
	let shape = shape(&mut trial, EXPECTED).await?;
	trial.rollback().await?;
	serde_json::from_str(&shape.to_string().replace(EXPECTED, SCHEMA))
		.context("invalid schema shape")
}

async fn shape(db: &mut PgConnection, schema: &str) -> Result<Value> {
	Ok(sqlx::query_scalar(include_str!("shape.sql"))
		.bind(schema)
		.fetch_one(db)
		.await?)
}

async fn record(db: &mut PgConnection, version: i32, sql: &str, shape: &Value) -> Result<()> {
	sqlx::query("INSERT INTO edda_galaxy.migration (version, checksum, shape) VALUES ($1, $2, $3)")
		.bind(version)
		.bind(checksum(sql))
		.bind(shape)
		.execute(db)
		.await?;
	Ok(())
}

fn checksum(sql: &str) -> String {
	format!("{:x}", Sha256::digest(sql))
}
