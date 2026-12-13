//! Opt-in V1 storage. No migrations, network or server activation on a read.
use anyhow::{Context, Result, ensure};
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use edda_galaxy_contract::*;
use serde_json::{Map, Value, json};
use sqlx::{Connection, PgConnection, Postgres, Row, Transaction};
use std::collections::{BTreeMap, BTreeSet};
mod access;
mod allocation_ledger;
pub use allocation_ledger::load_market_ledger;
mod adapter;
pub use access::{audit_import_writer, grant_import_writer, grant_query_reader};
mod codec;
pub mod import_protocol;
mod market_adapters;
pub mod source_outcomes;
pub use market_adapters::{companion_market, eddn_market};
pub mod markets;
mod merge;
mod migration;
mod pending;
pub use migration::{
	SNAPSHOT_TIERED_SCHEMA_VERSION, TIERED_SCHEMA_VERSION, audit_tiered, audit_tiered_snapshot_tx,
	migrate_tiered, migrate_tiered_through,
};
mod read;
mod storage;
pub use adapter::{
	SPANSH_TRANSFORMATION, spansh_directory, spansh_directory_with_raw_digest, spansh_record,
	spansh_record_with_raw_digest, spansh_system_key,
};
pub use merge::reconcile_details;
pub use pending::PendingSystemUpdate;
pub(crate) use read::body_projection;
pub use read::read;
pub use read::system_projection;
#[cfg(test)]
mod tests;
pub use storage::{
	DetailWriteReport, Residency, ResidencyReport, ResidencyStatus, SourceWrite, SourceWriteReport,
	ingest_details, ingest_details_tx, ingest_index, ingest_index_batch_tx, ingest_index_tx,
	ingest_source_batch_tx, set_packed, set_system_packed, system_residency,
};

/// Absent is legacy. Unknown settings fail closed rather than picking a layout.
pub(crate) async fn enabled(db: &mut PgConnection) -> Result<bool> {
	let layout: Option<String> =
		sqlx::query_scalar("SELECT current_setting('edda.galaxy_layout',true)")
			.fetch_one(db)
			.await?;
	match layout.as_deref() {
		None | Some("" | "legacy") => Ok(false),
		Some("tiered-v1") => Ok(true),
		_ => anyhow::bail!("unsupported galaxy layout"),
	}
}

mod coverage;

#[cfg(test)]
mod legacy_adapter;

#[cfg(test)]
mod legacy_conversion;

#[cfg(test)]
mod legacy_conversion_session;

#[cfg(test)]
mod legacy_atomic_market;
