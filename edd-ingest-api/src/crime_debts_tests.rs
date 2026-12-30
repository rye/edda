//! The private crime debts read, from synthetic journals only. Requests go to the
//! router in process; nothing listens or connects.
use crate::application::App;
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_domain::query::CrimeDebtsQuery;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

const RED: &str = "Synthetic Red";
const BLUE: &str = "Synthetic Blue";
const POWER: &str = "Synthetic Power";

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/crime-debts{query}")).await
}

fn line(sequence: u64, mut event: Value) -> JournalRecord {
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	rec(sequence, &event.to_string())
}

fn lines(events: impl IntoIterator<Item = Value>) -> Vec<JournalRecord> {
	events
		.into_iter()
		.zip(1..)
		.map(|(event, sequence)| line(sequence, event))
		.collect()
}

fn ingest(app: &App, records: impl IntoIterator<Item = JournalRecord>) {
	for record in records {
		app.store
			.lock()
			.unwrap()
			.ingest(batch(vec![record]))
			.unwrap();
	}
}

fn evidence(sequence: u64) -> Value {
	json!({"sequence":sequence.to_string(),"observed_at":format!("2026-01-01T00:{sequence:02}:00Z")})
}

fn fine(faction: &str, credits: u64) -> Value {
	json!({"event":"CommitCrime","CrimeType":"dockingMajorTresspass","Faction":faction,"Fine":credits})
}

/// A new commander, crimes of both shapes, a payment through a broker, a
/// confirmation, a payoff and a death with one more fine after it.
fn records() -> Vec<JournalRecord> {
	lines([
		json!({"event":"NewCommander","Name":"Synthetic"}),
		fine(RED, 400),
		fine(BLUE, 100),
		json!({"event":"PayFines","Amount":500,"AllFines":false,"Faction":RED,"ShipID":1,"BrokerPercentage":25.0}),
		json!({"event":"CommitCrime","CrimeType":"murder","Victim":"Synthetic Victim","Jurisdictions":[
			{"Type":"Faction","Name":RED,"FactionID":u64::MAX,"Bounty":5000,"Confirmed":false,"Hostile":true},
			{"Type":"Power","Name":POWER,"PowerID":200,"Bounty":300,"Confirmed":true,"Hostile":true}]}),
		json!({"event":"CrimeConfirm","Jurisdictions":[
			{"Type":"Faction","Name":RED,"FactionID":u64::MAX,"ConfirmedBounty":5000,"ConfirmedFine":0}]}),
		json!({"event":"CrimeBountyPayoff","WasGlobalPayoff":0,"MaxTierPaidOff":2,"Jurisdictions":[
			{"Type":"Power","Name":POWER,"PowerID":200,"CrimeTier":2,"Bounty":300,"Fine":0}]}),
		json!({"event":"Died"}),
		json!({"event":"Resurrect","Option":"rebuy","Cost":1,"Bankrupt":false}),
		fine(RED, 70),
	])
}

#[tokio::test]
async fn debts_state_what_is_owed_to_whom_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest(&app, records());
	let live = router(app.clone());
	let (status, debts) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(debts["schema_version"], 1);
	assert_eq!(debts["standing"], "owes");
	assert_eq!(
		debts["fines"],
		json!({
			"standing":"owes", "jurisdictions":2, "credits":170, "known_credits":170,
			"credits_are_estimated":false, "jurisdictions_with_unknown_credits":0,
			"unconfirmed":null,
			"settled_by":{"event":"NewCommander","sequence":"1","observed_at":"2026-01-01T00:01:00Z"},
			"unmatched_payments":null, "may_be_outdated":true, "reasons":["uncertain_death"],
		})
	);
	// The only bounty is older than the death, which may have demanded it.
	assert_eq!(debts["bounties"]["standing"], "may_owe");
	assert_eq!(debts["bounties"]["credits"], 5000);
	assert_eq!(
		debts["last_death"],
		json!({"event":"Resurrect","sequence":"9","observed_at":"2026-01-01T00:09:00Z","respawn_option":"rebuy"})
	);
	assert_eq!(debts["page"]["total"], 3);
	assert_eq!(
		debts["page"]["rows"][0],
		json!({
			"type":"bounty", "jurisdiction":"faction", "name":RED, "display_name":null,
			"id":u64::MAX.to_string(), "confirmed":true, "credits":5000, "known_credits":5000,
			"credits_are_estimated":false, "crimes":1, "latest_crime":evidence(5),
			"latest_payment":null, "death_since":evidence(9),
		})
	);
	assert_eq!(
		debts["coverage"],
		json!({
			"processed_through":"10", "received_through":"10", "transport_gap":false,
			"debts_may_be_outdated":true,
			"omitted":{"debts":0,"invalid_events":0,"unreadable_lines":0},
		})
	);
	assert_eq!(
		debts["limits"],
		json!({"page_rows":50,"debt_rows":1024,"crimes_per_debt":50})
	);
	let (_, crimes) = read(&live, "?view=crimes").await;
	assert_eq!(crimes["page"]["total"], 3);
	assert_eq!(
		crimes["page"]["rows"][0],
		json!({
			"type":"fine", "jurisdiction":"faction", "name":RED, "display_name":null,
			"crime":"dockingMajorTresspass", "credits":70, "confirmed":true,
			"committed":evidence(10), "confirmed_by":null, "may_be_paid":false,
		})
	);
	assert_eq!(crimes["page"]["rows"][1]["crime"], "murder");
	assert_eq!(crimes["page"]["rows"][1]["confirmed_by"], evidence(6));
	assert_eq!(crimes["page"]["rows"][1]["may_be_paid"], true);
	assert_eq!(crimes["page"]["rows"][2]["name"], BLUE);
	assert!(!crimes.to_string().contains("Synthetic Victim"));

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, debts);
	assert_eq!(read(&rebuilt, "?view=crimes").await.1, crimes);
}

