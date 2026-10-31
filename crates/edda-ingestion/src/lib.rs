//! Durable public-source work. No private journal access or interactive downloads.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
mod source;
pub use edda_prepared_source::PreparedSource;
pub use source::{mark_source_missing, register_prepared_source, register_prepared_source_guarded};
pub mod broad;
pub mod broad_restore;
mod interest;
mod resources;
mod restore;
pub use resources::{
    AcquisitionReservation, ResourcePolicy, begin_acquisition, begin_renewable_acquisition,
    configure_resource_policy, finish_acquisition, local_resource_identity, observe_resources,
    registered_resource_summary, release_resources, renew_acquisition, require_measured_source,
    require_measured_source_file, reserve_resources, resource_admission, resource_reservations,
    validate_acquisition,
};
pub use restore::{quiesce_restored_sources, restore_source_readiness};
pub mod operator;
mod work;
pub use edda_catalog::import::DetailTier;
pub use interest::{
    active_lease_systems, enqueue_interest, retain_interest_jobs, withdraw_interest,
    withdraw_interests, work_states,
};
pub use work::{
    Lease, Request, claim, enqueue, finish, retry, run_one, run_one_with_lease, status,
};

const MIGRATION: &str = include_str!("../../../migrations/0008_public_ingestion.sql");
const INTEREST_MIGRATION: &str = include_str!("../../../migrations/0009_ingestion_interests.sql");
const SERVICE_MIGRATION: &str =
    include_str!("../../../migrations/0013_ingestion_service_ports.sql");
const IMPORT_CAPABILITY_MIGRATION: &str =
    include_str!("../../../migrations/0018_ingestion_import_capabilities.sql");
const RESOURCE_MIGRATION: &str = include_str!("../../../migrations/0020_resource_admission.sql");
const BROAD_MIGRATION: &str = include_str!("../../../migrations/0022_broad_scan_progress.sql");
const BROAD_RESTORE_MIGRATION: &str =
    include_str!("../../../migrations/0026_broad_restore_review.sql");
const RENEWAL_MIGRATION: &str = include_str!("../../../migrations/0029_acquisition_renewal.sql");
const QUARANTINE_MIGRATION: &str =
    include_str!("../../../migrations/0034_source_record_quarantine.sql");
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
    edda_catalog::migrate(db).await?;
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
        .execute(&mut *tx)
        .await?;
    for (version, migration) in [
        (8, MIGRATION),
        (9, INTEREST_MIGRATION),
        (13, SERVICE_MIGRATION),
        (18, IMPORT_CAPABILITY_MIGRATION),
        (20, RESOURCE_MIGRATION),
        (22, BROAD_MIGRATION),
        (26, BROAD_RESTORE_MIGRATION),
        (29, RENEWAL_MIGRATION),
        (34, QUARANTINE_MIGRATION),
    ] {
        let hash = digest(migration.as_bytes());
        let old: Option<String> =
            sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=$1")
                .bind(version)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(old) = old {
            ensure!(
                old == hash,
                "ingestion migration differs from applied schema"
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
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn code(value: &str, max: usize) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= max
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        "invalid bounded operational code"
    );
    Ok(())
}
pub(crate) async fn lock(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
