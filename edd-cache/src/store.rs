//! Component-owned durable workflows. Each operation retains its original transaction.
use crate::{
	AuthScope, DemandReceipt, DemandRequest, PIN_SCORE, Policy, Refusal, digest, interest_score,
	lock,
};
use anyhow::{Context, Result, ensure};
use edd_catalog::{
	cache_data,
	retention::{self, EvictionTier},
};
use edd_domain::{CoarseInterest, SystemAddress, SystemId};
use edd_ingestion::DetailTier;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::collections::BTreeMap;

/// Reads a column with the serialized name of an enum's variant.
pub(crate) fn named<T: DeserializeOwned>(row: &sqlx::postgres::PgRow, column: &str) -> Result<T> {
	Ok(serde_json::from_value(Value::String(row.try_get(column)?))?)
}

mod controller;
mod demand;
mod interest;
mod policy;
#[path = "store/retention.rs"]
mod retention_work;
pub use controller::{Pause, Tick, status, tick};
pub use demand::{admit, prunable_demands, prune_demands};
use demand::{expire, reconcile_demand};
pub use interest::{
	InterestReconciliation, interest_reconciliations, reconcile_interest, update_interest,
};
use interest::{interest, stale};
pub use policy::{configure, read_policy};
pub use retention_work::{
	Protection, execute_eviction, plan_eviction, refresh_protection, set_pin,
};
