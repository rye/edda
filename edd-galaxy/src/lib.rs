//! What the programs that fill the galaxy database share: their state, and the format of
//! the map.
//!
//! Eddington keeps its public facts about the galaxy, such as systems and markets, in the
//! PostgreSQL schema `galaxy`. The programs that fill it need to remember more: how far
//! an import is, what a worker did last, when the map was built. That *operational state*
//! is in the schema `edda_galaxy`, which this crate creates.
//!
//! # Which crate to use
//!
//! **This crate can't find a system, a station or a price. New code that asks about the
//! galaxy should use `edd-galaxy-search`.**
//!
//! | Crate | Use it to |
//! |---|---|
//! | `edd-galaxy-search` | Search the schema `galaxy`: systems, bodies, stations, markets, routes, materials |
//! | `edd-galaxy-store` | Create the schema `galaxy` and write to it |
//! | `edd-galaxy-model` | Read EDDN messages and Spansh records into the form that the store accepts |
//! | `edd-galaxy` (this crate) | Read or write the state of the programs, and the tiles of the map |
//! | `edd-galaxy-sync` | Run the programs themselves: the listener, the worker, imports, maintenance and the build of the map |
//! | `edd-catalog`, `edd-search` | Work with the *material catalog*, a separate store that the documentation of the program `eddington` explains |
//!
//! `edd-galaxy-sync` uses most of this crate. The API server `edd-ingest-api` uses the
//! storage limit, the descriptions of the tables and [`explorer::v3::UnscannedCheck`].
//!
//! # What is here
//!
//! - **The schema.** [`migrate`] creates `edda_galaxy` or brings it up to date.
//!   [`grant_reader`] lets a login search the schema `galaxy` and read the tiles of the map.
//!   [`grant_dashboard`] lets the login of the dashboard read the reports, and ask the
//!   maintenance for a dump or a new map. [`table_description`] and [`index_description`]
//!   say what each table and index is for. The programs use the tables with their own SQL.
//! - **The map.** [`explorer`] has the format of the map tiles that the dashboard draws.
//!   `edd-galaxy-sync` writes them to the table `edda_galaxy.explorer_tile`, and their
//!   manifest to `edda_galaxy.explorer_generation`. A *map generation* is one complete set
//!   of tiles. A reader takes the newest one whose `status` is `ready`, whose `format` it
//!   knows, and whose manifest does not have `withdrawn`. The dashboard's server `edd-ui`
//!   does it in `src/native.rs`.
//! - **What is read from EDDN.** EDDN is a public network on which players share what
//!   their game reports. Each message has a *schema*, such as `journal/1`, and many have
//!   an *event*, such as `Docked`. [`projected_schemas`] lists the schemas that Eddington
//!   reads for an event. A public archive keeps the messages in daily files, one for each
//!   *family*. [`projected_archive_families`], [`archive_messages`] and
//!   [`archive_family_needs`] say which files to import, and in which order.
//! - **Facts for coverage reports.** [`timestamp`], [`spansh_system_observed_at`],
//!   [`eddn_system_name`] and [`is_without_system`] read single values from a message or
//!   a Spansh record.
//! - **Room on the disk.** [`storage_limit`] says whether there is room for more data.
//! - **Time spent.** [`write_timing`] measures the phases of a write to the database.
//!
//! ```
//! use edd_galaxy::{ArchiveNeeds, archive_family_needs, projected_schemas};
//!
//! // An arrival in a system comes in messages of one schema.
//! assert_eq!(projected_schemas("FSDJump").collect::<Vec<_>>(), ["journal/1"]);
//!
//! // Market prices name a system without its position, so it must be known first.
//! assert_eq!(archive_family_needs("Commodity"), ArchiveNeeds::Systems);
//! ```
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

/// Lets a role read the schema `galaxy` and the map tiles.
///
/// The role must exist, and may not have any power over the database server. It gets the
/// right to read the tables that exist now, so first create both schemas: this one with
/// [`migrate`], and `galaxy` with `edd-galaxy-store`. `eddington galaxy migrate` does both.
///
/// The module `reader_scope` of `edd-catalog` makes a pool for such a login that checks
/// that it can only read.
///
/// # Errors
/// Returns an error if the role does not exist or has unsafe privileges, if the database
/// has no tables of either schema, or if a database command fails.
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
		"SELECT quote_ident(nspname) FROM pg_namespace \
		WHERE nspname IN ('galaxy','edda_galaxy')",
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

/// Lets the login that serves the dashboard read the reports, and ask for Spansh dumps
/// and map tiles.
///
/// It must not be the login of the galaxy search, which refuses to run with one that can
/// write. This gives no access to the schema `galaxy`.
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
	let safe: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1 AND NOT(rolsuper OR \
		rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls))",
	)
	.bind(role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		safe,
		"{role} must be an existing restricted PostgreSQL role"
	);
	Ok(format!("\"{}\"", role.replace('"', "\"\"")))
}
