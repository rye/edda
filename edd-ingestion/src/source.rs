use crate::lock;
use anyhow::{Context, Result, ensure};
use edd_prepared_source::PreparedSource;
use serde::Serialize;
use sqlx::{Connection, PgConnection};

/// A source that jobs can now use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceRegistration {
	pub source_id: String,
	pub state: &'static str,
	pub bytes: u64,
	pub systems: usize,
	pub bodies: u64,
	pub normalizer_revision: i32,
}

/// Registers a prepared source, so that work can use it.
///
/// # Errors
/// Returns an error for invalid quarantine or source metadata, exhausted registry capacity,
/// or database failure.
pub async fn register_prepared_source(
	db: &mut PgConnection,
	source: &PreparedSource,
) -> Result<SourceRegistration> {
	register_source(db, source, None).await
}
/// Acquisition CLI publication boundary. Legacy prepared-source maintenance
/// remains compatible; measured application registration validates at commit.
///
/// # Errors
/// Returns an error if the measured reservation or prepared source is invalid, or
/// registration fails.
pub async fn register_prepared_source_guarded(
	db: &mut PgConnection,
	source: &PreparedSource,
	guard: &crate::AcquisitionReservation,
) -> Result<SourceRegistration> {
	register_source(db, source, Some(guard)).await
}
async fn register_source(
	db: &mut PgConnection,
	source: &PreparedSource,
	guard: Option<&crate::AcquisitionReservation>,
) -> Result<SourceRegistration> {
	if let Some(summary) = edd_prepared_source::manifest_quarantine(source.manifest())? {
		edd_prepared_source::verify_quarantine(source.directory(), &summary, &|| {
			if let Some(guard) = guard {
				guard.check_live()?;
			}
			Ok(())
		})?;
	}
	if let Some(guard) = guard {
		guard.check_live()?;
		ensure!(
			source.directory() == guard.source_target(),
			"prepared source does not match the reserved measured target"
		);
	}
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.source_reference")
		.fetch_one(&mut *tx)
		.await?;
	let exists: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_ingestion.source_reference WHERE id=$1)",
	)
	.bind(source.id())
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		exists || count < 4096,
		"source registry capacity reached; operator cleanup required"
	);
	let bytes = i64::try_from(source.bytes())
		.context("prepared source registry exceeds 4 GiB byte budget")?;
	let registered_bytes: i64 = sqlx::query_scalar(
		"SELECT coalesce(sum(bytes),0)::bigint FROM edda_ingestion.source_reference",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		exists || registered_bytes + bytes <= 4 * 1024 * 1024 * 1024,
		"prepared source registry exceeds 4 GiB byte budget"
	);
	let systems = source
		.systems()
		.iter()
		.map(ToString::to_string)
		.collect::<Vec<_>>();
	let field = |name: &str| {
		source.manifest()[name]
			.as_str()
			.with_context(|| format!("prepared source manifest has no {name}"))
	};
	sqlx::query("INSERT INTO edda_ingestion.source_reference(id,provider,manifest_sha256,output_sha256,upstream_sha256,normalizer_revision,manifest,bytes,systems,bodies) VALUES($1,$2,$3,$4,$5,$6,$7,$8,($9::text[])::numeric[],$10) ON CONFLICT DO NOTHING")
        .bind(source.id()).bind(field("source")?).bind(source.manifest_hash()).bind(field("output_sha256")?).bind(field("source_sha256")?).bind(source.normalizer_revision()).bind(source.manifest()).bind(bytes).bind(systems).bind(i64::try_from(source.bodies())?).execute(&mut *tx).await?;
	for scope in source.scopes() {
		sqlx::query("INSERT INTO edda_ingestion.source_scope VALUES($1,($2::text)::numeric,$3,($4::text)::timestamptz,$5) ON CONFLICT DO NOTHING")
            .bind(source.id()).bind(scope.address.to_string()).bind(scope.tier).bind(&scope.observed_at).bind(scope.unknown).execute(&mut *tx).await?;
	}
	sqlx::query("INSERT INTO edda_ingestion.source_access(source_id,directory,state) VALUES($1,$2,'available') ON CONFLICT(source_id) DO UPDATE SET directory=EXCLUDED.directory,state='available',checked_at=clock_timestamp()")
        .bind(source.id()).bind(source.directory().to_str().context("prepared source path is not UTF-8")?).execute(&mut *tx).await?;
	// Waiting requests resolve sources at claim time. This bounded wake-up does
	// not promise that any request's freshness/capability requirement is met.
	sqlx::query("UPDATE edda_ingestion.work SET state='queued',available_at=clock_timestamp(),updated_at=clock_timestamp() WHERE id IN (SELECT id FROM edda_ingestion.work WHERE state='waiting_for_source' AND systems <@ ($1::text[])::numeric[] ORDER BY priority DESC,created_at LIMIT 256)")
        .bind(source.systems().iter().map(ToString::to_string).collect::<Vec<_>>()).execute(&mut *tx).await?;
	// A newly prepared immutable source can satisfy still-active demand after a
	// previous source was fully processed. Re-registering that same source is inert.
	sqlx::query("UPDATE edda_ingestion.work w SET state='queued',fence=fence+1,attempts=0,receipt=NULL,last_error=NULL,available_at=clock_timestamp(),updated_at=clock_timestamp() WHERE w.id IN (SELECT q.id FROM edda_ingestion.work q WHERE q.state='complete' AND q.source_id<>$1 AND q.systems <@ ($2::text[])::numeric[] AND q.retry_deadline>clock_timestamp() AND EXISTS(SELECT 1 FROM edda_ingestion.work_interest i WHERE i.job_id=q.id AND i.expires_at>clock_timestamp()) AND (SELECT count(*) FROM edda_ingestion.attempt a WHERE a.job_id=q.id)<128 ORDER BY q.priority DESC,q.created_at LIMIT 256)")
        .bind(source.id()).bind(source.systems().iter().map(ToString::to_string).collect::<Vec<_>>()).execute(&mut *tx).await?;
	if let Some(guard) = guard {
		crate::validate_acquisition(&mut tx, guard).await?;
	}
	tx.commit().await?;
	Ok(SourceRegistration {
		source_id: source.id().to_owned(),
		state: "available",
		bytes: source.bytes(),
		systems: source.systems().len(),
		bodies: source.bodies(),
		normalizer_revision: source.normalizer_revision(),
	})
}
/// Never remove referenced source bytes here. Mark waiting before an operator
/// removes them; an active lease refuses retirement and must finish or expire.
///
/// # Errors
/// Returns an error if the source is unknown, referenced by an active lease, or the
/// database update fails.
pub async fn mark_source_missing(db: &mut PgConnection, id: &str) -> Result<()> {
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_ingestion.work WHERE source_id=$1 AND state='leased' AND lease_until>clock_timestamp())").bind(id).fetch_one(&mut *tx).await?;
	ensure!(
		!active,
		"source is referenced by an active lease; retirement refused"
	);
	let affected=sqlx::query("UPDATE edda_ingestion.source_access SET state='missing',checked_at=clock_timestamp() WHERE source_id=$1").bind(id).execute(&mut *tx).await?.rows_affected();
	ensure!(affected == 1, "source not registered");
	sqlx::query("UPDATE edda_ingestion.attempt a SET state='expired',finished_at=clock_timestamp(),error_code='source_missing' FROM edda_ingestion.work w WHERE a.job_id=w.id AND a.fence=w.fence AND a.state='running' AND w.source_id=$1 AND w.state='leased' AND w.lease_until<=clock_timestamp()").bind(id).execute(&mut *tx).await?;
	sqlx::query("UPDATE edda_ingestion.work SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'waiting_for_source' END,worker_id=NULL,lease_until=NULL,fence=fence+1,last_error='source_missing',available_at=clock_timestamp(),updated_at=clock_timestamp() WHERE source_id=$1 AND state IN ('queued','retry_wait','leased')").bind(id).execute(&mut *tx).await?;
	edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
	tx.commit().await?;
	Ok(())
}
