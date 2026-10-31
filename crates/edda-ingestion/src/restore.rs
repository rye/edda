//! Operator-only post-restore source recovery. No filesystem mutation or service grants.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};

async fn operator(db: &mut PgConnection) -> Result<()> {
    let allowed: bool = sqlx::query_scalar("SELECT edda_ingestion.import_operator()")
        .fetch_one(db)
        .await?;
    ensure!(
        allowed,
        "restored-source recovery requires an explicit database operator session"
    );
    Ok(())
}
async fn readiness(db: &mut PgConnection) -> Result<Value> {
    let row=sqlx::query("SELECT (SELECT count(*) FROM edda_ingestion.source_reference) AS sources,(SELECT count(*) FROM edda_ingestion.work) AS work,(SELECT count(*) FROM edda_ingestion.work WHERE state='leased' AND lease_until>clock_timestamp()) AS leases,(SELECT count(*) FROM edda_ingestion.attempt a JOIN edda_ingestion.work w ON w.id=a.job_id AND w.fence=a.fence WHERE a.state='running' AND w.lease_until>clock_timestamp()) AS running_attempts,(SELECT count(*) FROM edda_ingestion.resource_reservation) AS reservations").fetch_one(db).await?;
    let sources: i64 = row.get("sources");
    let work: i64 = row.get("work");
    let leases: i64 = row.get("leases");
    let attempts: i64 = row.get("running_attempts");
    let reservations: i64 = row.get("reservations");
    ensure!(
        sources <= 4096 && work <= 8192 && reservations <= 2,
        "restore source/work/reservation inventory exceeds finite service bounds"
    );
    Ok(
        json!({"quiescent":leases==0 && attempts==0 && reservations==0,"registered_sources":sources,"active_leases":leases,"active_running_attempts":attempts,"outstanding_acquisition_reservations":reservations,"expired_leases_require_fenced_recovery":true}),
    )
}
/// Aggregate source-side readiness; never certifies absence of private file
/// writers or external clients. Backup/restore owns those separate checks.
pub async fn restore_source_readiness(db: &mut PgConnection) -> Result<Value> {
    let mut tx = db.begin().await?;
    let result = async {
        crate::lock(&mut tx).await?;
        operator(&mut tx).await?;
        readiness(&mut tx).await
    }
    .await;
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
/// On an offline restored target, invalidate physical measurements and every
/// available prepared-file path atomically. Keep IDs/digests/completed receipts;
/// expired source leases follow the existing owner port's monotonic fence rules.
pub async fn quiesce_restored_sources(db: &mut PgConnection) -> Result<Value> {
    let mut tx = db.begin().await?;
    let result=tokio::time::timeout(std::time::Duration::from_secs(10),async {
        crate::lock(&mut tx).await?;operator(&mut tx).await?;
        let before=readiness(&mut tx).await?;ensure!(before["quiescent"]==true,"restored source recovery refuses active leases/attempts or acquisition commitments");
        let sources:Vec<String>=sqlx::query_scalar("SELECT source_id FROM edda_ingestion.source_access WHERE state='available' ORDER BY source_id LIMIT 4097").fetch_all(&mut *tx).await?;
        ensure!(sources.len()<=4096,"restored source path inventory exceeds finite bound");
        let invalidated=sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton").execute(&mut *tx).await?.rows_affected();
        for id in &sources {crate::mark_source_missing(&mut tx,id).await?;}
        Ok::<_,anyhow::Error>(json!({"status":"restored_sources_quiesced","sources_marked_missing":sources.len(),"resource_observations_invalidated":invalidated,"files_deleted":false,"permanent_identity_changed":false,"prepared_sources_require_explicit_reverification":true,"physical_resource_policy_requires_target_host_review":true}))
    }).await.map_err(|_|anyhow::anyhow!("bounded restored-source recovery timed out")).and_then(|v|v);
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