#[tokio::test]
async fn debts_page_within_bounds_and_refuse_bad_queries() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = router(app.clone());
	// An empty journal must not read as a clean record.
	let (_, empty) = read(&router, "").await;
	assert_eq!(empty["standing"], "no_known_debt");
	for kind in ["bounties", "fines"] {
		assert_eq!(empty[kind]["credits"], Value::Null, "{kind}");
		assert_eq!(empty[kind]["reasons"], json!(["start_unknown"]), "{kind}");
	}
	ingest(
		&app,
		lines((1..=55).map(|n| fine(&format!("Synthetic {n:02}"), n))),
	);
	let (_, first) = read(&router, "").await;
	assert_eq!(first["page"]["rows"].as_array().unwrap().len(), 20);
	assert_eq!(first["page"]["rows"][0]["credits"], 55);
	assert_eq!(first["page"]["next_offset"], 20);
	assert_eq!(first["fines"]["credits"], 1540);
	let (_, last) = read(&router, "?view=crimes&offset=50&limit=50").await;
	assert_eq!(last["page"]["rows"].as_array().unwrap().len(), 5);
	assert_eq!(last["page"]["next_offset"], Value::Null);
	let (status, beyond) = read(&router, &format!("?offset={}", usize::MAX)).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(beyond["page"]["rows"], json!([]));
	for invalid in [
		"?limit=0",
		"?limit=51",
		"?limit=-1",
		"?offset=-1",
		"?view=paid",
		"?faction=Synthetic",
	] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_crime_debts_query", "{invalid}");
	}
}

#[tokio::test]
async fn missing_records_mark_the_answer_until_a_reset_and_replay_alike() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let live = router(app.clone());
	ingest(
		&app,
		lines([json!({"event":"NewCommander","Name":"Synthetic"})]),
	);
	let (_, clean) = read(&live, "").await;
	assert_eq!(clean["standing"], "clean");
	assert_eq!(clean["fines"]["credits"], 0);
	assert_eq!(clean["coverage"]["debts_may_be_outdated"], false);
	// Record 2 never arrived, so record 3 waits.
	ingest(&app, [line(3, fine(RED, 5))]);
	let (_, gap) = read(&live, "").await;
	assert_eq!(gap["standing"], "no_known_debt");
	assert_eq!(gap["fines"]["credits"], Value::Null);
	assert_eq!(gap["fines"]["reasons"], json!(["transport_gap"]));
	// It was torn. It may have been a payment.
	ingest(&app, [rec(2, r#"{"event":"PayFin"#)]);
	ingest(
		&app,
		[line(
			4,
			json!({"event":"CommitCrime","CrimeType":"assault","Faction":BLUE,"Bounty":-1}),
		)],
	);
	let (_, torn) = read(&live, "").await;
	assert_eq!(torn["fines"]["credits"], 5);
	assert_eq!(torn["fines"]["reasons"], json!(["unreadable_line"]));
	assert_eq!(torn["bounties"]["credits"], Value::Null);
	assert_eq!(torn["bounties"]["known_credits"], Value::Null);
	assert_eq!(
		torn["bounties"]["reasons"],
		json!(["unreadable_line", "malformed_event"])
	);
	assert_eq!(torn["page"]["rows"][0]["credits"], Value::Null);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(torn["coverage"]["omitted"]["invalid_events"], 1);
	drop((live, app));
	let app = query_test_app(&temp);
	let live = router(app.clone());
	assert_eq!(read(&live, "").await.1, torn);

	ingest(
		&app,
		[line(
			5,
			json!({"event":"ClearSavedGame","Name":"Synthetic"}),
		)],
	);
	let (_, reset) = read(&live, "").await;
	assert_eq!(reset["standing"], "clean");
	assert_eq!(reset["page"]["total"], 0);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 6;
	assert_eq!(read(&live, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn records_that_wait_leave_no_clean_record() {
	let mut debts = edd_commander_state::crime_debts::CrimeDebts::default();
	debts.apply(&json!({"event":"NewCommander"}), 1);
	for (received, standing, reasons) in [
		(1, "clean", json!([])),
		(2, "no_known_debt", json!(["events_not_yet_processed"])),
	] {
		let position = crate::read_models::Position::at(1, received, false);
		let view = crate::crime_debts::view(&debts, &CrimeDebtsQuery::default(), position).unwrap();
		assert_eq!(view["standing"], standing);
		assert_eq!(view["fines"]["reasons"], reasons);
	}
}
