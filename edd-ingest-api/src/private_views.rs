//! Additive private context/body read schema2. No replay or storage mutation.
use crate::read_models::PrivateState;
use serde_json::{Value, json};

fn age(now: u64, timestamp: Option<i128>) -> (Option<u64>, &'static str) {
	match timestamp {
		Some(at) if at > i128::from(now) => (None, "future_timestamp"),
		Some(at) => u64::try_from(i128::from(now) - at)
			.map_or((None, "out_of_range"), |age| (Some(age), "known")),
		None => (None, "unknown"),
	}
}
fn decimal(value: Option<&Value>) -> Option<String> {
	match value? {
		Value::Number(value) => value.as_u64().map(|n| n.to_string()),
		Value::String(value) if value.len() <= 20 => {
			value.parse::<u64>().ok().map(|n| n.to_string())
		}
		_ => None,
	}
}
fn observation(
	source: Option<&Value>,
	sequence: Option<&Value>,
	event_kind: Option<&Value>,
	receipt: Option<u64>,
	now: u64,
) -> Value {
	let parsed = source
		.and_then(Value::as_str)
		.filter(|time| time.len() <= 128)
		.and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok());
	let observed = parsed.as_ref().and_then(|_| source.and_then(Value::as_str));
	let time_status = if parsed.is_some() {
		"reported"
	} else if source.is_none_or(Value::is_null) {
		"unknown"
	} else {
		"invalid"
	};
	let (source_age, source_status) = age(now, parsed.map(|time| i128::from(time.timestamp())));
	let (receipt_age, receipt_status) = age(now, receipt.map(i128::from));
	json!({"version":1,"source":"private_journal","sequence":decimal(sequence),"event_kind":event_kind,
        "observed_at":observed,"source_time_status":time_status,"source_age_seconds":source_age,"source_age_status":source_status,
        "received_at_unix":receipt,"receipt_age_seconds":receipt_age,"receipt_age_status":receipt_status,"stale":null})
}
fn normalize_evidence(evidence: &mut Value, now: u64) {
	if !evidence.is_object() {
		return;
	}
	let receipt = evidence
		.get("receipt")
		.filter(|receipt| receipt.get("version").and_then(Value::as_u64) == Some(1))
		.and_then(|receipt| receipt.get("received_at_unix").and_then(Value::as_u64))
		.filter(|time| *time > 0);
	let typed = observation(
		evidence.get("observed_at"),
		evidence.get("sequence"),
		evidence.get("event_kind"),
		receipt,
		now,
	);
	evidence["observed_at"] = typed["observed_at"].clone();
	evidence["source_time_status"] = typed["source_time_status"].clone();
	evidence["observation"] = typed;
	if let Some(fields) = evidence.as_object_mut() {
		fields.remove("receipt");
	}
}
fn identity(body: &mut Value, system_address: Option<&str>) {
	if !body.is_object() {
		return;
	}
	body["identity"] = match (system_address, decimal(body.get("body_id"))) {
		(Some(system), Some(id)) => json!({"version":1,"system_address":system,"body_id":id}),
		_ => Value::Null,
	};
}
fn body(body: &mut Value, system_address: Option<&str>, now: u64) {
	identity(body, system_address);
	if let Some(evidence) = body.get_mut("evidence") {
		normalize_evidence(evidence, now);
	}
	if let Some(dossier) = body.get_mut("dossier") {
		identity(dossier, system_address);
		if let Some(evidence) = dossier.get_mut("name_evidence") {
			normalize_evidence(evidence, now);
		}
		if let Some(evidence) = dossier
			.get_mut("scan")
			.and_then(|scan| scan.get_mut("evidence"))
		{
			normalize_evidence(evidence, now);
		}
		if let Some(reports) = dossier
			.get_mut("signal_reports")
			.and_then(Value::as_array_mut)
		{
			for report in reports {
				if let Some(evidence) = report.get_mut("evidence") {
					normalize_evidence(evidence, now);
				}
			}
		}
	}
}
pub(super) fn context(state: &PrivateState<'_>) -> Value {
	let progress = state.progress;
	let mut location = serde_json::to_value(state.situation.location())
		.expect("bounded finite normalized location");
	if location.is_object() {
		let typed = observation(
			location.get("observed_at"),
			location.get("sequence"),
			None,
			location.get("received_at_unix").and_then(Value::as_u64),
			state.now,
		);
		location["observed_at"] = typed["observed_at"].clone();
		location["source_time_status"] = typed["source_time_status"].clone();
		location["observation"] = typed;
	}
	json!(crate::read_models::CommanderContext {
		schema_version: 2,
		confirmed_location: location,
		received_through: state.received_through,
		processed_through: progress.processed_through(),
		transport_gap: state.transport_gap,
		parser_version: progress.parser_version(),
		unknown_events: progress.unknown_events(),
		malformed_events: progress.malformed_events(),
		warnings: progress.warnings(),
		location_confidence: if state.situation.location().is_none() {
			"unknown"
		} else if state.transport_gap {
			"incomplete_prefix"
		} else {
			"last_confirmed_observation"
		},
		stale: None,
		freshness_policy: None
	})
}
pub(super) fn body_context(state: &PrivateState<'_>) -> Value {
	let now = state.now;
	let mut view = state.situation.body_context().snapshot();
	let address = decimal(view.get("system").and_then(|s| s.get("system_address")));
	if let Some(evidence) = view.get_mut("system").and_then(|s| s.get_mut("evidence")) {
		normalize_evidence(evidence, now);
	}
	for key in ["current_body", "last_scanned_body"] {
		if let Some(value) = view.get_mut(key) {
			body(value, address.as_deref(), now);
		}
	}
	view["schema_version"] = json!(2);
	view["processed_through"] = json!(state.progress.processed_through());
	view["received_through"] = json!(state.received_through);
	view["transport_gap"] = json!(state.transport_gap);
	view["freshness_policy"] = Value::Null;
	view["stale"] = Value::Null;
	view["identity_encoding"] = json!(
		"Use scoped identity version1 decimal strings; numeric body_id fields are compatibility-only."
	);
	view["receipt_evidence"] = json!(
		"Receipt times belong to each retained evidence event; missing legacy receipts remain unknown. Receipt time does not establish source freshness."
	);
	view
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_commander::{Checkpoint, StoredRecord};

	/// A checkpoint after these events, each with its receipt time. A receipt
	/// time of 0 means that it is not known.
	fn after(first_sequence: u64, events: &[(u64, Value)]) -> Checkpoint {
		let mut checkpoint = Checkpoint::new(1);
		for (offset, (received_at_unix, event)) in (0..).zip(events) {
			let sequence: u64 = first_sequence + offset;
			let stored: StoredRecord = serde_json::from_value(json!({
				"record":{"sequence":sequence,"file_id":"synthetic","byte_offset":0,
					"event_id":"0".repeat(64),"raw_line":format!("{event}\n")},
				"received_at_unix":received_at_unix,
			}))
			.unwrap();
			checkpoint.advance(Some(event), &stored);
		}
		checkpoint
	}

	fn state(checkpoint: &Checkpoint, transport_gap: bool) -> PrivateState<'_> {
		PrivateState {
			progress: checkpoint.progress(),
			situation: checkpoint.situation(),
			received_through: checkpoint.processed_through(),
			transport_gap,
			now: 100,
		}
	}

	#[test]
	fn source_time_validation_never_borrows_a_recent_receipt_or_clamps_the_future() {
		for source in [
			json!("invalid"),
			json!("x".repeat(129)),
			json!("2000-01-01T00:00:00Z\u{0}"),
			json!(99),
		] {
			let result = observation(Some(&source), Some(&json!(u64::MAX)), None, Some(99), 100);
			assert!(result["observed_at"].is_null());
			assert_eq!(result["source_time_status"], "invalid");
			assert!(result["source_age_seconds"].is_null());
			assert_eq!(result["receipt_age_seconds"], 1);
			assert_eq!(result["sequence"], u64::MAX.to_string());
		}
		let missing = observation(None, None, None, Some(99), 100);
		assert_eq!(missing["source_time_status"], "unknown");
		let future = observation(
			Some(&json!("2000-01-01T00:00:00Z")),
			None,
			None,
			Some(99),
			100,
		);
		assert_eq!(future["observed_at"], "2000-01-01T00:00:00Z");
		assert_eq!(future["source_age_status"], "future_timestamp");
		assert!(future["source_age_seconds"].is_null() && future["stale"].is_null());
	}
	#[test]
	fn context_retains_known_source_and_receipt_but_has_no_invented_stale_policy() {
		let empty = Checkpoint::new(1);
		assert_eq!(
			context(&state(&empty, false))["location_confidence"],
			"unknown"
		);
		let located = after(
			u64::MAX,
			&[(
				99,
				json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[-1,2,3],
					"timestamp":"1970-01-01T00:00:10+00:00"}),
			)],
		);
		let result = context(&state(&located, true));
		assert_eq!(
			result["confirmed_location"]["observed_at"],
			"1970-01-01T00:00:10+00:00"
		);
		assert_eq!(
			result["confirmed_location"]["observation"]["source_age_seconds"],
			90
		);
		assert_eq!(
			result["confirmed_location"]["observation"]["receipt_age_seconds"],
			1
		);
		assert_eq!(result["location_confidence"], "incomplete_prefix");
		assert!(result["freshness_policy"].is_null() && result["stale"].is_null());
	}
	#[test]
	fn body_identity_is_scoped_and_preserves_false_vs_unknown_without_receipt_fabrication() {
		let scanned = after(
			1,
			&[
				(
					0,
					json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[1,2,3]}),
				),
				(
					0,
					json!({"event":"Scan","SystemAddress":u64::MAX,"BodyID":9_007_199_254_740_993_u64,"Landable":false}),
				),
			],
		);
		let result = body_context(&state(&scanned, false));
		let scan = &result["last_scanned_body"];
		assert_eq!(scan["identity"]["system_address"], u64::MAX.to_string());
		assert_eq!(scan["identity"]["body_id"], "9007199254740993");
		assert_eq!(scan["dossier"]["scan"]["landable"], false);
		assert!(scan["dossier"]["scan"]["was_footfalled"].is_null());
		assert!(scan["evidence"]["observation"]["received_at_unix"].is_null());
		assert_eq!(
			scan["evidence"]["observation"]["receipt_age_status"],
			"unknown"
		);
		let mut unscoped = json!({"body_id":7});
		identity(&mut unscoped, None);
		assert!(unscoped["identity"].is_null());
	}

	#[test]
	fn body_receipts_age_independently_without_refreshing_old_scan_or_source_time() {
		let checkpoint = after(
			1,
			&[
				(
					10,
					json!({"event":"Location","SystemAddress":10,"StarPos":[0,0,0]}),
				),
				(
					20,
					json!({"event":"Scan","BodyID":1,"timestamp":"1970-01-01T00:00:05Z"}),
				),
				(
					30,
					json!({"event":"FSSBodySignals","BodyID":1,"Signals":[]}),
				),
				(40, json!({"event":"ApproachBody","BodyID":1})),
			],
		);
		let view = body_context(&state(&checkpoint, false));
		let scan = &view["current_body"]["dossier"]["scan"]["evidence"]["observation"];
		assert_eq!(scan["source_age_seconds"], 95);
		assert_eq!(scan["receipt_age_seconds"], 80);
		assert_eq!(scan["sequence"], "2");
		assert_eq!(
			view["current_body"]["evidence"]["observation"]["receipt_age_seconds"],
			60
		);
		assert_eq!(
			view["current_body"]["dossier"]["signal_reports"][0]["evidence"]["observation"]["receipt_age_seconds"],
			70
		);
		assert!(view["current_body"]["evidence"]["observation"]["observed_at"].is_null());
		assert!(view["current_body"]["evidence"].get("receipt").is_none());
		assert!(view["stale"].is_null());
		let mut future = json!({"receipt":{"version":1,"received_at_unix":101}});
		normalize_evidence(&mut future, 100);
		assert_eq!(
			future["observation"]["receipt_age_status"],
			"future_timestamp"
		);
		assert!(future["observation"]["receipt_age_seconds"].is_null());
		let mut unsupported = json!({"receipt":{"version":2,"received_at_unix":99}});
		normalize_evidence(&mut unsupported, 100);
		assert_eq!(unsupported["observation"]["receipt_age_status"], "unknown");
	}
}
