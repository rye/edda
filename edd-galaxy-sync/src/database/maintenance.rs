//! What scheduled maintenance shows about itself. Only the holder of the lease writes.
use super::{Connection, Fence};
use crate::{artifact_kind::ArtifactKind, download::Artifact, maintenance::Outcome};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::Connection as _;

/// A cycle begins under this lease.
pub(crate) async fn begin(db: &mut Connection, fence: &Fence, chain: &Value) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.maintenance_status (phase, lease_holder, chain_state)
		VALUES ('polling', $1, $2)
		ON CONFLICT (singleton) DO UPDATE SET phase = EXCLUDED.phase, lease_holder = EXCLUDED.lease_holder,
			chain_state = EXCLUDED.chain_state, next_poll = NULL",
	)
	.bind(fence.holder())
	.bind(chain)
	.execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(())
}

/// The cycle ended, with an error if there was one.
pub(crate) async fn finish(
	db: &mut Connection,
	fence: &Fence,
	error: Option<&str>,
	chain: &Value,
	next_poll: Option<DateTime<Utc>>,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_status \
		SET phase = $1, next_poll = $2, last_error = $3, chain_state = $4 \
		WHERE singleton",
	)
	.bind(if error.is_none() { "idle" } else { "error" })
	.bind(next_poll)
	.bind(error)
	.bind(chain)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

pub(crate) async fn record_failure(
	db: &mut Connection,
	fence: &Fence,
	error: &anyhow::Error,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_status SET phase = 'error', next_poll = NULL, last_error = $2
		WHERE singleton AND lease_holder = $1",
	)
	.bind(fence.holder())
	.bind(format!("{error:#}"))
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// What happens with an artifact, and how far that is.
pub(crate) async fn set_artifact(
	db: &mut Connection,
	fence: &Fence,
	phase: &str,
	artifact: &Artifact,
	ordinal: Option<i64>,
	dumps: Option<&Value>,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_status SET phase = $1, tier = $2, etag = $3,
			last_modified = $4, bytes = $5, ordinal = $6, chain_state = CASE
				WHEN jsonb_typeof(chain_state) <> 'object' THEN chain_state
				WHEN $7 IS NULL THEN chain_state - 'bytes_received'
				ELSE jsonb_set(chain_state - 'bytes_received', '{dumps}', $7) END
		WHERE singleton",
	)
	.bind(phase)
	.bind(artifact.kind.as_str())
	.bind(&artifact.etag)
	.bind(artifact.coverage_end)
	.bind(i64::try_from(artifact.bytes)?)
	.bind(ordinal)
	.bind(dumps)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// How much of a download is on disk. It is in the JSON, which every schema has. A write
/// that comes late says nothing about what happens by then.
pub(crate) async fn set_received(
	db: &mut Connection,
	fence: &Fence,
	artifact: &Artifact,
	received: u64,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_status
		SET chain_state = jsonb_set(chain_state, '{bytes_received}', to_jsonb($3::bigint))
		WHERE singleton AND phase = 'downloading' AND tier = $1 AND etag = $2
			AND jsonb_typeof(chain_state) = 'object'",
	)
	.bind(artifact.kind.as_str())
	.bind(&artifact.etag)
	.bind(i64::try_from(received)?)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// PostgreSQL ends a statement before its client gives up, so an abandoned claim cannot
/// take a request after the next poll.
pub(crate) async fn connect_for_requests(url: Option<&str>) -> Result<Connection> {
	let mut db = super::connect(url).await?;
	sqlx::query("SELECT pg_catalog.set_config('statement_timeout', '2s', false)")
		.execute(&mut db)
		.await?;
	Ok(db)
}

/// The request table is an optional operator installation. A worker that does not own it
/// needs both privileges, since it reads the rows that it changes.
pub(crate) async fn accepts_requests(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT coalesce(has_table_privilege(request, 'SELECT')
			AND has_table_privilege(request, 'UPDATE'), false)
		FROM (SELECT to_regclass('edda_galaxy.spansh_request') AS request) AS relation",
	)
	.fetch_one(db)
	.await?)
}

/// How often a request may be started again after its worker stopped, so that an import
/// that ends the worker each time does not do so forever.
const ATTEMPTS: i16 = 3;

/// Whether migration 0094 has been applied. Without it the table has no month, and a
/// request that waited too long ends.
async fn keeps_queue(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT EXISTS (SELECT FROM pg_attribute WHERE attname = 'attempts' AND NOT attisdropped
			AND attrelid = 'edda_galaxy.spansh_request'::regclass)",
	)
	.fetch_one(db)
	.await?)
}

