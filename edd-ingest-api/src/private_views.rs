//! What the journal says about the commander's surroundings. No replay or storage mutation.
use crate::freshness::Age;
use crate::read_models::{
	Body, BodyContext, BodyIdentity, CommanderContext, ConfirmedLocation, Dossier, Evidence,
	NotGiven, Observation, PrivateState,
};
use edd_commander_state::Location;
use serde_json::{Value, json};

/// A journal event, as evidence of a fact.
struct Source<'a> {
	observed_at: Option<&'a str>,
	sequence: u64,
	event_kind: Option<&'a str>,
	received_at_unix: Option<u64>,
}
fn observation(source: &Source<'_>, state: &PrivateState<'_>) -> Observation {
	let parsed = source
		.observed_at
		.filter(|time| time.len() <= 128)
		.and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok());
	let source_age = Age::at(state.now, parsed.map(|time| i128::from(time.timestamp())));
	let receipt_age = Age::at(state.now, source.received_at_unix.map(i128::from));
	Observation {
		version: 1,
		source: "private_journal",
		sequence: source.sequence.to_string(),
		event_kind: source.event_kind.map(str::to_owned),
		observed_at: parsed.and(source.observed_at).map(str::to_owned),
		source_time_status: if parsed.is_some() {
			"reported"
		} else if source.observed_at.is_none() {
			"unknown"
		} else {
			"invalid"
		},
		source_age_seconds: source_age.seconds(),
		source_age_status: source_age.status(),
		received_at_unix: source.received_at_unix,
		receipt_age_seconds: receipt_age.seconds(),
		receipt_age_status: receipt_age.status(),
		stale: state.is_stale(source_age),
	}
}
fn evidence(evidence: edd_body_context::Evidence, state: &PrivateState<'_>) -> Evidence {
	let observation = observation(
		&Source {
			observed_at: evidence.observed_at.as_deref(),
			sequence: evidence.sequence,
			event_kind: Some(&evidence.event_kind),
			received_at_unix: evidence.received_at_unix(),
		},
		state,
	);
	Evidence {
		source: evidence.source,
		event_kind: evidence.event_kind,
		sequence: evidence.sequence,
		observed_at: observation.observed_at.clone(),
		source_time_status: observation.source_time_status,
		observation,
	}
}
/// `None` if the system is not known.
fn identity(system_address: Option<u64>, body_id: u64) -> Option<BodyIdentity> {
	system_address.map(|address| BodyIdentity {
		version: 1,
		system_address: address.to_string(),
		body_id: body_id.to_string(),
	})
}
fn body(body: edd_body_context::Body<Evidence>, system_address: Option<u64>) -> Body {
	Body {
		identity: identity(system_address, body.reference.body_id),
		reference: body.reference,
		dossier: body.dossier.map(|facts| Dossier {
			identity: identity(system_address, facts.body_id),
			facts,
		}),
	}
}
fn confirmed_location(location: &Location, state: &PrivateState<'_>) -> ConfirmedLocation {
	let observation = observation(
		&Source {
			observed_at: location.observed_at.as_deref(),
			sequence: location.sequence,
			event_kind: None,
			received_at_unix: Some(location.received_at_unix),
		},
		state,
	);
	ConfirmedLocation {
		system_name: location.system_name.clone(),
		system_address: location.system_address.clone(),
		star_pos_ly: location.star_pos_ly,
		observed_at: observation.observed_at.clone(),
		source_time_status: observation.source_time_status,
		received_at_unix: location.received_at_unix,
		sequence: location.sequence,
		observation,
	}
}
pub(super) fn context(state: &PrivateState<'_>) -> Value {
	let progress = state.progress;
	let location = state
		.situation
		.location()
		.map(|location| confirmed_location(location, state));
	json!(CommanderContext {
		schema_version: 2,
		location_confidence: if location.is_none() {
			"unknown"
		} else if state.transport_gap {
			"incomplete_prefix"
		} else {
			"last_confirmed_observation"
		},
		stale: location
			.as_ref()
			.and_then(|location| location.observation.stale),
		confirmed_location: location,
		received_through: state.received_through,
		processed_through: progress.processed_through(),
		transport_gap: state.transport_gap,
		parser_version: progress.parser_version(),
		unknown_events: progress.unknown_events(),
		malformed_events: progress.malformed_events(),
		warnings: progress.warnings(),
		freshness_policy: state.freshness_policy(),
	})
}
pub(super) fn body_context(state: &PrivateState<'_>) -> Value {
	let known = state
		.situation
		.body_context()
		.snapshot()
		.map_evidence(|event| evidence(event, state));
	let address = known
		.system
		.as_ref()
		.and_then(|system| system.system_address.parse().ok());
	json!(BodyContext {
		schema_version: 2,
		system: known.system,
		current_body: known.current_body.map(|at| body(at, address)),
		last_scanned_body: known.last_scanned_body.map(|at| body(at, address)),
		selected_target: NotGiven {
			status: "unsupported",
			reason: "UI selection is not observed by supported journal events",
		},
		journal_coverage: known.journal_coverage,
		public_catalog: NotGiven {
			status: "unavailable",
			reason: "not implemented in this endpoint",
		},
		caveats: [
			"Signal counts are not named POIs or surface coordinates; contents and legality are unknown.",
			"Footfall flags are observations, not guarantees of an unvisited body.",
		],
		processed_through: state.progress.processed_through(),
		received_through: state.received_through,
		transport_gap: state.transport_gap,
		freshness_policy: state.freshness_policy(),
		// Evidence of different ages has no single time. Each observation says whether it is
		// stale.
		stale: None,
		identity_encoding: "Use scoped identity version1 decimal strings; numeric body_id fields are compatibility-only.",
		receipt_evidence: "Receipt times belong to each retained evidence event; missing legacy receipts remain unknown. Receipt time does not establish source freshness.",
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::freshness::SourceAgePolicy;
	use edd_commander_state::Checkpoint;
	use edd_journal_archive::StoredRecord;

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
			freshness: None,
		}
	}

	#[test]
	fn source_time_validation_never_borrows_a_recent_receipt_or_clamps_the_future() {
		let empty = Checkpoint::new(1);
		let state = state(&empty, false);
		let observed = |observed_at| {
			json!(observation(
				&Source {
					observed_at,
					sequence: u64::MAX,
					event_kind: None,
					received_at_unix: Some(99),
				},
				&state,
			))
		};
		let too_long = "x".repeat(129);
		for source in ["invalid", &too_long, "2000-01-01T00:00:00Z\u{0}"] {
			let result = observed(Some(source));
			assert!(result["observed_at"].is_null());
			assert_eq!(result["source_time_status"], "invalid");
			assert!(result["source_age_seconds"].is_null());
			assert_eq!(result["receipt_age_seconds"], 1);
			assert_eq!(result["sequence"], u64::MAX.to_string());
		}
		assert_eq!(observed(None)["source_time_status"], "unknown");
		let future = observed(Some("2000-01-01T00:00:00Z"));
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
		assert!(identity(None, 7).is_none());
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
	}

	#[test]
	fn every_observation_says_whether_its_source_is_stale() {
		let checkpoint = after(
			1,
			&[
				(
					0,
					json!({"event":"Location","SystemAddress":10,"StarPos":[0,0,0],"timestamp":"1970-01-01T00:00:10Z"}),
				),
				(
					101,
					json!({"event":"Scan","BodyID":1,"BodyName":"One","timestamp":"1970-01-01T00:00:39Z"}),
				),
				(
					99,
					json!({"event":"FSSBodySignals","BodyID":1,"Signals":[],"timestamp":"1970-01-01T00:00:40Z"}),
				),
				(99, json!({"event":"ApproachBody","BodyID":1})),
			],
		);
		let state = PrivateState {
			freshness: Some(SourceAgePolicy::new(std::num::NonZeroU32::new(60).unwrap())),
			..state(&checkpoint, false)
		};
		let view = body_context(&state);
		let is_stale = |pointer: &str| {
			view.pointer(pointer).unwrap_or_else(|| panic!("{pointer}"))["observation"]["stale"]
				.clone()
		};
		assert_eq!(is_stale("/system/evidence"), true);
		assert_eq!(is_stale("/last_scanned_body/evidence"), true);
		assert!(is_stale("/current_body/evidence").is_null());
		let dossier = "/current_body/dossier";
		assert_eq!(is_stale(&format!("{dossier}/name_evidence")), true);
		assert_eq!(is_stale(&format!("{dossier}/scan/evidence")), true);
		assert_eq!(
			is_stale(&format!("{dossier}/signal_reports/0/evidence")),
			false
		);
		let received_later = &view["last_scanned_body"]["evidence"]["observation"];
		assert_eq!(received_later["receipt_age_status"], "future_timestamp");
		assert!(received_later["receipt_age_seconds"].is_null());
		assert!(view["stale"].is_null());
		let policy = json!({"version":1,"basis":"source_observation_age","max_age_seconds":60});
		assert_eq!(view["freshness_policy"], policy);
		let context = context(&state);
		assert_eq!(context["freshness_policy"], policy);
		assert_eq!(context["stale"], true);
		assert_eq!(context["confirmed_location"]["observation"]["stale"], true);
	}
}
