//! Coverage snapshots, which the dashboard shows.
use super::{Connection, imports::ImportKey};
use anyhow::Result;
use serde_json::Value;
use sqlx::Connection as _;

/// Where the systems with these names are, and how many people live in the galaxy.
/// Reads only named and populated systems, which have small partial indexes.
pub(crate) async fn landmarks_and_people(
	db: &mut Connection,
	names: &[&str],
) -> Result<(Value, String)> {
	let mut read = db.begin().await?;
	sqlx::query("SET TRANSACTION READ ONLY")
		.execute(&mut *read)
		.await?;
	sqlx::query("SET LOCAL statement_timeout = '10min'")
		.execute(&mut *read)
		.await?;
	let landmarks = sqlx::query_scalar(
		"SELECT coalesce(jsonb_agg(jsonb_build_object('name', wanted.name, 'x', x, 'y', y, 'z', z)
			ORDER BY wanted.name COLLATE \"C\"), '[]')
		FROM unnest($1::text[]) AS wanted(name)
		CROSS JOIN LATERAL (
			SELECT x, y, z FROM galaxy.system s
			WHERE lower(s.name) = lower(wanted.name) AND s.name = wanted.name
			ORDER BY population DESC NULLS LAST, address LIMIT 1
		) AS located",
	)
	.bind(names)
	.fetch_one(&mut *read)
	.await?;
	let people = sqlx::query_scalar(
		"SELECT coalesce(sum(population), 0)::text \
		FROM galaxy.system WHERE population > 0",
	)
	.fetch_one(&mut *read)
	.await?;
	read.commit().await?;
	Ok((landmarks, people))
}

/// The evidence in the newest snapshot of the whole store, if it has any, and when that
/// was made.
pub(crate) async fn previous_evidence(
	db: &mut Connection,
) -> Result<Option<(Option<Value>, String)>> {
	Ok(sqlx::query_as(
		"SELECT data->'evidence', to_char(observed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
		FROM edda_galaxy.coverage_snapshot WHERE kind = 'store' ORDER BY observed_at DESC, id DESC LIMIT 1",
	)
	.fetch_optional(db)
	.await?)
}

/// Keeps others from changing the snapshots of the whole store during a transaction.
pub(super) async fn lock(db: &mut Connection) -> Result<()> {
	sqlx::query("SELECT pg_advisory_xact_lock(3671360042)")
		.execute(db)
		.await?;
	Ok(())
}

/// Stores the snapshot under the time at which the build began to read.
pub(super) async fn save(db: &mut Connection, started_at: &str, data: &Value) -> Result<()> {
	lock(db).await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.coverage_snapshot (kind, observed_at, complete, data)
		VALUES ('store', $1::text::timestamptz, true, $2)",
	)
	.bind(started_at)
	.bind(data)
	.execute(&mut *db)
	.await?;
	prune(db, None).await
}

/// Keeps the three newest snapshots of an import, or of the whole store.
pub(super) async fn prune(db: &mut Connection, import: Option<&ImportKey>) -> Result<()> {
	sqlx::query(
		"DELETE FROM edda_galaxy.coverage_snapshot WHERE id IN (
			SELECT id FROM edda_galaxy.coverage_snapshot
			WHERE kind=$1 AND root IS NOT DISTINCT FROM $2
				AND scope_hash IS NOT DISTINCT FROM $3 AND source IS NOT DISTINCT FROM $4
			ORDER BY observed_at DESC, id DESC OFFSET 3
		)",
	)
	.bind(if import.is_some() { "import" } else { "store" })
	.bind(import.map(|k| &k.root))
	.bind(import.map(|k| &k.scope_hash))
	.bind(import.map(|k| &k.source))
	.execute(db)
	.await?;
	Ok(())
}
