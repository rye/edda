//! The private profile read, from synthetic journals only. Requests go to the
//! router in process; nothing listens or connects.
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

const PLAYER_ID: &str = "F0000000";

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/profile{query}")).await
}

fn line(sequence: u64, mut event: Value) -> JournalRecord {
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	rec(sequence, &event.to_string())
}

fn records() -> Vec<JournalRecord> {
	[
		json!({"event":"Commander","Name":"Synthetic","FID":PLAYER_ID}),
		json!({"event":"LoadGame","Commander":"Synthetic","FID":PLAYER_ID,"Credits":1500,"Loan":0,"GameMode":"Solo"}),
		json!({"event":"Statistics","Bank_Account":{"Current_Wealth":9000,"Owned_Ship_Count":0},"Exploration":{"Time_Played":3600,"Systems_Visited":"many"}}),
		json!({"event":"MarketSell","TotalSale":77}),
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

#[tokio::test]
async fn profile_reports_each_fact_with_its_time_and_rebuilds_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(&app, records());
	let live = router(app.clone());
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before["schema_version"], 1);
	assert_eq!(before["name"], "Synthetic");
	// The sale after the LoadGame is not added.
	assert_eq!(before["credits"], 1500);
	assert_eq!(before["loan"], 0);
	assert_eq!(before["game_mode"], "Solo");
	let source = |event: &str, sequence: u64| {
		json!({"event":event,"sequence":sequence.to_string(),
			"observed_at":format!("2026-01-01T00:{sequence:02}:00Z")})
	};
	assert_eq!(before["name_source"], source("LoadGame", 2));
	assert_eq!(before["credits_source"], source("LoadGame", 2));
	assert_eq!(before["game_mode_source"], source("LoadGame", 2));
	assert_eq!(before["totals_source"], source("Statistics", 3));
	let totals = &before["totals"];
	assert_eq!(totals["wealth"]["current_wealth"], 9000);
	assert_eq!(totals["wealth"]["owned_ship_count"], 0);
	assert_eq!(totals["time"]["played_seconds"], 3600);
	assert_eq!(totals["combat"].get("bounties_claimed"), Some(&Value::Null));
	assert_eq!(
		before["unreadable_totals"],
		json!(["exploration.systems_visited"])
	);
	let coverage = &before["coverage"];
	assert_eq!(coverage["processed_through"], "4");
	for flag in [
		"transport_gap",
		"may_be_outdated",
		"name_may_be_outdated",
		"credits_may_be_outdated",
		"totals_may_be_outdated",
	] {
		assert_eq!(coverage[flag], false, "{flag}");
	}
	assert!(!before.to_string().contains(PLAYER_ID));

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, before);
}

#[tokio::test]
async fn an_empty_journal_states_nothing_and_a_query_is_refused() {
	let temp = Temp::new();
	let router = router(query_test_app(&temp));
	let (status, empty) = read(&router, "").await;
	assert_eq!(status, StatusCode::OK);
	for field in [
		"name",
		"name_source",
		"credits",
		"loan",
		"credits_source",
		"game_mode",
		"game_mode_source",
		"totals",
		"totals_source",
	] {
		assert_eq!(empty.get(field), Some(&Value::Null), "{field}");
	}
	assert_eq!(empty["unreadable_totals"], json!([]));
	assert_eq!(empty["coverage"]["may_be_outdated"], true);
	for invalid in ["?", "?limit=1"] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_commander_profile_query");
	}
}

#[tokio::test]
async fn missing_and_malformed_records_mark_the_answer_until_a_statement_settles_it() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = router(app.clone());
	ingest_all(&app, records());
	// Record 5 never arrived, so record 6 waits.
	ingest_all(
		&app,
		vec![line(
			6,
			json!({"event":"LoadGame","Commander":"Synthetic","Credits":9}),
		)],
	);
	let (_, gap) = read(&router, "").await;
	assert_eq!(gap["credits"], 1500);
	for flag in [
		"transport_gap",
		"name_may_be_outdated",
		"credits_may_be_outdated",
		"totals_may_be_outdated",
	] {
		assert_eq!(gap["coverage"][flag], true, "{flag}");
	}
	// It was torn. The LoadGame after it settles the name and the credits.
	ingest_all(&app, vec![rec(5, r#"{"event":"Stat"#)]);
	let (_, torn) = read(&router, "").await;
	assert_eq!(torn["credits"], 9);
	assert_eq!(torn["loan"], Value::Null);
	assert_eq!(torn["game_mode"], Value::Null);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(torn["coverage"]["credits_may_be_outdated"], false);
	assert_eq!(torn["coverage"]["totals_may_be_outdated"], true);
	// A malformed statement changes nothing and is counted.
	ingest_all(
		&app,
		vec![line(
			7,
			json!({"event":"LoadGame","Commander":"Synthetic","Credits":"many"}),
		)],
	);
	let (_, malformed) = read(&router, "").await;
	assert_eq!(malformed["credits"], 9);
	assert_eq!(malformed["coverage"]["omitted"]["invalid_events"], 1);
	assert_eq!(malformed["coverage"]["credits_may_be_outdated"], true);
	// Another commander has no profile yet.
	ingest_all(
		&app,
		vec![line(
			8,
			json!({"event":"ClearSavedGame","Name":"Synthetic","FID":PLAYER_ID}),
		)],
	);
	let (_, reset) = read(&router, "").await;
	assert_eq!(reset["name"], Value::Null);
	assert_eq!(reset["credits"], Value::Null);
	assert_eq!(reset["totals"], Value::Null);
	assert_eq!(reset["coverage"]["omitted"]["unreadable_lines"], 0);
	assert_eq!(reset["coverage"]["may_be_outdated"], true);
}
