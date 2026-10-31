//! Private cache policy and bounded intent. No journal/provider parsing.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
mod config;
mod demand_status;
pub use config::{AuthScope, DemandReceipt, DemandRequest, Policy, Priority, priority};
pub use demand_status::demand_status;
mod resources;
mod watermark;
pub use watermark::{WatermarkSelection, select_watermark_plan};
mod store;
pub use resources::{plan_watermark, resource_readiness};
pub use store::{
    InterestReconciliation, admit, configure, execute_eviction, interest_reconciliations,
    plan_eviction, prune_demands, read_policy, reconcile_interest, refresh_protection, set_pin,
    status, tick, update_interest,
};
pub mod http;
pub mod operator;
mod scan;
pub use scan::{FrozenScanSelection, ScanSphere, freeze_scan_selection};

const MIGRATION: &str = include_str!("../../../migrations/0010_cache_policy.sql");
const SERVICE_MIGRATION: &str = include_str!("../../../migrations/0014_cache_service_ports.sql");
const RECONCILIATION_MIGRATION: &str =
    include_str!("../../../migrations/0016_cache_interest_reconciliation.sql");
const PENDING_GENERATION_MIGRATION: &str =
    include_str!("../../../migrations/0019_cache_pending_generation.sql");
const RESOURCE_MIGRATION: &str =
    include_str!("../../../migrations/0021_cache_resource_admission.sql");
const WATERMARK_MIGRATION: &str =
    include_str!("../../../migrations/0033_cache_watermark_selection.sql");
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
    edda_ingestion::migrate(db).await?;
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    for (version, migration) in [
        (10, MIGRATION),
        (14, SERVICE_MIGRATION),
        (16, RECONCILIATION_MIGRATION),
        (19, PENDING_GENERATION_MIGRATION),
        (21, RESOURCE_MIGRATION),
        (33, WATERMARK_MIGRATION),
    ] {
        let hash = digest(migration.as_bytes());
        let old: Option<String> =
            sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=$1")
                .bind(version)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(old) = old {
            ensure!(old == hash, "applied cache migration differs from source");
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
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(crate) async fn lock(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SET LOCAL TIME ZONE 'UTC'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
