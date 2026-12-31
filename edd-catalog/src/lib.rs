//! The material catalog: imported facts about some star systems, and where each came
//! from.
//!
//! The *material catalog* is the PostgreSQL schema `edda_catalog`. It has chosen systems
//! from the data of two public providers, Spansh and EDSM. It keeps what each source
//! said apart, so that a reader can see where a value came from and which sources
//! disagree. This crate creates the schema, imports into it, reads it, and deletes
//! details from it to save space.
//!
//! # Which crate to use
//!
//! **For questions about the galaxy, new code should use `edd-galaxy-search`, not this
//! crate.** Eddington has two separate stores of public facts, and neither gets its data
//! from the other:
//!
//! | Store | What it has | Crates |
//! |---|---|---|
//! | The galaxy, schema `galaxy` | Everything that was read from EDDN messages and Spansh dumps: systems, bodies, stations, markets | `edd-galaxy-model` reads the records, `edd-galaxy-store` writes the tables, `edd-galaxy-search` answers questions |
//! | The material catalog, schema `edda_catalog` | Systems, bodies and raw materials of the imported systems only, with their sources | `edd-catalog` (this crate), and `edd-search` for the search by material |
//!
//! The crate `edd-galaxy` is neither of them. It has the state of the programs that fill
//! the first store.
//!
//! The material catalog is in use for these things:
//!
//! - The MCP server reads it for the tools `search_bodies`, `get_system`, `get_body`,
//!   `get_cache_coverage` and `find_route_neutron_stars`, if it has a catalog database.
//! - `eddington catalog`, in the crate `edd-catalog-cli`, manages it by hand.
//! - `edd-ingestion` runs import jobs. `edd-cache` decides which systems should get
//!   details, and which can lose them.
//! - `edd-runtime` includes it in backups and storage reports.
//!
//! The HTTP API takes only the read-only connection pool of [`reader_scope`] from here,
//! for its reads of the other store.
//!
//! # Terms
//!
//! - The *catalog* is the material catalog, in this crate and in `edd-search`. Texts about
//!   the schema `galaxy` sometimes use the word for that schema.
//! - A *source* is the data of a provider, Spansh or EDSM: a file, or an answer of its
//!   API. In `edd-ingestion` a source is an extract that was registered there.
//! - A *prepared source*, or *extract*, is a directory with the normalized records of
//!   some systems from one source. `edd-importer` makes it, and `edd-prepared-source`
//!   describes its files. The *normalizer revision* in it says which version of the rules
//!   made it.
//! - An *artifact* is one extract that was imported. Its key has 64 hex digits. Each
//!   observation in the catalog belongs to an artifact. The parameters and fields called
//!   `artifact_sha256` are something else: the digest of the provider's file.
//! - The *catalog generation* is a number that grows when an import, a deletion or a
//!   correction changes the catalog. A caller that acts on something that it read passes
//!   on the generation of that reading. If it is no longer current, the call fails and
//!   nothing happens.
//! - A *tier* is how much detail was imported: `system_coordinates`, `body_details` or
//!   `body_materials`. Each includes the ones before it. See
//!   [`DetailTier`](edd_domain::DetailTier).
//! - *Coverage* says what one artifact gave for one tier of one system. See
//!   [`coverage_for_system`].
//! - To *hydrate* a system is to import its details. *Eviction* deletes them again. See
//!   [`retention`].
//!
//! # The ways into the catalog
//!
//! There are three, and all of them import extracts. A broad scan makes its own, a small
//! temporary one for each chunk.
//!
//! | Way | How much | After a crash |
//! |---|---|---|
//! | Directly, with [`load_extract`], [`reconcile_extract`] or [`load_scoped_extract`], or with `eddington catalog load` | One extract, with any number of systems. [`load_scoped_extract`] accepts at most 64 | Nothing was imported. Repeat the call |
//! | As a job in the queue of `edd-ingestion`, with `eddington import-work` | Extracts of at most 64 systems | A worker tries the whole job again |
//! | As a broad scan, with `eddington broad-scan` | One Spansh file of up to 1 GiB, in chunks of at most 64 systems | The chunks stay, and the run can go on after them |
//!
//! **No service gets the data by itself.** `edd-cache` only adds jobs to the queue, for
//! example because somebody asked for details about an area. If no registered extract has
//! all systems of such a job, it waits for one, and fails if none comes in time. It takes
//! a person to provide one:
//!
//! 1. Make an extract, with `eddington import` from a local file of Spansh or EDSM, or
//!    with `eddington region-prepare`, which downloads a few systems from EDSM.
//! 2. Register it, with `eddington import-work register`.
//! 3. Have a worker running: `eddington import-work work`.
//!
//! # Use
//!
//! 1. [`migrate`] creates or updates the schema.
//! 2. Import in one of the ways above.
//! 3. Read with the functions of [`read`]. The search by material is in the crate
//!    `edd-search`.
//!
//! ```
//! use edd_catalog::read::{LookupOutcome, SystemSelector, resolve_system};
//! use edd_domain::PositionLy;
//!
//! /// The position of the only system with this name, if the catalog has it.
//! async fn position(
//!     db: &mut sqlx::PgConnection,
//!     name: &str,
//! ) -> anyhow::Result<Option<PositionLy>> {
//!     let selector = SystemSelector::Name { name: name.into() };
//!     let lookup = resolve_system(db, &selector, 10).await?;
//!     Ok(match lookup.outcome {
//!         LookupOutcome::Resolved(system) => system.position_ly,
//!         // Unknown here, or several systems have this name.
//!         _ => None,
//!     })
//! }
//! ```
//!
//! Functions that take a connection start their own transaction, unless their text says
//! otherwise. They set short time limits, so a slow or locked database gives an error
//! instead of a long wait. Those that write also work inside a transaction that `SQLx`
//! opened, and are then a part of it. They refuse one that was opened with a plain
//! `BEGIN`. Those that only read can't be called inside a transaction, unless their text
//! says that they start none.
//!
//! # What it does not do
//!
//! It downloads nothing, and it has nothing private about a commander. That the catalog
//! lacks a system or a body does not mean that the game does.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
mod coverage;
pub use coverage::{catalog_generation, coverage_for_system};
mod identity;
mod measurements;
mod projection;
pub use measurements::{ResourceCounts, resource_counts};
mod leased_import;
pub use leased_import::{ImportLease, load_leased_extract};
pub mod retention;
pub use identity::{PositionSelection, resume_position_selection, select_position};
pub mod cache_data;
mod import;
pub mod read;
pub mod reader_scope;
mod regional_coverage;
pub use import::{
	BroadChunkKind, ExtractSelection, ImportCoverage, ImportReceipt, load_broad_chunk,
	load_extract, load_scoped_extract, reconcile_extract,
};
pub use regional_coverage::{CoverageSphere, coverage_for_region};

