//! Pure live-feed presentation. Callers retain replay cutoffs and commit ordering.
use crate::{decimal_address, timestamp};
use edda_commander::{Projection, StoredRecord};
use edda_events::{JournalEvent, StateSnapshot};
use serde_json::{Value, json};
pub(crate) fn snapshot(projection: &Projection, incomplete: Option<bool>) -> StateSnapshot {
	let mut opportunities = if incomplete == Some(true) {
		vec![]
	} else {
		projection.opportunities()
	};
	let truncated = opportunities.len() > 128;
	opportunities.truncate(128);
	let mut payload = json!({"opportunities":opportunities,"truncated":truncated});
	if incomplete != Some(true)
		&& let Some(location) = &projection.confirmed_location
		&& let Some(address) = &location.system_address
	{
		payload["footfall"] = json!(projection.exploration.footfalls(
			address,
			location.sequence,
			location.system_name.clone()
		));
	}
	// Legacy snapshots historically omit this field; SQL snapshots explicitly report it.
	if let Some(incomplete) = incomplete {
		payload["incomplete"] = json!(incomplete);
	}
	StateSnapshot {
		topic: "exploration".into(),
		sequence: projection.processed_through,
		system_address: projection.current_system_address().map(str::to_owned),
		payload,
	}
}
pub(crate) fn events(
	projection: &Projection,
	stored: &StoredRecord,
	value: &Value,
	kind: &str,
) -> Vec<JournalEvent> {
	let mut events = vec![JournalEvent {
		id: stored.record.event_id.clone(),
		sequence: stored.record.sequence,
		kind: kind.into(),
		observed_at: timestamp(value),
		received_at_unix: stored.received_at_unix,
		system_address: decimal_address(value.get("SystemAddress"))
			.or_else(|| projection.current_system_address().map(str::to_owned)),
		payload: value.clone(),
		replay: false,
	}];
	for opportunity in projection
		.opportunities()
		.into_iter()
		.filter(|o| o.evidence_change_sequence == stored.record.sequence)
	{
		events.push(JournalEvent {
			id: format!("{}:{}", opportunity.id, opportunity.evidence_key),
			sequence: stored.record.sequence,
			kind: "ExplorationOpportunity".into(),
			observed_at: opportunity.evidence_change_observed_at.clone(),
			received_at_unix: stored.received_at_unix,
			system_address: Some(opportunity.system_address.clone()),
			payload: json!(opportunity),
			replay: false,
		});
	}
	events
}
