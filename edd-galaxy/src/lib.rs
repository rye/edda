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
/// Returns an error if the role does not exist or has unsafe privileges, if the database
/// has no galaxy tables, or if a database command fails.
pub async fn grant_reader(db: &mut PgConnection, role: &str) -> Result<()> {
	let quoted = restricted(db, role).await?;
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

/// Lets the login that serves the dashboard read the reports, and ask for Spansh dumps and
/// map tiles.
/// It must not be the login of the galaxy search, which refuses to run with one that can
/// write.
///
/// # Errors
/// Returns an error if the role does not exist or has unsafe privileges, or if a database
/// command fails.
pub async fn grant_dashboard(db: &mut PgConnection, role: &str) -> Result<()> {
	let role = restricted(db, role).await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"GRANT USAGE ON SCHEMA edda_galaxy TO {role};
		GRANT SELECT ON edda_galaxy.coverage_snapshot, edda_galaxy.eddn_recent_outcome,
			edda_galaxy.eddn_worker_status, edda_galaxy.explorer_generation,
			edda_galaxy.explorer_tile, edda_galaxy.import_progress,
			edda_galaxy.maintenance_status, edda_galaxy.query_collector_status,
			edda_galaxy.query_component, edda_galaxy.query_finding, edda_galaxy.query_statement,
			edda_galaxy.query_window, edda_galaxy.query_window_summary,
			edda_galaxy.spansh_request, edda_galaxy.tile_job, edda_galaxy.write_timing TO {role};
		GRANT SELECT (holder, expires_at) ON edda_galaxy.maintenance_lease TO {role};
		GRANT INSERT (tier), UPDATE (requested_at) ON edda_galaxy.spansh_request TO {role};
		GRANT UPDATE (command, generation, unscanned_check, commanded_at, every_days)
			ON edda_galaxy.tile_job TO {role};"
	)))
	.execute(db)
	.await?;
	Ok(())
}

/// The quoted name of a role that has no power over the server.
async fn restricted(db: &mut PgConnection, role: &str) -> Result<String> {
	let safe: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1 AND NOT(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls))").bind(role).fetch_one(&mut *db).await?;
	ensure!(
		safe,
		"{role} must be an existing restricted PostgreSQL role"
	);
	Ok(format!("\"{}\"", role.replace('"', "\"\"")))
}
