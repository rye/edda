//! The private Powerplay read, from synthetic journals only. Requests go to the
//! router in process; nothing listens or connects.
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/powerplay{query}")).await
}

fn line(sequence: u64, mut event: Value) -> JournalRecord {
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	rec(sequence, &event.to_string())
}

/// Game start, a jump, two gains, a rank and a statement that disagrees.
fn records() -> Vec<JournalRecord> {
	[
		json!({"event":"Powerplay","Power":"Synthetic Power","Rank":3,"Merits":1000,"Votes":0,"TimePledged":86400}),
		json!({"event":"FSDJump","StarSystem":"Synthetic A","SystemAddress":u64::MAX}),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":50,"TotalMerits":1050}),
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":100,"TotalMerits":1150}),
		json!({"event":"PowerplayRank","Power":"Synthetic Power","Rank":4}),
		json!({"event":"Powerplay","Power":"Synthetic Power","Rank":4,"Merits":1140,"TimePledged":90000}),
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

fn source(event: &str, sequence: u64) -> Value {
	json!({"event":event,"sequence":sequence.to_string(),"observed_at":format!("2026-01-01T00:{sequence:02}:00Z")})
}

#[tokio::test]
async fn powerplay_reports_each_fact_with_its_time_and_rebuilds_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(&app, records());
	let live = router(app.clone());
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before["schema_version"], 1);
	assert_eq!(before["status"], "pledged");
	assert_eq!(
		before["pledge"],
		json!({
			"power":"Synthetic Power", "power_source":source("Powerplay", 6), "began":null,
			"rank":{"value":4,"source":source("Powerplay", 6)},
			"merits":{"value":1140,"source":source("Powerplay", 6)},
			"time_pledged_seconds":{"value":90000,"source":source("Powerplay", 6)},
			"unreadable_fields":[],
		})
	);
	assert_eq!(before["settled_by"], source("Powerplay", 6));
	assert_eq!(before["departure"], Value::Null);
	let gains = before["gains"].as_array().unwrap();
	assert_eq!(gains.len(), 2);
	assert_eq!(
		gains[0],
		json!({
			"power":"Synthetic Power", "merits_gained":100, "total_merits":1150, "difference":0,
			"system":{"name":"Synthetic A","system_address":u64::MAX.to_string(),"source":source("FSDJump", 2)},
			"source":source("PowerplayMerits", 4), "unreadable_fields":[],
		})
	);
	// The second statement has ten merits fewer than the gains add up to.
	let check = json!({
		"power":"Synthetic Power", "statement":source("Powerplay", 6), "stated":1140,
		"previous":{"value":1150,"source":source("PowerplayMerits", 4)},
		"gains":0, "merits_gained":0, "expected":1150, "difference":-10,
	});
	assert_eq!(before["last_check"], check);
	assert_eq!(before["discrepancies"], json!([check]));
	let coverage = &before["coverage"];
	assert_eq!(coverage["processed_through"], "6");
	assert_eq!(coverage["received_through"], "6");
	for flag in [
		"transport_gap",
		"may_be_outdated",
		"pledge_may_be_outdated",
		"rank_may_be_outdated",
		"merits_may_be_outdated",
		"time_pledged_may_be_outdated",
	] {
		assert_eq!(coverage[flag], false, "{flag}");
	}
	assert_eq!(
		coverage["omitted"],
		json!({"invalid_events":0,"unreadable_lines":0,"gains_dropped":0,"discrepancies_dropped":0})
	);
	assert_eq!(
		before["limits"],
		json!({"gains":64,"discrepancies":16,"text_bytes":256})
	);

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, before);
}

#[tokio::test]
async fn powerplay_requires_the_reader_credential_and_refuses_queries() {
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
		let mut request = Request::get("/v1/commander/powerplay");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		let response = router
			.clone()
			.oneshot(request.body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status(), expected, "{token:?}");
		if expected == StatusCode::OK {
			assert_eq!(response.headers()["cache-control"], "no-store");
		}
	}
	for invalid in ["?power=Synthetic", "?", "?limit=1"] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_powerplay_query", "{invalid}");
	}
	// An empty journal states nothing: the pledge is unknown, not absent.
	let (status, empty) = read(&router, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(empty["status"], "unknown");
	assert_eq!(empty["pledge"], Value::Null);
	assert_eq!(empty["gains"], json!([]));
	assert_eq!(empty["last_check"], Value::Null);
	assert_eq!(empty["coverage"]["may_be_outdated"], true);
}

