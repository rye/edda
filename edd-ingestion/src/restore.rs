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
/// Work that still uses the registered sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceReadiness {
	active_leases: i64,
	running_attempts: i64,
	reservations: i64,
}

impl SourceReadiness {
	/// Whether nothing uses the sources. Expired leases don't count: they still
	/// need the fenced recovery.
	#[must_use]
	pub fn is_quiescent(&self) -> bool {
		self.active_leases == 0 && self.running_attempts == 0 && self.reservations == 0
	}
}

async fn readiness(db: &mut PgConnection) -> Result<SourceReadiness> {
	let row=sqlx::query("SELECT (SELECT count(*) FROM edda_ingestion.source_reference) AS sources,(SELECT count(*) FROM edda_ingestion.work) AS work,(SELECT count(*) FROM edda_ingestion.work WHERE state='leased' AND lease_until>clock_timestamp()) AS leases,(SELECT count(*) FROM edda_ingestion.attempt a JOIN edda_ingestion.work w ON w.id=a.job_id AND w.fence=a.fence WHERE a.state='running' AND w.lease_until>clock_timestamp()) AS running_attempts,(SELECT count(*) FROM edda_ingestion.resource_reservation) AS reservations").fetch_one(db).await?;
	let sources: i64 = row.get("sources");
	let work: i64 = row.get("work");
	let reservations: i64 = row.get("reservations");
	ensure!(
		sources <= 4096 && work <= 8192 && reservations <= 2,
		"restore source/work/reservation inventory exceeds finite service bounds"
	);
	Ok(SourceReadiness {
		active_leases: row.get("leases"),
		running_attempts: row.get("running_attempts"),
		reservations,
	})
}
/// Aggregate source-side readiness; never certifies absence of private file
/// writers or external clients. Backup/restore owns those separate checks.
///
/// # Errors
/// Returns an error if restored source and work readiness cannot be inspected.
pub async fn restore_source_readiness(db: &mut PgConnection) -> Result<SourceReadiness> {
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
/// On an offline restored target, invalidate physical measurements and every available
/// prepared-file path atomically.
///
/// Keep IDs/digests/completed receipts; expired source leases follow the existing owner
/// port's monotonic fence rules.
///
/// # Errors
/// Returns an error if a lease, an attempt or an acquisition reservation is still active,
/// if there are too many sources, or if the database update fails or times out.
pub async fn quiesce_restored_sources(db: &mut PgConnection) -> Result<Value> {
	let mut tx = db.begin().await?;
	let result=tokio::time::timeout(std::time::Duration::from_secs(10),async {
        crate::lock(&mut tx).await?;operator(&mut tx).await?;
        let before=readiness(&mut tx).await?;ensure!(before.is_quiescent(),"restored source recovery refuses active leases/attempts or acquisition commitments");
        let sources:Vec<String>=sqlx::query_scalar("SELECT source_id FROM edda_ingestion.source_access WHERE state='available' ORDER BY source_id LIMIT 4097").fetch_all(&mut *tx).await?;
        ensure!(sources.len()<=4096,"restored source path inventory exceeds finite bound");
        let invalidated=sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton").execute(&mut *tx).await?.rows_affected();
        for id in &sources {crate::mark_source_missing(&mut tx,id).await?;}
        Ok::<_,anyhow::Error>(json!({"status":"restored_sources_quiesced","sources_marked_missing":sources.len(),"resource_observations_invalidated":invalidated,"files_deleted":false,"permanent_identity_changed":false,"prepared_sources_require_explicit_reverification":true,"physical_resource_policy_requires_target_host_review":true}))
    }).await.map_err(|_elapsed|anyhow::anyhow!("bounded restored-source recovery timed out")).and_then(|v|v);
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
