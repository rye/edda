//! Feasibility of committed prefixes from the combined source-run protocol.
//! Generic Accounting also supports independent stages; do not tighten it here.
use anyhow::{Result, ensure};
use edda_galaxy_contract::Accounting;

/// # Errors
/// Returns an error if the committed counters violate invariants or exceed the supported ordinal
/// range.
pub fn validate_committed(a: &Accounting) -> Result<()> {
	a.validate()?;
	ensure!(
		i64::try_from(a.scanned_records).is_ok(),
		"source ordinal exceeds its SQL domain"
	);
	ensure!(
		a.index_committed_records
			.checked_add(a.index_failed_deferred_records)
			== Some(a.scanned_records),
		"source index outcomes do not conserve scanned records"
	);
	ensure!(
		a.details_committed_records
			.checked_add(a.detail_failed_deferred_records)
			== Some(a.selected_records),
		"source detail outcomes do not conserve selected records"
	);
	// Detail failures are selected. Failures without a detail failure must be
	// outside/unlocated index refusals; every unlocated record belongs there.
	let only_index = a
		.failed_deferred_records
		.checked_sub(a.detail_failed_deferred_records);
	let unselected = a.outside_records.checked_add(a.invalid_unlocated_records);
	ensure!(
		matches!((only_index,unselected),(Some(failed),Some(total)) if failed>=a.invalid_unlocated_records && failed<=total),
		"source failure attribution contradicts selection"
	);
	// A duplicate requires an earlier known identity. Successful unique systems
	// also require distinct first-known records somewhere in this same prefix.
	ensure!(
		a.scanned_records == 0 || a.duplicate_records < a.scanned_records,
		"source duplicates have no first known record"
	);
	ensure!(
		a.scanned_records
			.checked_sub(a.duplicate_records)
			.is_some_and(|firsts| a.unique_index_systems <= firsts),
		"source unique successes exceed first-known records"
	);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::tiered::import_protocol::{self, RecordOutcome, Seen};
	use std::collections::BTreeMap;
	#[test]
	fn every_shared_source_prefix_conserves_outcomes() -> Result<()> {
		let fixture: serde_json::Value = serde_json::from_str(include_str!(
			"../../../edda-galaxy-contract/tests/fixtures/import-recovery.json"
		))?;
		let outcomes: Vec<RecordOutcome> = serde_json::from_value(fixture["outcomes"].clone())?;
		let mut states = BTreeMap::<_, Seen>::new();
		let mut counts = Accounting::default();
		validate_committed(&counts)?;
		for outcome in outcomes {
			let (next, seen) = import_protocol::advance(
				&counts,
				outcome.address.and_then(|id| states.get(&id)),
				&outcome,
			)?;
			if let (Some(id), Some(seen)) = (outcome.address, seen) {
				states.insert(id, seen);
			}
			counts = next;
			validate_committed(&counts)?;
		}
		counts.parser_eof = true;
		counts.decompressor_eof = true;
		validate_committed(&counts)?;
		Ok(())
	}
	#[test]
	fn generic_staging_stays_valid_but_is_not_a_combined_source_prefix() -> Result<()> {
		let stage = Accounting {
			scanned_records: 1,
			selected_records: 1,
			index_committed_records: 1,
			unique_index_systems: 1,
			..Default::default()
		};
		stage.validate()?;
		assert!(validate_committed(&stage).is_err());
		let overflow = Accounting {
			scanned_records: u64::MAX,
			selected_records: u64::MAX,
			index_committed_records: u64::MAX,
			details_committed_records: u64::MAX,
			unique_index_systems: u64::MAX,
			unique_detail_systems: u64::MAX,
			failed_deferred_records: 1,
			index_failed_deferred_records: 1,
			..Default::default()
		};
		overflow.validate()?;
		assert!(validate_committed(&overflow).is_err());
		Ok(())
	}
}
