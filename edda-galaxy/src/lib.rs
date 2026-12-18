//! The `edda_galaxy` schema of operational state beside the typed `galaxy`
//! schema, the format of the map tiles, and which EDDN messages are read.
use anyhow::{Context, Result, ensure};
use sqlx::PgConnection;

mod eddn;
pub mod explorer;
mod migration;
mod observed;
mod storage_descriptions;
pub mod storage_limit;
pub mod write_timing;
pub use eddn::{
	ArchiveNeeds, archive_family_needs, archive_messages, eddn_short_schema,
	projected_archive_families, projected_schemas,
};
pub use migration::migrate;
pub use observed::{
	UNKNOWN_SPANSH_TIME, eddn_system_name, is_without_system, spansh_system_observed_at, timestamp,
};
pub use storage_descriptions::{index_description, table_description};

/// Lets a role read the galaxy and the map tiles. The role must exist and may not
/// have any power over the database.
///
/// # Errors
/// Returns an error if the role has unsafe privileges or a database command fails.
pub async fn grant_reader(db: &mut PgConnection, role: &str) -> Result<()> {
	let safe: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1 AND NOT(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls))").bind(role).fetch_one(&mut *db).await?;
	ensure!(
		safe,
		"reader must be an existing restricted PostgreSQL role"
	);
	let quoted = format!("\"{}\"", role.replace('"', "\"\""));
	// A database can have only one of the schemas.
	let tables: Vec<String> = sqlx::query_scalar(
		"SELECT c.oid::regclass::text FROM pg_class AS c JOIN pg_namespace AS n ON n.oid=c.relnamespace
		 WHERE c.relkind='r' AND (n.nspname='galaxy' OR n.nspname='edda_galaxy' AND c.relname IN
			('explorer_generation','explorer_tile'))",
	)
	.fetch_all(&mut *db)
	.await?;
	let schemas: Vec<String> = sqlx::query_scalar(
		"SELECT quote_ident(nspname) FROM pg_namespace WHERE nspname IN ('galaxy','edda_galaxy')",
	)
	.fetch_all(&mut *db)
	.await?;
	ensure!(!tables.is_empty(), "the database has no galaxy tables");
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"GRANT USAGE ON SCHEMA {} TO {quoted}; GRANT SELECT ON {} TO {quoted};",
		schemas.join(","),
		tables.join(",")
	)))
	.execute(db)
	.await?;
	Ok(())
}
