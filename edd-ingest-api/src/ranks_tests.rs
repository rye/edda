//! The private ranks read, from synthetic journals only. Requests go to the
//! router in process; nothing listens or connects.
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/ranks{query}")).await
}

fn line(sequence: u64, mut event: Value) -> JournalRecord {
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	rec(sequence, &event.to_string())
}

/// Game start, a promotion and a later progress report of another rank.
fn records() -> Vec<JournalRecord> {
	[
		json!({"event":"Rank","Combat":3,"Trade":5,"Explore":8,"Empire":4,"Federation":14,"CQC":0}),
		json!({"event":"Progress","Combat":40,"Trade":0,"Explore":100,"Empire":55,"Federation":0,"CQC":0}),
		json!({"event":"Reputation","Empire":12.5,"Federation":91.0,"Independent":0.0,"Alliance":-35.25}),
		json!({"event":"Promotion","Combat":4}),
	]
	.into_iter()
	.zip(1..)
	.map(|(event, sequence)| line(sequence, event))
	.collect()
}

fn ingest_all(app: &crate::application::App, records: Vec<JournalRecord>) {
	for record in records {
		app.store
			.lock()
			.unwrap()
			.ingest(batch(vec![record]))
			.unwrap();
	}
}

fn rank<'a>(body: &'a Value, kind: &str) -> &'a Value {
	body["ranks"]
		.as_array()
		.unwrap()
		.iter()
		.find(|row| row["kind"] == kind)
		.unwrap()
}

#[tokio::test]
async fn ranks_report_each_fact_with_its_time_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(&app, records());
	let live = router(app.clone());
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before["schema_version"], 1);
	assert_eq!(before["ranks"].as_array().unwrap().len(), 6);
	assert_eq!(
		rank(&before, "Combat"),
		&json!({
			"kind":"Combat", "rank":4, "name":"Expert",
			"rank_source":{"event":"Promotion","sequence":"4","observed_at":"2026-01-01T00:04:00Z"},
			"progress_percent":null, "progress_source":null,
		})
	);
	assert_eq!(
		rank(&before, "Trade"),
		&json!({
			"kind":"Trade", "rank":5, "name":"Broker",
			"rank_source":{"event":"Rank","sequence":"1","observed_at":"2026-01-01T00:01:00Z"},
			"progress_percent":0,
			"progress_source":{"event":"Progress","sequence":"2","observed_at":"2026-01-01T00:02:00Z"},
		})
	);
	assert_eq!(rank(&before, "Federation")["name"], "Admiral");
	assert_eq!(rank(&before, "Federation")["rank"], 14);
	assert_eq!(
		before["reputation"],
		json!([
			{"superpower":"Alliance","reputation":-35.25,"standing":"unfriendly"},
			{"superpower":"Empire","reputation":12.5,"standing":"cordial"},
			{"superpower":"Federation","reputation":91.0,"standing":"allied"},
			{"superpower":"Independent","reputation":0.0,"standing":"neutral"},
		])
	);
	assert_eq!(before["statements"]["rank"]["sequence"], "1");
	assert_eq!(before["statements"]["progress"]["sequence"], "2");
	assert_eq!(
		before["statements"]["reputation"],
		json!({"event":"Reputation","sequence":"3","observed_at":"2026-01-01T00:03:00Z"})
	);
	let coverage = &before["coverage"];
	assert_eq!(coverage["processed_through"], "4");
	assert_eq!(coverage["received_through"], "4");
	for flag in [
		"transport_gap",
		"may_be_outdated",
		"ranks_may_be_outdated",
		"progress_may_be_outdated",
		"reputation_may_be_outdated",
	] {
		assert_eq!(coverage[flag], false, "{flag}");
	}
	assert_eq!(
		coverage["omitted"],
		json!({"invalid_events":0,"unreadable_lines":0})
	);
	assert_eq!(before["limits"]["fields"], 16);

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, before);
}

#[tokio::test]
async fn ranks_preserve_numbers_beyond_the_documented_tables() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(
		&app,
		vec![line(1, json!({"event":"Rank","Combat":9,"Future":3}))],
	);
	let (status, body) = read(&router(app), "").await;
	assert_eq!(status, StatusCode::OK);
	for (kind, number) in [("Combat", 9), ("Future", 3)] {
		let row = rank(&body, kind);
		assert_eq!(row["rank"], number);
		assert_eq!(row.get("name"), Some(&Value::Null));
	}
}

