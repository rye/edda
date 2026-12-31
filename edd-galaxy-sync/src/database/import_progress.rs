//! Bounded thinning of finished import progress samples.
//!
//! Sources are classified exactly like the dashboard imports feed. Only
//! `complete` and `superseded` sources are thinned; `active` and `stopped`
//! sources keep every sample. A thinned source keeps its first and last
//! samples plus the newest sample in each of `samples` equal time buckets
//! between them. The buckets depend only on the first and last samples, which
//! are always kept, so a second run deletes nothing.
use super::Connection;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Connection as _;

pub(crate) const DEFAULT_SAMPLES: i32 = 120;
pub(crate) const DEFAULT_LIMIT: i64 = 100_000;
const CLASSIFY: &str = include_str!("import_progress.sql");
const VICTIMS: &str = "WITH ranked AS (
	SELECT observed_at, row_number() OVER (
		PARTITION BY width_bucket(extract(epoch FROM observed_at),
			extract(epoch FROM $4::timestamptz), extract(epoch FROM $5::timestamptz), $6::integer)
		ORDER BY observed_at DESC
	) AS rank
	FROM edda_galaxy.import_progress
	WHERE root = $1 AND scope_hash = $2 AND source = $3
), victim AS (
	SELECT observed_at FROM ranked
	WHERE rank > 1 AND observed_at <> $4 AND observed_at <> $5
	ORDER BY observed_at
	LIMIT $7
)";

#[derive(Serialize)]
struct Report {
	root: String,
	scope_hash: String,
	source: String,
	classification: String,
	samples: i64,
	first_observed_at: DateTime<Utc>,
	last_observed_at: DateTime<Utc>,
	/// Samples this run deletes (or would delete in a dry run).
	delete: i64,
	#[serde(skip_serializing_if = "Option::is_none")]
	skipped: Option<&'static str>,
}

type Row = (
	String,
	String,
	String,
	String,
	DateTime<Utc>,
	DateTime<Utc>,
	i64,
);

async fn transaction_timeout(tx: &mut Connection) -> Result<()> {
	sqlx::query("SET LOCAL statement_timeout = '30s'")
		.execute(tx)
		.await?;
	Ok(())
}

async fn classify(db: &mut Connection) -> Result<Vec<Row>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	transaction_timeout(&mut tx).await?;
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.import_progress') IS NOT NULL")
			.fetch_one(&mut *tx)
			.await?;
	ensure!(
		exists,
		"the table edda_galaxy.import_progress is missing; run `eddington galaxy migrate`"
	);
	let status: Option<String> = if sqlx::query_scalar::<_, bool>(
		"SELECT to_regclass('edda_galaxy.maintenance_status') IS NOT NULL",
	)
	.fetch_one(&mut *tx)
	.await?
	{
		sqlx::query_scalar(
			"SELECT (to_jsonb(s) - 'singleton')::text
			FROM edda_galaxy.maintenance_status s WHERE singleton",
		)
		.fetch_optional(&mut *tx)
		.await?
	} else {
		None
	};
	let rows = sqlx::query_as(CLASSIFY)
		.bind(status)
		.fetch_all(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(rows)
}

/// Thin finished sources. A dry run (`apply == false`) changes nothing.
///
/// # Errors
/// Returns an error if the arguments are out of range or a query fails.
pub(crate) async fn prune(
	db: &mut Connection,
	samples: i32,
	limit: i64,
	apply: bool,
) -> Result<Value> {
	ensure!((1..=10_000).contains(&samples), "samples must be 1..10000");
	ensure!(
		(1..=1_000_000).contains(&limit),
		"--limit must be from 1 to 1000000"
	);
	let mut remaining = limit;
	let mut sources = Vec::new();
	for (root, scope_hash, source, classification, first, last, count) in classify(db).await? {
		let mut entry = Report {
			root,
			scope_hash,
			source,
			classification,
			samples: count,
			first_observed_at: first,
			last_observed_at: last,
			delete: 0,
			skipped: None,
		};
		if !matches!(entry.classification.as_str(), "complete" | "superseded") || first >= last {
			sources.push(entry);
			continue;
		}
		let key = (
			entry.root.clone(),
			entry.scope_hash.clone(),
			entry.source.clone(),
		);
		let bind = |sql: String| {
			sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql))
				.bind(&key.0)
				.bind(&key.1)
				.bind(&key.2)
				.bind(first)
				.bind(last)
				.bind(samples)
		};
		if !apply {
			entry.delete = bind(format!("{VICTIMS} SELECT count(*) FROM victim"))
				.bind(i64::MAX)
				.fetch_one(&mut *db)
				.await?;
		} else if remaining > 0 {
			let mut tx = db.begin().await?;
			transaction_timeout(&mut tx).await?;
			// The reporter takes the same lock before it inserts a sample.
			sqlx::query(
				"SELECT pg_advisory_xact_lock(hashtextextended(
					jsonb_build_array($1::text,$2::text,$3::text)::text, 42))",
			)
			.bind(&key.0)
			.bind(&key.1)
			.bind(&key.2)
			.execute(&mut *tx)
			.await?;
			let newest: Option<DateTime<Utc>> = sqlx::query_scalar(
				"SELECT max(observed_at) FROM edda_galaxy.import_progress
				WHERE root = $1 AND scope_hash = $2 AND source = $3",
			)
			.bind(&key.0)
			.bind(&key.1)
			.bind(&key.2)
			.fetch_one(&mut *tx)
			.await?;
			if newest == Some(last) {
				entry.delete = bind(format!(
					"{VICTIMS}, deleted AS (
						DELETE FROM edda_galaxy.import_progress d USING victim v
						WHERE d.root = $1 AND d.scope_hash = $2 AND d.source = $3
							AND d.observed_at = v.observed_at
						RETURNING 1
					) SELECT count(*) FROM deleted"
				))
				.bind(remaining)
				.fetch_one(&mut *tx)
				.await
				.context("delete thinned import progress samples")?;
				remaining -= entry.delete;
			} else {
				// A newer sample means the import resumed since classification.
				entry.skipped = Some("changed");
			}
			tx.commit().await?;
		} else {
			entry.skipped = Some("limit");
		}
		sources.push(entry);
	}
	let deleted: i64 = sources.iter().map(|source| source.delete).sum();
	Ok(json!({
		"applied": apply,
		"samples": samples,
		"limit": limit,
		"deleted": if apply { deleted } else { 0 },
		"eligible": if apply { Value::Null } else { json!(deleted) },
		"sources": sources,
	}))
}

#[cfg(test)]
mod tests {
	fn block<'a>(sql: &'a str, name: &str) -> Vec<&'a str> {
		let begin = format!("-- {name}:begin");
		let end = format!("-- {name}:end");
		sql.lines()
			.map(str::trim)
			.skip_while(|line| *line != begin)
			.skip(1)
			.take_while(|line| *line != end)
			.collect()
	}

	#[test]
	fn import_progress_prune_classifies_like_the_dashboard_feed() {
		let feed = include_str!("../../../edd-ingest-api/src/dashboard/galaxy/progress.sql");
		for name in ["import-classification", "import-classification-case"] {
			let shared = block(super::CLASSIFY, name);
			assert!(shared.len() > 3, "{name} block is missing");
			assert_eq!(shared, block(feed, name), "{name} differs from the feed");
		}
	}
}
