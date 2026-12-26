//! Pure live-feed presentation. Callers retain replay cutoffs and commit ordering.
use crate::{decimal_address, timestamp};
use edd_commander::{Checkpoint, StoredRecord};
use edd_events::{JournalEvent, StateSnapshot};
use serde_json::{Value, json};
pub(crate) fn snapshot(checkpoint: &Checkpoint, incomplete: Option<bool>) -> StateSnapshot {
	let situation = checkpoint.situation();
	let mut opportunities = if incomplete == Some(true) {
		vec![]
	} else {
		situation.opportunities()
	};
	let truncated = opportunities.len() > 128;
	opportunities.truncate(128);
	let mut payload = json!({"opportunities":opportunities,"truncated":truncated});
	if incomplete != Some(true)
		&& let Some(location) = situation.location()
		&& let Some(address) = &location.system_address
	{
		payload["footfall"] = json!(situation.exploration().footfalls(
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
		sequence: checkpoint.processed_through(),
		system_address: situation.system_address().map(str::to_owned),
		payload,
	}
}
pub(crate) fn events(
	checkpoint: &Checkpoint,
	stored: &StoredRecord,
	value: &Value,
	kind: &str,
) -> Vec<JournalEvent> {
	let situation = checkpoint.situation();
	let mut events = vec![JournalEvent {
		id: stored.record.event_id.clone(),
		sequence: stored.record.sequence,
		kind: kind.into(),
		observed_at: timestamp(value),
		received_at_unix: stored.received_at_unix,
		system_address: decimal_address(value.get("SystemAddress"))
			.or_else(|| situation.system_address().map(str::to_owned)),
		payload: value.clone(),
		replay: false,
	}];
	for opportunity in situation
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