#[tokio::test]
async fn ranks_require_the_reader_credential_and_refuse_queries() {
	use axum::body::Body;
	use axum::http::Request;
	use tower::ServiceExt;
	let temp = Temp::new();
	let router = router(query_test_app(&temp));
	for (token, expected) in [
		(None, StatusCode::UNAUTHORIZED),
		(
			Some("synthetic-collector-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(
			Some("synthetic-interest-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(Some("not-a-credential"), StatusCode::UNAUTHORIZED),
		(Some("synthetic-reader-audience-token"), StatusCode::OK),
	] {
		let mut request = Request::get("/v1/commander/ranks");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		let response = router
			.clone()
			.oneshot(request.body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status(), expected, "{token:?}");
	}
	for invalid in ["?kind=Combat", "?", "?limit=1"] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_ranks_query", "{invalid}");
	}
	// An empty journal states nothing: no rows, and everything is unknown.
	let (status, empty) = read(&router, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(empty["ranks"], json!([]));
	assert_eq!(empty["reputation"], json!([]));
	assert_eq!(empty["statements"]["rank"], Value::Null);
	assert_eq!(empty["coverage"]["may_be_outdated"], true);
}

#[tokio::test]
async fn missing_and_malformed_records_mark_the_answer_until_a_statement_settles_it() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| ingest_all(&app, vec![record]);
	let router = router(app.clone());
	for record in records() {
		ingest(record);
	}
	// Record 5 never arrived, so record 6 waits.
	ingest(line(6, json!({"event":"Progress","Combat":3})));
	let (_, gap) = read(&router, "").await;
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["may_be_outdated"], true);
	assert_eq!(gap["coverage"]["reputation_may_be_outdated"], true);
	assert_eq!(rank(&gap, "Combat")["progress_percent"], Value::Null);
	// It was torn. The Progress after it settles progress only.
	ingest(rec(5, r#"{"event":"Promo"#));
	let (_, torn) = read(&router, "").await;
	let coverage = &torn["coverage"];
	assert_eq!(coverage["transport_gap"], false);
	assert_eq!(coverage["omitted"]["unreadable_lines"], 1);
	assert_eq!(coverage["ranks_may_be_outdated"], true);
	assert_eq!(coverage["progress_may_be_outdated"], false);
	assert_eq!(coverage["reputation_may_be_outdated"], true);
	assert_eq!(rank(&torn, "Combat")["progress_percent"], 3);
	// Left out of the latest Progress: unknown, not zero.
	assert_eq!(rank(&torn, "Trade")["progress_percent"], Value::Null);
	assert_eq!(rank(&torn, "Trade")["rank"], 5);
	// A malformed statement changes nothing and is counted.
	ingest(line(7, json!({"event":"Reputation","Empire":"friendly"})));
	let (_, malformed) = read(&router, "").await;
	assert_eq!(malformed["coverage"]["omitted"]["invalid_events"], 1);
	assert_eq!(malformed["reputation"], torn["reputation"]);
	assert_eq!(malformed["coverage"]["progress_may_be_outdated"], true);
	// A statement longer than the bound is refused as a whole.
	let mut long = json!({"event":"Rank"});
	for field in 0..17 {
		long[format!("Rank{field}")] = json!(1);
	}
	ingest(line(8, long));
	let (_, refused) = read(&router, "").await;
	assert_eq!(refused["coverage"]["omitted"]["invalid_events"], 2);
	assert_eq!(refused["ranks"], torn["ranks"]);
	// The next game start settles everything.
	let restart = [
		json!({"event":"Rank","Combat":4,"Trade":5}),
		json!({"event":"Progress","Combat":5,"Trade":1}),
		json!({"event":"Reputation","Empire":13.0}),
	];
	for (event, sequence) in restart.into_iter().zip(9..) {
		ingest(line(sequence, event));
	}
	let (_, settled) = read(&router, "").await;
	assert_eq!(settled["coverage"]["may_be_outdated"], false);
	assert_eq!(settled["ranks"].as_array().unwrap().len(), 2);
	assert_eq!(rank(&settled, "Combat")["progress_percent"], 5);
	assert_eq!(
		settled["reputation"],
		json!([{"superpower":"Empire","reputation":13.0,"standing":"cordial"}])
	);

	// Another commander has no ranks yet.
	ingest(line(12, json!({"event":"NewCommander","Name":"Synthetic"})));
	let (_, reset) = read(&router, "").await;
	assert_eq!(reset["ranks"], json!([]));
	assert_eq!(reset["reputation"], json!([]));
	assert_eq!(reset["coverage"]["omitted"]["unreadable_lines"], 0);
	assert_eq!(reset["coverage"]["may_be_outdated"], true);
	ingest(line(
		13,
		json!({"event":"ClearSavedGame","Name":"Synthetic"}),
	));
	assert_eq!(read(&router, "").await.1["ranks"], json!([]));
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 14;
	assert_eq!(read(&router, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn ranks_replay_a_late_torn_record_like_incremental_ingest() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(
		&app,
		records()
			.into_iter()
			.chain([
				line(6, json!({"event":"Progress","Combat":3})),
				rec(5, r#"{"event":"Promo"#),
			])
			.collect(),
	);
	let live = router(app);
	let before = read(&live, "").await;
	assert_eq!(before.0, StatusCode::OK);
	assert_eq!(before.1["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(rank(&before.1, "Combat")["progress_percent"], 3);
	drop(live);
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await, before);
}

#[test]
fn ranks_mark_processing_lag_even_without_a_transport_gap() {
	let mut ranks = edd_commander_state::ranks::Ranks::default();
	for (event, sequence) in [
		(json!({"event":"Rank","Combat":1}), 1),
		(json!({"event":"Progress","Combat":2}), 2),
		(json!({"event":"Reputation","Empire":3.0}), 3),
	] {
		ranks.apply(&event, sequence);
	}
	for (received, pending) in [(4, true), (3, false)] {
		let view = crate::ranks::view(&ranks, crate::read_models::Position::at(3, received, false));
		let coverage = &view["coverage"];
		assert_eq!(coverage["transport_gap"], false);
		for flag in [
			"may_be_outdated",
			"ranks_may_be_outdated",
			"progress_may_be_outdated",
			"reputation_may_be_outdated",
		] {
			assert_eq!(coverage[flag], pending, "{flag}");
		}
		// Unknown times stay unknown.
		assert_eq!(view["statements"]["rank"]["observed_at"], Value::Null);
	}
}
