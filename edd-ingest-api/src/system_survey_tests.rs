//! The private system survey read, from synthetic journals only.
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/system-survey{query}")).await
}

fn line(sequence: u64, mut event: Value) -> JournalRecord {
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	rec(sequence, &event.to_string())
}

/// A visit with a discovery scan, a jump away in the middle, a scan of the
/// first system written after the jump, and a return.
fn survey_records() -> Vec<JournalRecord> {
	let home = u64::MAX;
	[
		json!({"event":"FSDJump","StarSystem":"Synthetic home","SystemAddress":home}),
		json!({"event":"Scan","ScanType":"AutoScan","SystemAddress":home,"BodyID":0,"BodyName":"Synthetic home","StarType":"M"}),
		json!({"event":"FSSDiscoveryScan","SystemAddress":home,"BodyCount":3,"NonBodyCount":1,"Progress":0.4}),
		json!({"event":"Scan","ScanType":"Detailed","SystemAddress":home,"BodyID":2,"BodyName":"Synthetic home A Belt Cluster 1"}),
		json!({"event":"FSDJump","StarSystem":"Synthetic away","SystemAddress":7}),
		json!({"event":"Scan","ScanType":"Detailed","SystemAddress":home,"BodyID":1,"BodyName":"Synthetic home 1","PlanetClass":"Icy body"}),
		json!({"event":"SAAScanComplete","SystemAddress":home,"BodyID":1,"BodyName":"Synthetic home 1"}),
		json!({"event":"Location","StarSystem":"Synthetic home","SystemAddress":home}),
	]
	.into_iter()
	.zip(1..)
	.map(|(event, sequence)| line(sequence, event))
	.collect()
}

#[tokio::test]
async fn system_survey_reports_the_current_system_and_rebuilds_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	for record in survey_records() {
		app.store
			.lock()
			.unwrap()
			.ingest(batch(vec![record]))
			.unwrap();
	}
	let live = router(app.clone());
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	let current = &before["current_system"];
	assert_eq!(current["system_address"], u64::MAX.to_string());
	assert_eq!(current["name"], "Synthetic home");
	assert_eq!(
		current["arrived"],
		json!({"event":"Location","sequence":"8","observed_at":"2026-01-01T00:08:00Z"})
	);
	let survey = &current["survey"];
	assert_eq!(survey["body_count"], 3);
	assert_eq!(survey["non_body_count"], 1);
	assert_eq!(survey["discovery_scan"]["sequence"], "3");
	assert_eq!(survey["bodies_found"], 2);
	assert_eq!(survey["bodies_not_found"], 1);
	assert_eq!(
		survey["found_by"],
		json!({"detailed_scan":1,"auto_scan":1,"nav_beacon":0,"other_scan":0})
	);
	assert_eq!(
		(&survey["stars"], &survey["planets"]),
		(&json!(1), &json!(1))
	);
	assert_eq!(survey["planets_mapped"], 1);
	assert_eq!(survey["belt_clusters"], 1);
	assert_eq!(survey["complete"], false);
	assert_eq!(survey["complete_by"], Value::Null);
	assert_eq!(survey["all_bodies_found"], Value::Null);
	assert_eq!(survey["nav_beacon"], Value::Null);
	for flag in ["may_be_outdated", "mapped_may_be_outdated"] {
		assert_eq!(survey[flag], false, "{flag}");
	}
	let coverage = &before["coverage"];
	assert_eq!(coverage["processed_through"], "8");
	for flag in [
		"transport_gap",
		"current_system_may_be_outdated",
		"index_truncated",
	] {
		assert_eq!(coverage[flag], false, "{flag}");
	}
	assert_eq!(coverage["indexed_systems"], 1);
	assert_eq!(coverage["indexed_body_keys"], 3);
	assert_eq!(before["limits"]["systems"], 262_144);
	assert_eq!(before["limits"]["body_keys"], 1_000_000);

	// The body-scan read counts the same scans.
	let scans = {
		use tower::ServiceExt;
		let uri = format!(
			"/v1/commander/body-scans?bodies={}%3A1%2C{}%3A3",
			u64::MAX,
			u64::MAX
		);
		let request = axum::http::Request::get(uri)
			.header("authorization", "Bearer synthetic-reader-audience-token")
			.body(axum::body::Body::empty())
			.unwrap();
		let response = live.clone().oneshot(request).await.unwrap();
		let bytes = axum::body::to_bytes(response.into_body(), 8192)
			.await
			.unwrap();
		serde_json::from_slice::<Value>(&bytes).unwrap()
	};
	assert_eq!(scans["bodies"][0]["status"], "scanned");
	assert_eq!(
		scans["bodies"][1]["status"],
		"not_observed_in_imported_journals"
	);
	assert_eq!(scans["coverage"]["indexed_body_keys"], "3");

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, before);
}

