//! What scheduled maintenance shows about itself. Only the holder of the lease writes.
use super::{Connection, Fence};
use crate::download::Artifact;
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
	sqlx::query("UPDATE edda_galaxy.maintenance_status SET phase = $1, next_poll = $2, last_error = $3, chain_state = $4 WHERE singleton")
		.bind(if error.is_none() { "idle" } else { "error" })
		.bind(next_poll)
		.bind(error)
		.bind(chain)
		.execute(&mut *tx).await?;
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
) -> Result<()> {
	let mut tx = db.begin().await?;
	fence.check(&mut tx).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_status SET phase = $1, tier = $2, etag = $3,
			last_modified = $4, bytes = $5, ordinal = $6 WHERE singleton",
	)
	.bind(phase)
	.bind(&artifact.kind)
	.bind(&artifact.etag)
	.bind(artifact.coverage_end)
	.bind(i64::try_from(artifact.bytes)?)
	.bind(ordinal)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}
