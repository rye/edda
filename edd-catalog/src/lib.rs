//! Catalog-owned migration and sample loading; independent of journal transport.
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

/// Operator-only role setup; never called by request handlers.
///
/// # Errors
///
/// Returns an error if the database rejects the reader capability configuration.
pub async fn configure_material_reader(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(include_str!("configure_reader.sql"))
		.execute(db)
		.await?;
	Ok(())
}
/// Brings the schema of the catalog up to date.
///
/// # Errors
///
/// Returns an error if a schema migration or database operation fails.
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

/// Bounded operator inventory, including previously installed component versions.
/// A schema version being present is not full-spec acceptance or deployment.
///
/// # Errors
///
/// Returns an error if the database migration history cannot be read.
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
