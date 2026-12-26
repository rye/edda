//! Versioned private read contracts. Raw/reducer checkpoints remain independent.
use edd_commander::{MaterialCategory, Progress, Situation};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// What a private read answers from: the commander's situation at one position
/// in the journal, and how that position compares with what has arrived.
#[derive(Clone, Copy)]
pub(crate) struct PrivateState<'a> {
	pub progress: &'a Progress,
	pub situation: &'a Situation,
	pub received_through: u64,
	pub transport_gap: bool,
	/// Unix time of the read.
	pub now: u64,
}

#[derive(Serialize)]
pub(crate) struct CommanderContext<'a> {
	pub schema_version: u32,
	pub confirmed_location: Value,
	pub received_through: u64,
	pub processed_through: u64,
	pub transport_gap: bool,
	pub parser_version: u32,
	pub unknown_events: u64,
	pub malformed_events: u64,
	pub warnings: &'a [String],
	pub location_confidence: &'static str,
	pub stale: Option<bool>,
	pub freshness_policy: Option<Value>,
}
#[derive(Serialize)]
pub(crate) struct Inventory<'a> {
	pub schema_version: u32,
	pub materials: &'a BTreeMap<MaterialCategory, BTreeMap<String, u64>>,
	pub category_complete: &'a BTreeMap<MaterialCategory, bool>,
	pub observed_at: Option<&'a str>,
	pub observed_at_scope: &'static str,
	pub category_status: BTreeMap<MaterialCategory, CategoryStatus>,
	pub processed_through: String,
	pub received_through: String,
	pub transport_gap: bool,
	pub warnings: &'a [String],
	pub freshness_policy: Option<Value>,
	pub stale: Option<bool>,
	pub interpretation: &'static str,
}
#[derive(Serialize)]
pub(crate) struct CategoryStatus {
	pub complete: Option<bool>,
	pub confidence: &'static str,
	pub evidence: Option<Value>,
	pub source_age_seconds: Option<u64>,
	pub source_age_status: &'static str,
	pub receipt_age_seconds: Option<u64>,
	pub receipt_age_status: &'static str,
	pub stale: Option<bool>,
}
