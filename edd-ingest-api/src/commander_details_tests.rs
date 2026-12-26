//! The wealth, faction and engineer reads, from synthetic journals only.
//! Requests go to the router in process; nothing listens or connects.
use crate::read_models::Position;
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use serde_json::{Value, json};

fn ingest(app: &crate::application::App, events: impl IntoIterator<Item = Value>, first: u64) {
	for (mut event, sequence) in events.into_iter().zip(first..) {
		event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
		let record = rec(sequence, &event.to_string());
		app.store
			.lock()
			.unwrap()
			.ingest(batch(vec![record]))
			.unwrap();
	}
}

async fn read(router: &axum::Router, path: &str) -> Value {
	let (status, view) = read_private(router, &format!("/v1/commander/{path}")).await;
	assert_eq!(status, StatusCode::OK, "{path}: {view}");
	view
}

#[tokio::test]
async fn the_reads_page_their_rows_and_rebuild_after_a_restart() {
	const PLAYER_ID: &str = "F0000000";
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest(
		&app,
		[
			json!({"event":"LoadGame","Commander":"Synthetic","FID":PLAYER_ID,"Credits":10,"Loan":0}),
			json!({"event":"Statistics","Bank_Account":{"Current_Wealth":100}}),
			json!({"event":"LoadGame","Commander":"Synthetic","FID":PLAYER_ID,"Credits":0}),
			json!({"event":"EngineerProgress","Engineers":[{"Engineer":"One","EngineerID":7,"Progress":"Unlocked","Rank":5}]}),
			json!({"event":"Location","StarSystem":"Synthetic","SystemAddress":1,"Factions":[
				{"Name":"First","MyReputation":-41.5},{"Name":"Second","MyReputation":0.0}]}),
			json!({"event":"FSDJump","StarSystem":"Other","SystemAddress":2,"Factions":[{"Name":"First","MyReputation":4.0}]}),
		],
		1,
	);
	let live = router(app.clone());
	let source = |event: &str, sequence: u64| {
		json!({"event":event,"sequence":sequence.to_string(),
			"observed_at":format!("2026-01-01T00:{sequence:02}:00Z")})
	};

	let wealth = read(&live, "wealth").await;
	assert_eq!(
		wealth["page"]["rows"],
		json!([
			{"credits":0,"loan":null,"credits_source":source("LoadGame",3),"current_wealth":null,"wealth_source":null},
			{"credits":10,"loan":0,"credits_source":source("LoadGame",1),"current_wealth":100,"wealth_source":source("Statistics",2)},
		])
	);
	assert_eq!(wealth["coverage"]["starts_may_be_missing"], false);
	assert!(!wealth.to_string().contains(PLAYER_ID));
	let newest = read(&live, "wealth?limit=1").await;
	assert_eq!(newest["page"]["next_offset"], 1);

	let factions = read(&live, "factions").await;
	assert_eq!(
		factions["page"]["rows"],
		json!([
			{"faction":"First","reputation":4.0,"standing":"cordial","star_system":"Other",
				"changed":source("FSDJump",6),"reported":source("FSDJump",6)},
			{"faction":"Second","reputation":0.0,"standing":"neutral","star_system":"Synthetic",
				"changed":source("Location",5),"reported":source("Location",5)},
		])
	);
	let second = read(&live, "factions?offset=1&limit=1").await;
	assert_eq!(second["page"]["rows"][0]["faction"], "Second");

	let engineers = read(&live, "engineers").await;
	assert_eq!(
		engineers["engineers"],
		json!([{"name":"One","engineer_id":7,"progress":"Unlocked","grade":5,"next_grade_percent":null,
			"source":source("EngineerProgress",4),"unreadable_fields":[]}])
	);
	assert_eq!(engineers["coverage"]["may_be_outdated"], false);

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	for (path, before) in [
		("wealth", wealth),
		("factions", factions),
		("engineers", engineers),
	] {
		assert_eq!(read(&rebuilt, path).await, before, "{path}");
	}
}

#[tokio::test]
async fn nothing_captured_is_unknown_and_bad_queries_are_refused() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = router(app.clone());
	let engineers = read(&router, "engineers").await;
	assert_eq!(engineers["engineers"], json!([]));
	assert!(engineers["last_listed"].is_null());
	assert_eq!(engineers["coverage"]["may_be_outdated"], true);
	for (path, code) in [
		("wealth?limit=0", "invalid_wealth_query"),
		("wealth?limit=251", "invalid_wealth_query"),
		("wealth?since=1", "invalid_wealth_query"),
		("factions?limit=101", "invalid_factions_query"),
		("factions?name=x", "invalid_factions_query"),
		("engineers?limit=1", "invalid_engineers_query"),
	] {
		let (status, body) = read_private(&router, &format!("/v1/commander/{path}")).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
		assert_eq!(body["error"], code, "{path}");
	}

	// A malformed record may have held a statement of any of the three.
	ingest(
		&app,
		[
			json!({"event":"LoadGame","Commander":"Synthetic","Credits":"many"}),
			json!({"event":"Location","StarSystem":"Synthetic","SystemAddress":1,"Factions":"none"}),
			json!({"event":"EngineerProgress","Engineers":"none"}),
		],
		1,
	);
	assert_eq!(
		read(&router, "wealth").await["coverage"]["starts_may_be_missing"],
		true
	);
	assert_eq!(
		read(&router, "factions").await["coverage"]["reports_may_be_missing"],
		true
	);
	assert_eq!(
		read(&router, "engineers").await["coverage"]["omitted"]["invalid_events"],
		1
	);
}

#[test]
fn records_that_wait_behind_a_gap_mark_every_answer() {
	use edd_commander::commander_profile::Profile;
	use edd_commander::engineers::Engineers;
	use edd_commander::faction_reputation::FactionReputation;
	use edd_domain::query::{FactionReputationQuery, WealthQuery};

	let mut engineers = Engineers::default();
	engineers.apply(&json!({"event":"EngineerProgress","Engineers":[]}), 1);
	for (position, behind) in [
		(Position::at(1, 1, false), false),
		(Position::at(1, 1, true), true),
		(Position::at(1, 2, false), true),
	] {
		let wealth = crate::wealth::view(&Profile::default(), &WealthQuery::default(), position);
		let factions = crate::faction_reputation::view(
			&FactionReputation::default(),
			&FactionReputationQuery::default(),
			position,
		);
		let engineers = crate::engineers::view(&engineers, position);
		assert_eq!(
			[
				&wealth.unwrap()["coverage"]["starts_may_be_missing"],
				&factions.unwrap()["coverage"]["reports_may_be_missing"],
				&engineers["coverage"]["may_be_outdated"],
			],
			[behind; 3]
		);
	}
}