const MIGRATION: &str = include_str!("../../migrations/0001_sample_catalog.sql");
const INTEGRITY_MIGRATION: &str = include_str!("../../migrations/0003_catalog_integrity.sql");
const COVERAGE_MIGRATION: &str =
	include_str!("../../migrations/0004_catalog_coverage_retention.sql");
const IDENTITY_MIGRATION: &str = include_str!("../../migrations/0005_catalog_identity.sql");
const LOOKUP_MIGRATION: &str = include_str!("../../migrations/0006_catalog_lookup_indexes.sql");
const PROJECTION_MIGRATION: &str =
	include_str!("../../migrations/0007_source_projection_revision.sql");
const MANIFEST_PRIVACY_MIGRATION: &str =
	include_str!("../../migrations/0011_public_manifest_privacy.sql");
const MUTATION_PORT_MIGRATION: &str =
	include_str!("../../migrations/0012_catalog_mutation_ports.sql");
const LEASED_IMPORT_MIGRATION: &str =
	include_str!("../../migrations/0017_catalog_leased_import.sql");
const EQUIVALENT_BODY_MIGRATION: &str =
	include_str!("../../migrations/0025_equivalent_body_projection.sql");

const SOURCE_SPHERE_MIGRATION: &str =
	include_str!("../../migrations/0042_catalog_source_sphere.sql");

