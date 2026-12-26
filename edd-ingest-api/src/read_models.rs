//! Versioned private read contracts. Raw/reducer checkpoints remain independent.
use edd_commander::{MaterialCategory, Progress, Situation};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// How far a private read goes: the records that were read, and those that have
/// arrived.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Position {
	/// The last record read.
	pub processed_through: u64,
	/// The last record received before a gap.
	pub received_through: u64,
	/// Whether records may be missing: some arrived after a gap, or the store is
	/// still settling what it received.
	pub transport_gap: bool,
}

impl Position {
	/// Whether records have arrived that were not read. They may be any event.
	pub(crate) fn is_behind(self) -> bool {
		self.transport_gap || self.processed_through < self.received_through
	}
}

#[cfg(test)]
impl Position {
	pub(crate) fn at(processed_through: u64, received_through: u64, transport_gap: bool) -> Self {
		Self {
			processed_through,
			received_through,
			transport_gap,
		}
	}
}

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
