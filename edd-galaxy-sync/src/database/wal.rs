use super::Connection;
use anyhow::{Result, ensure};
use edd_galaxy::write_timing::{Phase, record};
use sqlx::Connection as _;
use std::time::Instant;

/// Evidence that one synchronous commit flushed WAL through `lsn`, a position
/// after every commit issued earlier on the same connection. Only
/// [`flush_wal`] constructs it, so an ACK cannot be published without it.
#[must_use]
pub(crate) struct WalFlushed {
	lsn: String,
}

impl WalFlushed {
	pub(crate) fn lsn(&self) -> &str {
		&self.lsn
	}

	#[cfg(test)]
	pub(crate) fn nothing() -> Self {
		Self { lsn: "0/0".into() }
	}
}

/// Commit one transaction with `synchronous_commit = on`. PostgreSQL commits
/// a transaction that wrote no WAL asynchronously regardless of the setting,
/// so the transaction emits one transactional logical message: its commit
/// record then waits until WAL is flushed through it, which covers every
/// earlier asynchronous commit on the server.
pub(crate) async fn flush_wal(db: &mut Connection) -> Result<WalFlushed> {
	let start = Instant::now();
	let result = async {
		let mut tx = db.begin().await?;
		let (setting, lsn): (String, String) = sqlx::query_as(
			"SELECT pg_catalog.set_config('synchronous_commit', 'on', true), \
			 pg_catalog.pg_logical_emit_message(true, 'edd-galaxy-sync', 'ack')::text",
		)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			setting == "on",
			"WAL flush requires synchronous_commit = on"
		);
		tx.commit().await?;
		Ok(WalFlushed { lsn })
	}
	.await;
	record(Phase::Commit, start, &result, |_| 0);
	result
}