/// Creates the role `edda_material_reader` if needed, and lets it read the public tables.
///
/// The role can log in and can read what [`read`] and `edd-search` need. It can write
/// nothing. This is a step for an operator, because only a login that may create roles
/// and grant rights can do it.
///
/// Do not call it inside a transaction: it would commit that.
///
/// # Errors
///
/// Returns an error if the schema is missing, or if the login may not do this.
pub async fn configure_material_reader(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(include_str!("configure_reader.sql"))
		.execute(db)
		.await?;
	Ok(())
}
/// Creates the schema of the catalog, or brings it up to date.
///
/// Migrations that were applied before are skipped, so it is safe to call this again. It
/// is one transaction. The first run installs the PostgreSQL extension `cube`.
///
/// # Errors
///
/// Returns an error if an applied migration differs from the one in this program, or if
/// the database fails, for example because the login has too few rights. Nothing has
/// changed then.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='30s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *tx)
		.await?;
	sqlx::raw_sql("CREATE SCHEMA IF NOT EXISTS edda_catalog; CREATE TABLE IF NOT EXISTS edda_catalog.schema_migration(version integer PRIMARY KEY,sha256 text NOT NULL);").execute(&mut *tx).await?;
	for (version, migration) in [
		(1, MIGRATION),
		(3, INTEGRITY_MIGRATION),
		(4, COVERAGE_MIGRATION),
		(5, IDENTITY_MIGRATION),
		(6, LOOKUP_MIGRATION),
		(7, PROJECTION_MIGRATION),
		(11, MANIFEST_PRIVACY_MIGRATION),
		(12, MUTATION_PORT_MIGRATION),
		(17, LEASED_IMPORT_MIGRATION),
		(25, EQUIVALENT_BODY_MIGRATION),
		(42, SOURCE_SPHERE_MIGRATION),
	] {
		let hash = format!("{:x}", Sha256::digest(migration.as_bytes()));
		let existing: Option<String> =
			sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=$1")
				.bind(version)
				.fetch_optional(&mut *tx)
				.await?;
		if let Some(existing) = existing {
			ensure!(
				existing == hash,
				"applied migration differs from source; refusing schema drift"
			);
		} else {
			sqlx::raw_sql(migration).execute(&mut *tx).await?;
			sqlx::query("INSERT INTO edda_catalog.schema_migration VALUES($1,$2)")
				.bind(version)
				.bind(hash)
				.execute(&mut *tx)
				.await?;
		}
	}
	tx.commit().await?;
	Ok(())
}

/// Lists the numbers of the applied migrations, in ascending order.
///
/// Other crates record migrations in the same table, so this also has numbers that
/// [`migrate`] did not apply. It starts no transaction.
///
/// # Errors
///
/// Returns an error if the table can't be read, or has more than 64 entries.
pub async fn migration_versions(db: &mut PgConnection) -> Result<Vec<i32>> {
	let versions: Vec<i32> = sqlx::query_scalar(
		"SELECT version FROM edda_catalog.schema_migration ORDER BY version LIMIT 65",
	)
	.fetch_all(db)
	.await?;
	ensure!(
		versions.len() <= 64 && versions.iter().all(|v| *v > 0),
		"invalid bounded migration inventory"
	);
	Ok(versions)
}

fn increment_catalog_generation(generation: i64) -> Result<i64> {
	generation
		.checked_add(1)
		.context("catalog generation exhausted")
}

#[cfg(test)]
mod tests {
	use super::increment_catalog_generation;

	#[test]
	fn catalog_generation_stops_at_signed_maximum() {
		assert_eq!(
			increment_catalog_generation(i64::MAX - 1).unwrap(),
			i64::MAX
		);
		assert_eq!(
			increment_catalog_generation(i64::MAX)
				.unwrap_err()
				.to_string(),
			"catalog generation exhausted"
		);
	}
}
