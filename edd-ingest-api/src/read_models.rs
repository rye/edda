//! Versioned private read contracts. Raw/reducer checkpoints remain independent.
use crate::freshness::{Age, SourceAgePolicy};
use edd_commander_state::{MaterialCategory, Progress, Situation};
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
	/// `None` if no source counts as stale.
	pub freshness: Option<SourceAgePolicy>,
}
impl PrivateState<'_> {
	pub(crate) fn is_stale(&self, source: Age) -> Option<bool> {
		self.freshness.and_then(|policy| policy.is_stale(source))
	}
	pub(crate) fn freshness_policy(&self) -> Option<Value> {
		self.freshness.map(SourceAgePolicy::descriptor)
	}
}

/// How old a journal event and its arrival are.
#[derive(Serialize)]
pub(crate) struct Observation {
	pub version: u32,
	pub source: &'static str,
	pub sequence: String,
	pub event_kind: Option<String>,
	pub observed_at: Option<String>,
	pub source_time_status: &'static str,
	pub source_age_seconds: Option<u64>,
	pub source_age_status: &'static str,
	pub received_at_unix: Option<u64>,
	pub receipt_age_seconds: Option<u64>,
	pub receipt_age_status: &'static str,
	pub stale: Option<bool>,
}
#[derive(Serialize)]
pub(crate) struct ConfirmedLocation {
	pub system_name: Option<String>,
	pub system_address: Option<String>,
	pub star_pos_ly: [f64; 3],
	pub observed_at: Option<String>,
	pub source_time_status: &'static str,
	pub received_at_unix: u64,
	pub sequence: u64,
	pub observation: Observation,
}
#[derive(Serialize)]
pub(crate) struct CommanderContext<'a> {
	pub schema_version: u32,
	pub confirmed_location: Option<ConfirmedLocation>,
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
/// The evidence of a fact about a system or body.
#[derive(Serialize)]
pub(crate) struct Evidence {
	pub source: String,
	pub event_kind: String,
	pub sequence: u64,
	pub observed_at: Option<String>,
	pub source_time_status: &'static str,
	pub observation: Observation,
}
#[derive(Clone, Serialize)]
pub(crate) struct BodyIdentity {
	pub version: u32,
	pub system_address: String,
	pub body_id: String,
}
#[derive(Serialize)]
pub(crate) struct Dossier {
	#[serde(flatten)]
	pub facts: edd_body_context::Dossier<Evidence>,
	pub identity: Option<BodyIdentity>,
}
#[derive(Serialize)]
pub(crate) struct Body {
	#[serde(flatten)]
	pub reference: edd_body_context::Reference<Evidence>,
	pub identity: Option<BodyIdentity>,
	pub dossier: Option<Dossier>,
}
/// Something that the journal cannot tell.
#[derive(Serialize)]
pub(crate) struct NotGiven {
	pub status: &'static str,
	pub reason: &'static str,
}
#[derive(Serialize)]
pub(crate) struct BodyContext {
	pub schema_version: u32,
	pub system: Option<edd_body_context::System<Evidence>>,
	pub current_body: Option<Body>,
	pub last_scanned_body: Option<Body>,
	pub selected_target: NotGiven,
	pub journal_coverage: edd_body_context::JournalCoverage,
	pub public_catalog: NotGiven,
	pub caveats: [&'static str; 2],
	pub processed_through: u64,
	pub received_through: u64,
	pub transport_gap: bool,
	pub freshness_policy: Option<Value>,
	pub stale: Option<bool>,
	pub identity_encoding: &'static str,
	pub receipt_evidence: &'static str,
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