#[tokio::test]
async fn join_defect_and_leave_start_anew() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| ingest_all(&app, vec![record]);
	let router = router(app.clone());
	for record in records() {
		ingest(record);
	}
	ingest(line(
		7,
		json!({"event":"PowerplayDefect","FromPower":"Synthetic Power","ToPower":"Synthetic Rival"}),
	));
	let (_, defected) = read(&router, "").await;
	let pledge = &defected["pledge"];
	assert_eq!(pledge["power"], "Synthetic Rival");
	assert_eq!(pledge["began"], source("PowerplayDefect", 7));
	for unknown in ["rank", "merits", "time_pledged_seconds"] {
		assert_eq!(pledge[unknown], Value::Null, "{unknown}");
	}
	assert_eq!(defected["coverage"]["pledge_may_be_outdated"], false);
	assert_eq!(defected["coverage"]["rank_may_be_outdated"], true);
	ingest(line(
		8,
		json!({"event":"PowerplayMerits","Power":"Synthetic Rival","MeritsGained":20,"TotalMerits":20}),
	));
	let (_, gained) = read(&router, "").await;
	assert_eq!(gained["gains"][0]["power"], "Synthetic Rival");
	assert_eq!(gained["gains"][0]["difference"], Value::Null);
	assert_eq!(gained["gains"][1]["power"], "Synthetic Power");
	ingest(line(
		9,
		json!({"event":"PowerplayLeave","Power":"Synthetic Rival"}),
	));
	let (_, left) = read(&router, "").await;
	assert_eq!(left["status"], "not_pledged");
	assert_eq!(left["pledge"], Value::Null);
	assert_eq!(
		left["departure"],
		json!({"power":"Synthetic Rival","source":source("PowerplayLeave", 9)})
	);
	assert_eq!(left["coverage"]["may_be_outdated"], false);
	ingest(line(
		10,
		json!({"event":"PowerplayJoin","Power":"Synthetic Third"}),
	));
	let (_, joined) = read(&router, "").await;
	assert_eq!(joined["status"], "pledged");
	assert_eq!(joined["pledge"]["power"], "Synthetic Third");
	assert_eq!(joined["pledge"]["began"], source("PowerplayJoin", 10));
	assert_eq!(joined["pledge"]["merits"], Value::Null);
	assert_eq!(joined["departure"], Value::Null);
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
	// Record 7 never arrived, so record 8 waits.
	ingest(line(
		8,
		json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":10,"TotalMerits":1200}),
	));
	let (_, gap) = read(&router, "").await;
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["may_be_outdated"], true);
	assert_eq!(gap["coverage"]["merits_may_be_outdated"], true);
	assert_eq!(gap["pledge"]["merits"]["value"], 1140);
	// It was torn. The gain after it can't be checked or placed.
	ingest(rec(7, r#"{"event":"PowerplayMer"#));
	let (_, torn) = read(&router, "").await;
	let coverage = &torn["coverage"];
	assert_eq!(coverage["transport_gap"], false);
	assert_eq!(coverage["omitted"]["unreadable_lines"], 1);
	assert_eq!(coverage["rank_may_be_outdated"], true);
	assert_eq!(coverage["merits_may_be_outdated"], false);
	assert_eq!(coverage["may_be_outdated"], true);
	let gain = &torn["gains"][0];
	assert_eq!(gain["total_merits"], 1200);
	assert_eq!(gain["difference"], Value::Null);
	assert_eq!(gain["system"], Value::Null);
	assert_eq!(torn["last_check"]["expected"], Value::Null);
	assert_eq!(torn["discrepancies"].as_array().unwrap().len(), 1);
	// A malformed event changes nothing and is counted.
	ingest(line(
		9,
		json!({"event":"PowerplayRank","Power":"Synthetic Power","Rank":-1}),
	));
	let (_, malformed) = read(&router, "").await;
	assert_eq!(malformed["coverage"]["omitted"]["invalid_events"], 1);
	assert_eq!(malformed["pledge"]["rank"], torn["pledge"]["rank"]);
	assert_eq!(malformed["coverage"]["pledge_may_be_outdated"], true);
	// The next statement settles it.
	ingest(line(
		10,
		json!({"event":"Powerplay","Power":"Synthetic Power","Rank":4,"Merits":1200,"TimePledged":95000}),
	));
	let (_, settled) = read(&router, "").await;
	assert_eq!(settled["coverage"]["may_be_outdated"], false);
	// The malformed record may have been a gain, so this total isn't checked.
	assert_eq!(settled["last_check"]["difference"], Value::Null);
	assert_eq!(settled["pledge"]["merits"]["value"], 1200);

	// Another commander has no pledge yet.
	ingest(line(11, json!({"event":"NewCommander","Name":"Synthetic"})));
	let (_, reset) = read(&router, "").await;
	assert_eq!(reset["status"], "unknown");
	assert_eq!(reset["gains"], json!([]));
	assert_eq!(reset["discrepancies"], json!([]));
	assert_eq!(reset["coverage"]["omitted"]["unreadable_lines"], 0);
	assert_eq!(reset["coverage"]["may_be_outdated"], true);
	ingest(line(
		12,
		json!({"event":"PowerplayJoin","Power":"New Power"}),
	));
	assert_eq!(read(&router, "").await.1["pledge"]["power"], "New Power");
	ingest(line(
		13,
		json!({"event":"ClearSavedGame","Name":"Synthetic"}),
	));
	assert_eq!(read(&router, "").await.1["pledge"], Value::Null);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 14;
	assert_eq!(read(&router, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn powerplay_updates_after_a_gap_do_not_confirm_time_pledged() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let live = router(app.clone());
	ingest_all(
		&app,
		vec![
			line(
				1,
				json!({"event":"Powerplay","Power":"Alpha","Rank":1,"Merits":5,"TimePledged":200}),
			),
			rec(2, r#"{"event":"PowerplayLe"#),
			line(3, json!({"event":"PowerplayRank","Power":"Alpha","Rank":2})),
			line(
				4,
				json!({"event":"PowerplayMerits","Power":"Alpha","MeritsGained":10,"TotalMerits":15}),
			),
		],
	);
	let (_, body) = read(&live, "").await;
	let coverage = &body["coverage"];
	assert_eq!(coverage["rank_may_be_outdated"], false);
	assert_eq!(coverage["merits_may_be_outdated"], false);
	assert_eq!(coverage["time_pledged_may_be_outdated"], true);
	assert_eq!(coverage["may_be_outdated"], true);
	ingest_all(
		&app,
		vec![line(
			5,
			json!({"event":"Powerplay","Power":"Alpha","Rank":2,"Merits":15,"TimePledged":20}),
		)],
	);
	let (_, fresh) = read(&live, "").await;
	assert_eq!(fresh["coverage"]["may_be_outdated"], false);
	assert_eq!(fresh["pledge"]["time_pledged_seconds"]["value"], 20);
}

#[tokio::test]
async fn powerplay_replays_a_late_torn_record_like_incremental_ingest() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(
		&app,
		records()
			.into_iter()
			.chain([
				line(
					8,
					json!({"event":"PowerplayMerits","Power":"Synthetic Power","MeritsGained":5,"TotalMerits":1145}),
				),
				rec(7, r#"{"event":"FSDJu"#),
			])
			.collect(),
	);
	let live = router(app);
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(before["gains"][0]["system"], Value::Null);
	drop(live);
	let rebuilt = router(query_test_app(&temp));
	let (status, after) = read(&rebuilt, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(after, before);
}

#[test]
fn powerplay_marks_processing_lag_even_without_a_transport_gap() {
	let mut powerplay = edd_commander_state::powerplay::Powerplay::default();
	powerplay.apply(&json!({"event":"PowerplayJoin","Power":"Synthetic"}), 1);
	for (received, pending) in [(2, true), (1, false)] {
		let view = crate::powerplay::view(
			&powerplay,
			crate::read_models::Position::at(1, received, false),
		);
		assert_eq!(view["coverage"]["transport_gap"], false);
		assert_eq!(view["coverage"]["pledge_may_be_outdated"], pending);
		// Unknown times stay unknown.
		assert_eq!(view["settled_by"]["observed_at"], Value::Null);
	}
}
