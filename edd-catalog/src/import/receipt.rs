//! What an import did.
use serde::{Deserialize, Serialize};

/// The result of one import.
///
/// Ingestion saves it as the checkpoint of its job, and the database refuses a checkpoint
/// that differs from its own copy of the receipt. So this type must have every field that
/// `edda_catalog.finish_leased_import` writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportReceipt {
	pub artifact_key: String,
	/// The catalog already had this artifact.
	pub already_loaded: bool,
	/// Systems that had been evicted.
	pub rehydrated_systems: u64,
	/// Systems of a loaded artifact without coverage evidence of the current kind.
	pub audited_systems: u64,
	/// Systems and bodies in the extract, whether they were merged or not.
	pub systems: u64,
	pub bodies: u64,
	pub scanned_bytes: u64,
	/// Systems outside the requested scope.
	pub discarded_systems: u64,
	pub merged_systems: u64,
	pub coverage: ImportCoverage,
	/// Records without a game identity, which wait for one.
	pub unresolved_systems: u64,
	pub unresolved_bodies: u64,
	/// These three are set by a leased import of a source that had records which could
	/// not be normalized.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub quarantined_records: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub source_eof_verified: Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub normalization_complete: Option<bool>,
}

/// An extract never covers its whole source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportCoverage {
	Partial,
}

#[cfg(test)]
mod tests {
	use super::ImportReceipt;
	use serde_json::json;

	/// `edda_catalog.finish_leased_import` builds the same receipt in SQL.
	#[test]
	fn a_receipt_reads_and_writes_the_json_that_the_database_saves() {
		let complete = json!({
			"artifact_key": "a", "already_loaded": false, "rehydrated_systems": 0,
			"audited_systems": 0, "systems": 2, "bodies": 3, "scanned_bytes": 512,
			"discarded_systems": 1, "merged_systems": 1, "coverage": "partial",
			"unresolved_systems": 0, "unresolved_bodies": 1,
		});
		let mut quarantined = complete.clone();
		quarantined["quarantined_records"] = json!(4);
		quarantined["source_eof_verified"] = json!(true);
		quarantined["normalization_complete"] = json!(false);
		for receipt in [complete, quarantined] {
			let read: ImportReceipt = serde_json::from_str(&receipt.to_string()).unwrap();
			assert_eq!(serde_json::to_value(read).unwrap(), receipt);
		}
	}
}
