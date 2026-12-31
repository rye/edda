//! What an import publishes while it runs.
use super::{Connection, Fence, coverage, short_timeout};
use crate::coverage::Continuation;
use anyhow::Result;
use serde_json::Value;
use sqlx::{Connection as _, types::Json};

/// One traversal of a source.
pub(crate) struct ImportKey {
	pub(crate) root: String,
	pub(crate) scope_hash: String,
	pub(crate) source: String,
}

impl ImportKey {
	async fn lock(&self, db: &mut Connection) -> Result<()> {
		sqlx::query(
			"SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array($1::text,\
			$2::text,$3::text)::text, 42))",
		)
		.bind(&self.root)
		.bind(&self.scope_hash)
		.bind(&self.source)
		.execute(db)
		.await?;
		Ok(())
	}
}

/// The coverage of an import up to `ordinal`.
pub(crate) struct Saved {
	pub(crate) ordinal: i64,
	pub(crate) data: Value,
	pub(crate) categories: Continuation,
	/// In UTC, as RFC 3339.
	pub(crate) published_at: String,
}

/// The newest coverage at or before `ordinal`. A prior traversal of the source can
/// have a checkpoint ahead of this one (e.g. archive replay or recovery from a local
/// backup).
pub(crate) async fn resume(
	db: &mut Connection,
	key: &ImportKey,
	ordinal: i64,
) -> Result<Option<Saved>> {
	let mut tx = db.begin().await?;
	short_timeout(&mut tx).await?;
	let saved: Option<(i64, Value, Json<Continuation>, String)> = sqlx::query_as(
		"SELECT s.ordinal, s.data, c.data, to_char(s.observed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
		FROM edda_galaxy.coverage_snapshot s
		JOIN edda_galaxy.coverage_import_categories c ON c.snapshot_id=s.id
		WHERE s.kind='import' AND s.root=$1 AND s.scope_hash=$2 AND s.source=$3 AND s.ordinal <= $4
		ORDER BY s.observed_at DESC, s.id DESC LIMIT 1",
	)
	.bind(&key.root)
	.bind(&key.scope_hash)
	.bind(&key.source)
	.bind(ordinal)
	.fetch_optional(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(
		saved.map(|(ordinal, data, categories, published_at)| Saved {
			ordinal,
			data,
			categories: categories.0,
			published_at,
		}),
	)
}

pub(crate) struct Sample {
	pub(crate) ordinal: i64,
	pub(crate) selected: i64,
	pub(crate) outside: i64,
	pub(crate) deferred: i64,
	pub(crate) complete: bool,
	pub(crate) skipped_future_patches: i64,
	pub(crate) source_position: Option<i64>,
	pub(crate) source_total: Option<i64>,
	pub(crate) root_free: Option<i64>,
	pub(crate) root_total: Option<i64>,
	pub(crate) volume_free: Option<i64>,
	pub(crate) volume_total: Option<i64>,
	pub(crate) database_bytes: Option<i64>,
}

/// Stores a sample, unless there is one from the last minute and it isn't `forced`.
pub(crate) async fn save_progress(
	db: &mut Connection,
	fence: Option<&Fence>,
	key: &ImportKey,
	sample: &Sample,
	forced: bool,
) -> Result<()> {
	let mut tx = db.begin().await?;
	short_timeout(&mut tx).await?;
	if let Some(fence) = fence {
		fence.check(&mut tx).await?;
	}
	key.lock(&mut tx).await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.import_progress (
			root, scope_hash, source, observed_at, ordinal, selected, outside, deferred,
			complete, skipped_future_patches, source_position, source_total, root_free_bytes,
			root_total_bytes, database_volume_free_bytes, database_volume_total_bytes, database_bytes
		)
		SELECT $1,$2,$3,clock_timestamp(),$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16
		WHERE $17 OR NOT EXISTS (
			SELECT FROM edda_galaxy.import_progress
			WHERE root=$1 AND scope_hash=$2 AND source=$3 AND observed_at > now() - interval '60 seconds'
		)
		ON CONFLICT DO NOTHING",
	)
	.bind(&key.root)
	.bind(&key.scope_hash)
	.bind(&key.source)
	.bind(sample.ordinal)
	.bind(sample.selected)
	.bind(sample.outside)
	.bind(sample.deferred)
	.bind(sample.complete)
	.bind(sample.skipped_future_patches)
	.bind(sample.source_position)
	.bind(sample.source_total)
	.bind(sample.root_free)
	.bind(sample.root_total)
	.bind(sample.volume_free)
	.bind(sample.volume_total)
	.bind(sample.database_bytes)
	.bind(forced)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

/// Stores the coverage up to an ordinal, with what a later run needs to go on.
pub(crate) async fn save_coverage(
	db: &mut Connection,
	fence: Option<&Fence>,
	key: &ImportKey,
	(ordinal, complete): (i64, bool),
	data: &Value,
	categories: &Continuation,
) -> Result<()> {
	let mut tx = db.begin().await?;
	short_timeout(&mut tx).await?;
	if let Some(fence) = fence {
		fence.check(&mut tx).await?;
	}
	key.lock(&mut tx).await?;
	let id: i64 = sqlx::query_scalar(
		"INSERT INTO edda_galaxy.coverage_snapshot
			(kind,root,scope_hash,source,ordinal,observed_at,complete,data)
		VALUES ('import',$1,$2,$3,$4,clock_timestamp(),$5,$6)
		RETURNING id",
	)
	.bind(&key.root)
	.bind(&key.scope_hash)
	.bind(&key.source)
	.bind(ordinal)
	.bind(complete)
	.bind(data)
	.fetch_one(&mut *tx)
	.await?;
	sqlx::query("INSERT INTO edda_galaxy.coverage_import_categories VALUES ($1,$2)")
		.bind(id)
		.bind(Json(categories))
		.execute(&mut *tx)
		.await?;
	coverage::prune(&mut tx, Some(key)).await?;
	tx.commit().await?;
	Ok(())
}
