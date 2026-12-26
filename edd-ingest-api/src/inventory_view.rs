//! Private read schema2. Source time, receipt lag and completeness are distinct.
use crate::read_models::PrivateState;
use edd_commander::MaterialCategory;
use serde_json::{Value, json};

fn age(now: u64, timestamp: Option<i128>) -> (Option<u64>, &'static str) {
	match timestamp {
		Some(at) if at > i128::from(now) => (None, "future_timestamp"),
		Some(at) => match u64::try_from(i128::from(now) - at) {
			Ok(age) => (Some(age), "known"),
			Err(_) => (None, "out_of_range"),
		},
		None => (None, "unknown"),
	}
}
pub(super) fn read(state: &PrivateState<'_>) -> Value {
	let materials = state.situation.materials();
	let PrivateState {
		transport_gap, now, ..
	} = *state;
	let mut categories = std::collections::BTreeMap::new();
	for category in MaterialCategory::ALL {
		let evidence = materials.evidence(category);
		let source = evidence
			.and_then(|e| e.observed_at.as_deref())
			.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
			.map(|at| i128::from(at.timestamp()));
		let (source_age, source_status) = age(now, source);
		let (receipt_age, receipt_status) =
			age(now, evidence.map(|e| i128::from(e.received_at_unix)));
		let complete = materials.is_complete(category);
		let confidence = match (transport_gap, complete) {
			(true, _) | (_, Some(false)) => "incomplete",
			(false, Some(true)) => "complete_applied_prefix",
			(false, None) => "unknown",
		};
		let evidence = evidence.map(|e| {
			json!({"version":1,"source":"private_journal",
            "event_kind":e.event_kind,"sequence":e.sequence.to_string(),
            "observed_at":e.observed_at,"received_at_unix":e.received_at_unix})
		});
		categories.insert(
			category,
			crate::read_models::CategoryStatus {
				complete,
				confidence,
				evidence,
				source_age_seconds: source_age,
				source_age_status: source_status,
				receipt_age_seconds: receipt_age,
				receipt_age_status: receipt_status,
				stale: None,
			},
		);
	}
	json!(crate::read_models::Inventory {
		schema_version: 2,
		materials: materials.counts(),
		category_complete: materials.completeness(),
		observed_at: materials.observed_at(),
		observed_at_scope: "latest_inventory_event_across_categories_legacy_field",
		category_status: categories,
		processed_through: state.progress.processed_through().to_string(),
		received_through: state.received_through.to_string(),
		transport_gap,
		warnings: state.progress.warnings(),
		freshness_policy: None,
		stale: None,
		interpretation: "Confidence describes counts in the applied journal prefix. Category evidence is its latest understood inventory event. Missing evidence/source time stays unknown; receipt time is not source freshness. No stale threshold is configured."
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_commander::Checkpoint;
	#[test]
	fn legacy_counts_stay_usable_without_inventing_receipts_or_staleness() {
		// Saved before checkpoints kept evidence.
		let checkpoint: Checkpoint = serde_json::from_value(json!({
			"parser_version":1, "processed_through":1, "confirmed_location":null,
			"material_inventory":{"Raw":{"polonium":7}}, "inventory_complete":{"Raw":true},
			"inventory_observed_at":"2026-10-25T00:00:00Z",
			"unknown_events":0, "malformed_events":0, "warnings":[],
			"exploration":{"systems":{}},
			"body_context":{"system":null,"bodies":{},"current_body":null,
				"last_scanned_body":null,"truncated":false},
		}))
		.unwrap();
		let state = PrivateState {
			progress: checkpoint.progress(),
			situation: checkpoint.situation(),
			received_through: 0,
			transport_gap: false,
			now: 1000,
		};
		let read = read(&state);
		assert_eq!(read["materials"]["Raw"]["polonium"], 7);
		assert_eq!(
			read["category_status"]["Raw"]["confidence"],
			"complete_applied_prefix"
		);
		assert!(read["category_status"]["Raw"]["evidence"].is_null());
		assert!(read["category_status"]["Raw"]["source_age_seconds"].is_null());
		assert!(read["category_status"]["Raw"]["receipt_age_seconds"].is_null());
		assert!(read["category_status"]["Raw"]["stale"].is_null());
		assert_eq!(read["category_status"]["Encoded"]["confidence"], "unknown");
		assert_eq!(
			read["category_status"]["Raw"]["source_age_status"],
			"unknown"
		);
		assert_eq!(
			super::read(&PrivateState {
				received_through: 2,
				transport_gap: true,
				..state
			})["category_status"]["Raw"]["confidence"],
			"incomplete"
		);
	}
	#[test]
	fn future_and_out_of_range_times_are_unknown_age_instead_of_zero() {
		assert_eq!(age(100, Some(101)), (None, "future_timestamp"));
		assert_eq!(age(100, None), (None, "unknown"));
		assert_eq!(age(100, Some(80)), (Some(20), "known"));
		assert_eq!(age(u64::MAX, Some(-1)), (None, "out_of_range"));
	}
}