/// For a new holder of the lease, before it does anything that can take long.
pub(crate) async fn interrupt_requests(db: &mut Connection, fence: &Fence) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	let keeps_queue = keeps_queue(&mut tx).await?;
	if keeps_queue {
		end_expired(&mut tx).await?;
	}
	interrupt_running(&mut tx, keeps_queue).await?;
	tx.commit().await?;
	Ok(())
}

/// A worker from before the queue let a request end after 15 minutes. What ended that way
/// since the migration must not run now. The status row still is the one of that worker.
async fn end_expired(db: &mut Connection) -> Result<()> {
	sqlx::query(
		"UPDATE edda_galaxy.spansh_request SET requested_at = started_at
		WHERE requested_at <= clock_timestamp() - interval '15 minutes'
			AND (started_at IS NULL OR requested_at > started_at)
			AND EXISTS (SELECT FROM edda_galaxy.maintenance_status
				WHERE chain_state->'queues_requests' IS DISTINCT FROM 'true')",
	)
	.execute(db)
	.await?;
	Ok(())
}

/// The request keeps its place in the queue, and the import continues where it stopped.
async fn interrupt_running(db: &mut Connection, keeps_queue: bool) -> Result<()> {
	if keeps_queue {
		sqlx::query(
			"UPDATE edda_galaxy.spansh_request SET reason = NULL,
				started_at = CASE WHEN attempts >= $1 THEN started_at END,
				outcome = CASE WHEN attempts >= $1 THEN 'interrupted' END,
				finished_at = CASE WHEN attempts >= $1 THEN clock_timestamp() END
			WHERE outcome = 'running'",
		)
		.bind(ATTEMPTS)
		.execute(db)
		.await?;
	} else {
		sqlx::query(
			"UPDATE edda_galaxy.spansh_request SET outcome='interrupted' \
			WHERE outcome='running'",
		)
		.execute(db)
		.await?;
	}
	Ok(())
}

/// Only called while the lease owner is idle. A previous running entry means
/// the process lost its lease or stopped before recording an outcome.
pub(crate) async fn take_request(
	db: &mut Connection,
	fence: &Fence,
) -> Result<Option<ArtifactKind>> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	let keeps_queue = keeps_queue(&mut tx).await?;
	interrupt_running(&mut tx, keeps_queue).await?;
	let take = if keeps_queue {
		// Only an interruption leaves a request without a start and with attempts.
		"UPDATE edda_galaxy.spansh_request SET started_at = clock_timestamp(), outcome = 'running',
			finished_at = NULL, reason = NULL,
			attempts = CASE WHEN started_at IS NULL THEN attempts + 1 ELSE 1 END
		WHERE tier = (SELECT tier FROM edda_galaxy.spansh_request
			WHERE requested_at IS NOT NULL AND (started_at IS NULL OR requested_at > started_at)
			ORDER BY requested_at, tier LIMIT 1 FOR UPDATE SKIP LOCKED)
		RETURNING tier"
	} else {
		"UPDATE edda_galaxy.spansh_request SET started_at=clock_timestamp(), outcome='running'
		WHERE tier = (SELECT tier FROM edda_galaxy.spansh_request
			WHERE requested_at > clock_timestamp() - interval '15 minutes'
			AND (started_at IS NULL OR requested_at > started_at)
			ORDER BY requested_at, tier LIMIT 1 FOR UPDATE SKIP LOCKED)
		RETURNING tier"
	};
	let tier: Option<String> = sqlx::query_scalar(take).fetch_optional(&mut *tx).await?;
	tx.commit().await?;
	tier.as_deref().map(str::parse).transpose()
}

pub(crate) async fn finish_request(
	db: &mut Connection,
	fence: &Fence,
	tier: ArtifactKind,
	outcome: Outcome,
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	let keeps_queue = keeps_queue(&mut tx).await?;
	if outcome == Outcome::Interrupted {
		interrupt_running(&mut tx, keeps_queue).await?;
	} else if keeps_queue {
		sqlx::query(
			"UPDATE edda_galaxy.spansh_request SET outcome = $2, reason = $3,
				finished_at = clock_timestamp() WHERE tier = $1 AND outcome = 'running'",
		)
		.bind(tier.as_str())
		.bind(outcome.name())
		.bind(outcome.reason())
		.execute(&mut *tx)
		.await?;
	} else {
		sqlx::query(
			"UPDATE edda_galaxy.spansh_request SET outcome=$2 \
			WHERE tier=$1 AND outcome='running'",
		)
		.bind(tier.as_str())
		.bind(outcome.name())
		.execute(&mut *tx)
		.await?;
	}
	tx.commit().await?;
	Ok(())
}
