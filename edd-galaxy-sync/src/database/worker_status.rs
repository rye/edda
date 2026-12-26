//! What EDDN workers publish about themselves.
use super::Connection;
use crate::eddn_status::Outcome;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Connection as _, types::Json};

/// The status of one worker.
pub(crate) struct Status<'a> {
	pub(crate) host: &'a str,
	pub(crate) root: &'a str,
	pub(crate) scope_hash: &'a str,
	pub(crate) ack: u64,
	pub(crate) captured: u64,
	pub(crate) listener: Option<&'a Value>,
	pub(crate) started_at: DateTime<Utc>,
	/// JSON null when unknown. `None` leaves the column alone, because the
	/// database may lack it.
	pub(crate) totals: Option<&'a Value>,
}

/// Stores the status and adds `outcomes`, at most `kept` of which stay.
pub(crate) async fn save(
	db: &mut Connection,
	status: &Status<'_>,
	outcomes: &[&Outcome],
	kept: u64,
) -> Result<()> {
	let ack = i64::try_from(status.ack).map_err(unstorable)?;
	let captured = i64::try_from(status.captured).map_err(unstorable)?;
	let mut tx = db.begin().await?;
	// Diagnostic rows: a short wait bound, and no synchronous WAL flush.
	sqlx::raw_sql(
		"SET LOCAL statement_timeout = '2s'; SET LOCAL lock_timeout = '1s'; SET LOCAL synchronous_commit = off",
	)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.eddn_worker_status
			(host, root, scope_hash, ack, captured_through, listener, started_at, outcomes, updated_at)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now())
		ON CONFLICT (host, root) DO UPDATE SET scope_hash = excluded.scope_hash, ack = excluded.ack,
			captured_through = excluded.captured_through, listener = excluded.listener,
			started_at = excluded.started_at, outcomes = excluded.outcomes, updated_at = excluded.updated_at",
	)
	.bind(status.host)
	.bind(status.root)
	.bind(status.scope_hash)
	.bind(ack)
	.bind(captured)
	.bind(status.listener.map(Json))
	.bind(status.started_at)
	.bind(status.totals.map(Json))
	.execute(&mut *tx)
	.await?;
	if !outcomes.is_empty() {
		let mut sequences = Vec::with_capacity(outcomes.len());
		let mut recorded = Vec::with_capacity(outcomes.len());
		let mut gateway = Vec::with_capacity(outcomes.len());
		let mut schemas = Vec::with_capacity(outcomes.len());
		let mut classifications = Vec::with_capacity(outcomes.len());
		let mut systems = Vec::with_capacity(outcomes.len());
		let mut reports = Vec::with_capacity(outcomes.len());
		let mut excerpts = Vec::with_capacity(outcomes.len());
		for outcome in outcomes {
			sequences.push(i64::try_from(outcome.sequence).map_err(unstorable)?);
			recorded.push(outcome.recorded_at);
			gateway.push(outcome.observed.gateway_at);
			schemas.push(outcome.observed.schema.as_deref());
			classifications.push(outcome.classification.as_str());
			systems.push(outcome.observed.system.as_deref());
			reports.push(Json(&outcome.report));
			excerpts.push(Json(&outcome.observed.excerpt));
		}
		sqlx::query(
			"INSERT INTO edda_galaxy.eddn_recent_outcome
				(host, root, sequence, recorded_at, gateway_at, schema_ref, classification, system_name, report, excerpt)
			SELECT $1, $2, * FROM unnest($3::bigint[], $4::timestamptz[], $5::timestamptz[], $6::text[],
				$7::text[], $8::text[], $9::jsonb[], $10::jsonb[])
			ON CONFLICT (host, root, sequence) DO UPDATE SET recorded_at = excluded.recorded_at,
				gateway_at = excluded.gateway_at, schema_ref = excluded.schema_ref,
				classification = excluded.classification, system_name = excluded.system_name,
				report = excluded.report, excerpt = excluded.excerpt",
		)
		.bind(status.host)
		.bind(status.root)
		.bind(sequences)
		.bind(recorded)
		.bind(gateway)
		.bind(schemas)
		.bind(classifications)
		.bind(systems)
		.bind(reports)
		.bind(excerpts)
		.execute(&mut *tx)
		.await?;
	}
	// Sequences are contiguous, so this keeps at most `kept` rows per
	// worker. Rows above the ACK are left over from before a replay.
	sqlx::query(
		"DELETE FROM edda_galaxy.eddn_recent_outcome
		WHERE host = $1 AND root = $2 AND (sequence <= $3 - $4 OR sequence > $3)",
	)
	.bind(status.host)
	.bind(status.root)
	.bind(ack)
	.bind(i64::try_from(kept).unwrap_or(i64::MAX))
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

fn unstorable(error: std::num::TryFromIntError) -> sqlx::Error {
	sqlx::Error::Encode(Box::new(error))
}

pub(crate) async fn exists(db: &mut Connection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.eddn_worker_status') IS NOT NULL")
			.fetch_one(db)
			.await?,
	)
}

/// How many messages the running worker that is furthest behind still has to merge.
/// None when no worker reports.
pub(crate) async fn messages_behind(db: &mut Connection) -> Result<Option<i64>> {
	Ok(sqlx::query_scalar(
		"SELECT max(captured_through - ack) FROM edda_galaxy.eddn_worker_status
		WHERE updated_at > now() - interval '1 minute'",
	)
	.fetch_one(db)
	.await?)
}
