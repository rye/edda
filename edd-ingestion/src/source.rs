use crate::lock;
use anyhow::{Context, Result, ensure};
use edd_prepared_source::PreparedSource;
use serde::Serialize;
use sqlx::{Connection, PgConnection};

/// A source that jobs can now use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceRegistration {
	/// Its identity. See [`PreparedSource::id`].
	pub source_id: String,
	/// `available`, the only state that a registration ends in.
	pub state: &'static str,
	/// The size of its `systems.jsonl` in bytes.
	pub bytes: u64,
	/// How many systems it has.
	pub systems: usize,
	/// How many bodies it has.
	pub bodies: u64,
	/// The revision of the normalizer that wrote it.
	pub normalizer_revision: i32,
}

/// Makes a prepared source known, so that jobs can use it.
///
/// Only its path and description are stored. The files stay where they are, and have to stay
/// there until no job needs them. A worker reads them through this path, so it has to run on
/// a machine that has them.
///
/// Jobs that waited for a source are looked at again if the new one has all their systems.
/// Jobs that another source had completed start over, if the new one has all their systems,
/// an [interest](crate::enqueue_interest) still wants them, and their time is not over. A
/// call does that for up to 256 jobs of each kind. Registering the same source again is
/// allowed. It makes the source available again, also from another directory.
///
/// # Errors
///
/// Returns an error if the quarantine of the source is not valid, there are already 4,096
/// sources, this one would bring them over 4 GiB together, the admission of a restricted login
/// is refused, or the database fails. See
/// [the limits](crate#limits-that-count-finished-work) for how to make room.
pub async fn register_prepared_source(
	db: &mut PgConnection,
	source: &PreparedSource,
) -> Result<SourceRegistration> {
	register_source(db, source, None).await
}
/// Registers a source that was written under a reservation.
///
/// It does the same as [`register_prepared_source`], and checks the reservation before it
/// commits. It doesn't release it. Call [`finish_acquisition`](crate::finish_acquisition)
/// afterwards.
///
/// # Errors
///
/// Returns an error for the same reasons, if the source isn't in
/// [`AcquisitionReservation::source_target`](crate::AcquisitionReservation::source_target),
/// or if the reservation is not valid. See
/// [`validate_acquisition`](crate::validate_acquisition).
pub async fn register_prepared_source_guarded(
	db: &mut PgConnection,
	source: &PreparedSource,
	guard: &crate::AcquisitionReservation,
) -> Result<SourceRegistration> {
	register_source(db, source, Some(guard)).await
}
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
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
	sqlx::query(
		"INSERT INTO edda_ingestion.source_reference(id,provider,manifest_sha256,\
		output_sha256,upstream_sha256,normalizer_revision,manifest,bytes,systems,bodies) \
		VALUES($1,$2,$3,$4,$5,$6,$7,$8,($9::text[])::numeric[],$10) \
		ON CONFLICT DO NOTHING",
	)
	.bind(source.id())
	.bind(field("source")?)
	.bind(source.manifest_hash())
	.bind(field("output_sha256")?)
	.bind(field("source_sha256")?)
	.bind(source.normalizer_revision())
	.bind(source.manifest())
	.bind(bytes)
	.bind(systems)
	.bind(i64::try_from(source.bodies())?)
	.execute(&mut *tx)
	.await?;
	for scope in source.scopes() {
		sqlx::query(
			"INSERT INTO edda_ingestion.source_scope \
			VALUES($1,($2::text)::numeric,$3,($4::text)::timestamptz,$5) \
			ON CONFLICT DO NOTHING",
		)
		.bind(source.id())
		.bind(scope.address.to_string())
		.bind(scope.tier)
		.bind(&scope.observed_at)
		.bind(scope.unknown)
		.execute(&mut *tx)
		.await?;
	}
	sqlx::query(
		"INSERT INTO edda_ingestion.source_access(source_id,directory,state) \
		VALUES($1,$2,'available') ON CONFLICT(source_id) DO UPDATE \
		SET directory=EXCLUDED.directory,state='available',checked_at=clock_timestamp()",
	)
	.bind(source.id())
	.bind(
		source
			.directory()
			.to_str()
			.context("prepared source path is not UTF-8")?,
	)
	.execute(&mut *tx)
	.await?;
	// Waiting requests resolve sources at claim time. This bounded wake-up does
	// not promise that any request's freshness/capability requirement is met.
	sqlx::query(
		"UPDATE edda_ingestion.work \
		SET state='queued',available_at=clock_timestamp(),updated_at=clock_timestamp() \
		WHERE id IN (SELECT id FROM edda_ingestion.work WHERE state='waiting_for_source' \
		AND systems <@ ($1::text[])::numeric[] ORDER BY priority DESC,created_at LIMIT \
		256)",
	)
	.bind(
		source
			.systems()
			.iter()
			.map(ToString::to_string)
			.collect::<Vec<_>>(),
	)
	.execute(&mut *tx)
	.await?;
	// A newly prepared immutable source can satisfy still-active demand after a
	// previous source was fully processed. Re-registering that same source is inert.
	sqlx::query(
		"UPDATE edda_ingestion.work w \
		SET state='queued',fence=fence+1,attempts=0,receipt=NULL,last_error=NULL,\
		available_at=clock_timestamp(),updated_at=clock_timestamp() \
		WHERE w.id IN (SELECT q.id FROM edda_ingestion.work q WHERE q.state='complete' \
		AND q.source_id<>$1 AND q.systems <@ ($2::text[])::numeric[] AND \
		q.retry_deadline>clock_timestamp() AND EXISTS(SELECT 1 FROM \
		edda_ingestion.work_interest i WHERE i.job_id=q.id AND \
		i.expires_at>clock_timestamp()) AND (SELECT count(*) FROM edda_ingestion.attempt \
		a WHERE a.job_id=q.id)<128 ORDER BY q.priority DESC,q.created_at LIMIT 256)",
	)
	.bind(source.id())
	.bind(
		source
			.systems()
			.iter()
			.map(ToString::to_string)
			.collect::<Vec<_>>(),
	)
	.execute(&mut *tx)
	.await?;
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
/// Tells the queue that the files of a source are gone, or will be.
///
/// Call it before you delete the files. It doesn't touch them itself. Jobs that had this
/// source and are not finished wait for another one, or fail if they have no attempts left.
/// What was merged from the source stays in the catalog. The source still counts toward the
/// limits of [`register_prepared_source`].
///
/// # Errors
///
/// Returns an error if the source is not registered, a worker has a job with it right now, or
/// the database fails.
pub async fn mark_source_missing(db: &mut PgConnection, id: &str) -> Result<()> {
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let active: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_ingestion.work WHERE source_id=$1 AND \
		state='leased' AND lease_until>clock_timestamp())",
	)
	.bind(id)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		!active,
		"source is referenced by an active lease; retirement refused"
	);
	let affected = sqlx::query(
		"UPDATE edda_ingestion.source_access \
		SET state='missing',checked_at=clock_timestamp() \
		WHERE source_id=$1",
	)
	.bind(id)
	.execute(&mut *tx)
	.await?
	.rows_affected();
	ensure!(affected == 1, "source not registered");
	sqlx::query(
		"UPDATE edda_ingestion.attempt a \
		SET state='expired',finished_at=clock_timestamp(),error_code='source_missing' \
		FROM edda_ingestion.work w WHERE a.job_id=w.id \
		AND a.fence=w.fence AND a.state='running' \
		AND w.source_id=$1 AND w.state='leased' \
		AND w.lease_until<=clock_timestamp()",
	)
	.bind(id)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"UPDATE edda_ingestion.work \
		SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE \
		'waiting_for_source' END,worker_id=NULL,lease_until=NULL,fence=fence+1,\
		last_error='source_missing',available_at=clock_timestamp(),\
		updated_at=clock_timestamp() WHERE source_id=$1 \
		AND state IN ('queued','retry_wait','leased')",
	)
	.bind(id)
	.execute(&mut *tx)
	.await?;
	edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
	tx.commit().await?;
	Ok(())
}
