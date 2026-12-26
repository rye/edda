//! How long writes took, by minute.
use super::{Connection, Fence, short_timeout};
use anyhow::Result;
use serde::Serialize;
use sqlx::{Connection as _, types::Json};

/// One minute of one process.
pub(crate) struct Window<'a, P> {
	/// In seconds since 1970.
	pub(crate) start: i64,
	pub(crate) process: &'a str,
	pub(crate) root: &'a str,
	pub(crate) source_kind: &'a str,
	pub(crate) phases: Vec<P>,
}

/// Replaces the window if it is stored, and deletes some that are over a week old.
pub(crate) async fn save<P: Serialize + Sync>(
	db: &mut Connection,
	fence: Option<&Fence>,
	window: &Window<'_, P>,
) -> Result<()> {
	let mut tx = db.begin().await?;
	short_timeout(&mut tx).await?;
	if let Some(fence) = fence {
		fence.check(&mut tx).await?;
	}
	sqlx::query(include_str!("write_timing.sql"))
		.bind(window.start)
		.bind(window.process)
		.bind(window.root)
		.bind(window.source_kind)
		.bind(Json(&window.phases))
		.execute(&mut *tx)
		.await?;
	sqlx::query(
		"DELETE FROM edda_galaxy.write_timing WHERE ctid IN (
			SELECT ctid FROM edda_galaxy.write_timing
			WHERE window_end < now() - interval '7 days'
			ORDER BY window_end LIMIT 500 FOR UPDATE SKIP LOCKED
		)",
	)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}