#[tokio::test]
async fn system_survey_refuses_queries_and_reports_missing_records() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| {
		let mut store = app.store.lock().unwrap();
		store.ingest(batch(vec![record])).unwrap();
	};
	let router = router(app.clone());
	for invalid in ["?system_address=1", "?", "?limit=1"] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_system_survey_query", "{invalid}");
	}
	// An empty journal names no system, which is unknown, not nowhere.
	let (_, empty) = read(&router, "").await;
	assert_eq!(empty["current_system"], Value::Null);
	assert_eq!(empty["coverage"]["current_system_may_be_outdated"], false);
	for record in survey_records() {
		ingest(record);
	}
	// Record 9 never arrived, so record 10 waits.
	ingest(line(
		10,
		json!({"event":"FSSAllBodiesFound","SystemAddress":u64::MAX,"Count":3}),
	));
	let (_, gap) = read(&router, "").await;
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["current_system_may_be_outdated"], true);
	assert_eq!(gap["current_system"]["survey"]["may_be_outdated"], true);
	assert_eq!(gap["current_system"]["survey"]["complete"], false);
	// It was torn. The statement that every body was found settles the scans,
	// not the mappings.
	ingest(rec(9, r#"{"event":"Sca"#));
	let (_, torn) = read(&router, "").await;
	let survey = &torn["current_system"]["survey"];
	assert_eq!(torn["coverage"]["transport_gap"], false);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(torn["coverage"]["current_system_may_be_outdated"], true);
	assert_eq!(survey["may_be_outdated"], false);
	assert_eq!(survey["mapped_may_be_outdated"], true);
	assert_eq!(survey["complete"], true);
	assert_eq!(survey["complete_by"], "all_bodies_found");
	assert_eq!(survey["all_bodies_found"]["count"], 3);
	// Another commander has surveyed nothing yet.
	ingest(line(11, json!({"event":"NewCommander","Name":"Synthetic"})));
	let (_, reset) = read(&router, "").await;
	assert_eq!(reset["current_system"], Value::Null);
	assert_eq!(reset["coverage"]["omitted"]["unreadable_lines"], 0);
	ingest(line(
		12,
		json!({"event":"Location","StarSystem":"Synthetic home","SystemAddress":u64::MAX}),
	));
	let (_, again) = read(&router, "").await;
	let survey = &again["current_system"]["survey"];
	assert_eq!(survey["body_count"], Value::Null);
	assert_eq!(survey["bodies_found"], 0);
	assert_eq!(survey["complete"], Value::Null);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 13;
	assert_eq!(read(&router, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn system_survey_replays_a_late_torn_record_like_incremental_ingest() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	for record in survey_records().into_iter().chain([
		line(
			10,
			json!({"event":"FSSAllBodiesFound","SystemAddress":u64::MAX,"Count":3}),
		),
		rec(9, r#"{"event":"Sca"#),
	]) {
		app.store
			.lock()
			.unwrap()
			.ingest(batch(vec![record]))
			.unwrap();
	}
	let live = router(app);
	let before = read(&live, "").await;
	assert_eq!(before.0, StatusCode::OK);
	assert_eq!(before.1["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(before.1["current_system"]["survey"]["bodies_not_found"], 0);
	drop(live);
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await, before);
}

#[test]
fn system_survey_marks_processing_lag_even_without_a_transport_gap() {
	let mut scans = edd_commander_state::body_scans::BodyScans::default();
	scans.apply(&json!({"event":"Location","SystemAddress":7}), 1);
	for (received, pending) in [(2, true), (1, false)] {
		let view = crate::system_survey::view(
			&scans,
			crate::read_models::Position::at(1, received, false),
		);
		assert_eq!(view["coverage"]["transport_gap"], false);
		assert_eq!(view["coverage"]["current_system_may_be_outdated"], pending);
		let survey = &view["current_system"]["survey"];
		assert_eq!(survey["may_be_outdated"], pending);
		assert_eq!(survey["mapped_may_be_outdated"], pending);
	}
}
