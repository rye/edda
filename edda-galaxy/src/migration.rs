use crate::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

const VERSION: i32 = 85;
const SQL: &str = include_str!("../../migrations/0085_galaxy_operations.sql");
/// The migration that dropped the tables of the earlier layout.
const DROPPED: i32 = 82;
const SCHEMA: &str = "edda_galaxy";
/// Where the expected tables exist for a moment, to compare a schema from an
/// earlier build with them.
const EXPECTED: &str = "edda_galaxy_expected";

/// Creates the `edda_galaxy` schema, or checks that it is as it was created.
///
/// # Errors
/// Returns an error if the schema is not one that this created or can take over,
/// or if the database fails. Nothing is changed then.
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
		 drop them with `edda-galaxy-sync drop-retained` of revision 71796ebc"
	);
	ensure!(
		ledger || !schema,
		"untracked galaxy schema; refusing to adopt existing objects"
	);
	if !schema {
		sqlx::raw_sql(SQL).execute(&mut *tx).await?;
		let shape = shape(&mut tx, SCHEMA).await?;
		record(&mut tx, &shape).await?;
		return Ok(tx.commit().await?);
	}
	let versions: Vec<i32> = sqlx::query_scalar("SELECT version FROM edda_galaxy.migration")
		.fetch_all(&mut *tx)
		.await?;
	ensure!(
		versions.iter().all(|version| *version <= VERSION),
		"a newer program set up the edda_galaxy schema"
	);
	let found = shape(&mut tx, SCHEMA).await?;
	if versions.contains(&VERSION) {
		let (checksum, recorded): (String, Value) =
			sqlx::query_as("SELECT checksum, shape FROM edda_galaxy.migration WHERE version = $1")
				.bind(VERSION)
				.fetch_one(&mut *tx)
				.await?;
		ensure!(
			checksum == self::checksum(),
			"galaxy migration checksum drift"
		);
		ensure!(recorded == found, "galaxy schema drift");
	} else {
		ensure!(versions.contains(&DROPPED), "unknown galaxy migration");
		ensure!(
			expected(&mut tx).await? == found,
			"the edda_galaxy schema differs from what its migrations create"
		);
		record(&mut tx, &found).await?;
	}
	tx.commit().await?;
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

async fn record(db: &mut PgConnection, shape: &Value) -> Result<()> {
	sqlx::query("INSERT INTO edda_galaxy.migration (version, checksum, shape) VALUES ($1, $2, $3)")
		.bind(VERSION)
		.bind(checksum())
		.bind(shape)
		.execute(db)
		.await?;
	Ok(())
}

fn checksum() -> String {
	format!("{:x}", Sha256::digest(SQL))
}
