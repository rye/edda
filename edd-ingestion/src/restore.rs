//! Registered sources before a backup and after a restore.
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
/// How much work still uses the registered sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceReadiness {
	active_leases: i64,
	running_attempts: i64,
	reservations: i64,
}

impl SourceReadiness {
	/// Whether no valid lease, no running attempt and no
	/// [reservation](crate::ResourceReservation) is left.
	///
	/// Leases that ran out don't count. The next [`claim`](crate::claim) takes them back.
	#[must_use]
	pub fn is_quiescent(&self) -> bool {
		self.active_leases == 0 && self.running_attempts == 0 && self.reservations == 0
	}
}

async fn readiness(db: &mut PgConnection) -> Result<SourceReadiness> {
	let row = sqlx::query(
		"SELECT (SELECT count(*) FROM edda_ingestion.source_reference) AS sources,(SELECT \
		count(*) FROM edda_ingestion.work) AS work,(SELECT count(*) FROM \
		edda_ingestion.work WHERE state='leased' AND lease_until>clock_timestamp()) \
		AS leases,(SELECT count(*) FROM edda_ingestion.attempt a JOIN \
		edda_ingestion.work w ON w.id=a.job_id AND w.fence=a.fence WHERE \
		a.state='running' AND w.lease_until>clock_timestamp()) AS running_attempts,\
		(SELECT count(*) FROM edda_ingestion.resource_reservation) AS reservations",
	)
	.fetch_one(db)
	.await?;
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
/// Counts the leases, attempts and reservations that are still open.
///
/// A backup asks for it before it begins. It knows only what is in the database, and not
/// whether some program writes files.
///
/// # Errors
///
/// Returns an error if the login doesn't have the rights of an operator, the database has
/// more sources, jobs or reservations than this crate allows, or a query fails.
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
/// Marks all sources as missing after a database was restored, perhaps on another machine.
///
/// The files may not be there any more, and the old measurement of the disk says nothing
/// about a new one. So the sources have to be registered again, and
/// [`observe_resources`](crate::observe_resources) called again. Finished jobs and the
/// catalog stay as they are. No file is changed.
///
/// It returns a JSON report with the number of sources that it marked.
///
/// # Errors
///
/// Returns an error if the login doesn't have the rights of an operator, something is still
/// open (see [`SourceReadiness::is_quiescent`]), or the change fails or takes more than 10
/// seconds.
pub async fn quiesce_restored_sources(db: &mut PgConnection) -> Result<Value> {
	let mut tx = db.begin().await?;
	let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
		crate::lock(&mut tx).await?;
		operator(&mut tx).await?;
		let before = readiness(&mut tx).await?;
		ensure!(
			before.is_quiescent(),
			"restored source recovery refuses active leases/attempts or acquisition \
			commitments"
		);
		let sources: Vec<String> = sqlx::query_scalar(
			"SELECT source_id FROM edda_ingestion.source_access \
			WHERE state='available' ORDER BY source_id LIMIT 4097",
		)
		.fetch_all(&mut *tx)
		.await?;
		ensure!(
			sources.len() <= 4096,
			"restored source path inventory exceeds finite bound"
		);
		let invalidated = sqlx::query(
			"UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton",
		)
		.execute(&mut *tx)
		.await?
		.rows_affected();
		for id in &sources {
			crate::mark_source_missing(&mut tx, id).await?;
		}
		Ok::<_, anyhow::Error>(json!({
			"status":"restored_sources_quiesced",
			"sources_marked_missing":sources.len(),
			"resource_observations_invalidated":invalidated,
			"files_deleted":false,
			"permanent_identity_changed":false,
			"prepared_sources_require_explicit_reverification":true,
			"physical_resource_policy_requires_target_host_review":true
		}))
	})
	.await
	.map_err(|_elapsed| anyhow::anyhow!("bounded restored-source recovery timed out"))
	.and_then(|v| v);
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
