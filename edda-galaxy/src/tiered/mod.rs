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

/// Finds markets that sell a commodity. The layout and the measured ledger are
/// settings of the connection, and both are required.
///
/// # Errors
/// Returns an error if the query asks for what the layout does not have, the
/// connection lacks the layout or a ledger, or the database read fails.
pub async fn find_commodity(db: &mut PgConnection, query: &CommodityQuery) -> Result<Value> {
	ensure!(
		enabled(db).await?,
		"this search requires the tiered galaxy layout"
	);
	ensure!(
		query.side.is_buy(),
		"commodity sell search is not part of the tiered layout"
	);
	ensure!(
		query.min_pad.is_none() && query.max_arrival_ls.is_none() && !query.allow_inferred_pads,
		"commodity station capability filters are not part of the tiered layout"
	);
	ensure!(
		edda_domain::query::side_options_match(
			query.side,
			query.min_stock,
			query.min_demand,
			query.quantity
		),
		"commodity stock, demand and quantity options must match the requested side"
	);
	let ledger: Option<String> =
		sqlx::query_scalar("SELECT current_setting('edda.market_ledger',true)")
			.fetch_one(&mut *db)
			.await?;
	let ledger = ledger
		.filter(|s| !s.is_empty())
		.context("tiered query requires the measured external market ledger")?;
	ensure!(ledger.len() <= 65536, "market ledger exceeds bound");
	let charges = serde_json::from_str(&ledger)?;
	markets::find_commodity(db, query, &charges).await
}
