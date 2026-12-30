//! What an import did.
use serde::{Deserialize, Serialize};

/// The result of one import.
///
/// `edd-ingestion` saves it with a job that is complete.
// The database refuses a checkpoint that differs from its own copy of the receipt. So this
// type must have every field that `edda_catalog.finish_leased_import` writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportReceipt {
	/// The key of the artifact, for example for
	/// [`select_position`](crate::select_position).
	///
	/// It is not the ID that `edd-ingestion` gives the same extract.
	pub artifact_key: String,
	/// Whether the catalog had this artifact before.
	pub already_loaded: bool,
	/// How many systems were imported again because their details had been evicted.
	pub rehydrated_systems: u64,
	/// How many systems of a known artifact had no usable coverage of this tier yet.
	///
	/// For example, an earlier import had selected other systems or a lower tier, or it
	/// used older rules.
	pub audited_systems: u64,
	/// How many systems the extract has, whether they were imported or not.
	pub systems: u64,
	/// How many bodies the extract has, whether they were imported or not.
	pub bodies: u64,
	/// How many bytes of records were read.
	pub scanned_bytes: u64,
	/// How many systems of the extract were not selected.
	pub discarded_systems: u64,
	/// How many systems this import wrote.
	pub merged_systems: u64,
	/// Always partial. See [`ImportCoverage`].
	pub coverage: ImportCoverage,
	/// How many system records of the artifact still have no game identity.
	pub unresolved_systems: u64,
	/// How many body records of the artifact still have no game identity.
	pub unresolved_bodies: u64,
	/// How many records the producer of the extract left out because they were faulty.
	///
	/// This and the next two fields are only set by
	/// [`load_leased_extract`](crate::load_leased_extract), and only for a source that
	/// had such records.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub quarantined_records: Option<u64>,
	/// Whether the producer read the source to its end.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub source_eof_verified: Option<bool>,
	/// Whether each record of the source could be normalized.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub normalization_complete: Option<bool>,
}

/// How much of its source an import covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportCoverage {
	/// Not all of it. An import never claims more.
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
