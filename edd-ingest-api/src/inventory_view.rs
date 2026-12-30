//! Private read schema2. Source time, receipt lag and completeness are distinct.
use crate::freshness::Age;
use crate::read_models::PrivateState;
use edd_commander_state::MaterialCategory;
use serde_json::{Value, json};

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
		let source = Age::at(now, source);
		let receipt = Age::at(now, evidence.map(|e| i128::from(e.received_at_unix)));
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
				source_age_seconds: source.seconds(),
				source_age_status: source.status(),
				receipt_age_seconds: receipt.seconds(),
				receipt_age_status: receipt.status(),
				stale: state.is_stale(source),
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
		freshness_policy: state.freshness_policy(),
		stale: None,
		interpretation: if state.freshness.is_some() {
			"Confidence describes counts in the applied prefix. Source-age policy applies independently per category; receipt time and completeness do not establish source freshness. Unknown or future source age stays unknown."
		} else {
			"Confidence describes counts in the applied journal prefix. Category evidence is its latest understood inventory event. Missing evidence/source time stays unknown; receipt time is not source freshness. No stale threshold is configured."
		}
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::freshness::SourceAgePolicy;
	use edd_commander_state::Checkpoint;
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
			freshness: None,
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
	fn only_the_age_of_a_source_makes_a_category_stale() {
		let mut checkpoint = Checkpoint::new(1);
		let stored = |event: &Value| -> edd_journal_archive::StoredRecord {
			serde_json::from_value(json!({
				"record":{"sequence":1,"file_id":"synthetic","byte_offset":0,
					"event_id":"0".repeat(64),"raw_line":format!("{event}\n")},
				"received_at_unix":100,
			}))
			.unwrap()
		};
		let event = json!({"event":"Materials","timestamp":"1970-01-01T00:00:39Z",
			"Raw":[{"Name":"iron","Count":9}],"Manufactured":[],"Encoded":[]});
		checkpoint.advance(Some(&event), &stored(&event));
		let state = |freshness| PrivateState {
			progress: checkpoint.progress(),
			situation: checkpoint.situation(),
			received_through: 1,
			transport_gap: false,
			now: 100,
			freshness,
		};
		let policy = |seconds| {
			Some(SourceAgePolicy::new(
				std::num::NonZeroU32::new(seconds).unwrap(),
			))
		};
		for (freshness, expected) in [
			(None, json!(null)),
			(policy(60), json!(true)),
			(policy(61), json!(false)),
		] {
			let shown = freshness.map(SourceAgePolicy::descriptor);
			let read = read(&state(freshness));
			assert_eq!(read["category_status"]["Raw"]["stale"], expected);
			assert_eq!(read["category_status"]["Raw"]["complete"], true);
			assert_eq!(read["materials"]["Raw"]["iron"], 9);
			assert_eq!(read["freshness_policy"], json!(shown));
			assert!(read["stale"].is_null());
		}
	}
}
