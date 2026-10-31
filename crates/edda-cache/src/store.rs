//! Component-owned durable workflows. Each operation retains its original transaction.
use crate::{AuthScope, DemandReceipt, DemandRequest, Policy, Priority, digest, lock, priority};
use anyhow::{Context, Result, ensure};
use edda_catalog::{
    cache_data,
    retention::{self, EvictionTier},
};
use edda_domain::{CoarseInterest, SystemAddress, SystemId};
use edda_ingestion::DetailTier;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::collections::BTreeMap;

mod controller;
mod demand;
mod interest;
mod policy;
#[path = "store/retention.rs"]
mod retention_work;
pub use controller::{status, tick};
pub use demand::{admit, prune_demands};
use demand::{expire, reconcile_demand};
pub use interest::{
    InterestReconciliation, interest_reconciliations, reconcile_interest, update_interest,
};
use interest::{interest, stale};
pub use policy::{configure, read_policy};
pub use retention_work::{execute_eviction, plan_eviction, refresh_protection, set_pin};
