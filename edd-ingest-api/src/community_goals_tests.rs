//! The private community goals read, from synthetic journals only. Requests go
//! to the router in process; nothing listens or connects.
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/community-goals{query}")).await
}

fn line(sequence: u64, mut event: Value) -> JournalRecord {
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	rec(sequence, &event.to_string())
}

/// A goal with a far deadline that reached its first tier.
fn research() -> Value {
	json!({
		"CGID":726, "Title":"Synthetic Research Initiative", "SystemName":"Synthetic A",
		"MarketName":"Synthetic Port", "Expiry":"2099-01-20T06:00:00Z", "IsComplete":false,
		"CurrentTotal":120_000, "PlayerContribution":1_500, "NumContributors":800,
		"TopRankSize":10, "PlayerInTopRank":false, "TierReached":"Tier 1",
		"PlayerPercentileBand":50, "Bonus":200_000,
		"TopTier":{"Name":"Tier 5","Bonus":"Synthetic bonus"},
	})
}

/// A goal whose deadline has passed, with no tier yet.
fn haulage() -> Value {
	json!({
		"CGID":800, "Title":"Synthetic Haulage", "SystemName":"Synthetic B",
		"MarketName":"Synthetic Dock", "Expiry":"2026-01-10T12:00:00Z", "IsComplete":false,
		"CurrentTotal":5_000, "PlayerContribution":0, "NumContributors":40,
		"PlayerPercentileBand":100, "TopTier":{"Name":"Tier 3","Bonus":""},
	})
}

fn list(goals: &[Value]) -> Value {
	json!({"event":"CommunityGoal","CurrentGoals":goals})
}

/// Two goals, a join without a contribution, and a discard.
fn records() -> Vec<JournalRecord> {
	[
		list(&[research(), haulage()]),
		json!({"event":"CommunityGoalJoin","CGID":900,"Name":"Synthetic Third","System":"Synthetic C"}),
		json!({"event":"CommunityGoalDiscard","CGID":800,"Name":"Synthetic Haulage","System":"Synthetic B"}),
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

fn ids(rows: &Value) -> Vec<&str> {
	rows.as_array()
		.unwrap()
		.iter()
		.map(|row| row["cgid"].as_str().unwrap())
		.collect()
}

/// `as_of` is the server's clock, so it differs between reads.
fn without_clock(mut body: Value) -> Value {
	body.as_object_mut().unwrap().remove("as_of");
	body
}

#[tokio::test]
async fn goals_report_each_number_with_its_list_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(&app, records());
	let live = router(app.clone());
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before["schema_version"], 1);
	assert!(before["as_of"].is_string());
	// By deadline; the join without a list has no deadline and comes last.
	assert_eq!(ids(&before["joined"]), ["726", "900"]);
	let list_source =
		json!({"event":"CommunityGoal","sequence":"1","observed_at":"2026-01-01T00:01:00Z"});
	assert_eq!(
		before["joined"][0],
		json!({
			"cgid":"726", "status":"joined", "title":"Synthetic Research Initiative",
			"system":"Synthetic A", "market":"Synthetic Port", "expiry":"2099-01-20T06:00:00Z",
			"is_complete":false, "current_total":120_000, "player_contribution":1_500,
			"contributors":800, "percentile_band":50, "top_rank_size":10,
			"player_in_top_rank":false, "tier_reached":"Tier 1", "bonus":200_000,
			"top_tier":{"name":"Tier 5","bonus":"Synthetic bonus"},
			"listed":list_source, "joined":null, "ended":null, "reward":null,
			"unreadable_fields":[], "past_deadline":false, "end_may_be_missed":false,
		})
	);
	// Joined without a contribution: unknown, not zero.
	let third = &before["joined"][1];
	assert_eq!(third["title"], "Synthetic Third");
	assert_eq!(third["player_contribution"], Value::Null);
	assert_eq!(third["listed"], Value::Null);
	assert_eq!(third["past_deadline"], Value::Null);
	assert_eq!(third["joined"]["sequence"], "2");
	// Discarded: the last numbers stay, with the list that gave them.
	assert_eq!(ids(&before["ended"]), ["800"]);
	let discarded = &before["ended"][0];
	assert_eq!(discarded["status"], "discarded");
	assert_eq!(discarded["player_contribution"], 0);
	assert_eq!(discarded["tier_reached"], Value::Null);
	assert_eq!(discarded["listed"], list_source);
	assert_eq!(discarded["ended"]["event"], "CommunityGoalDiscard");
	assert_eq!(discarded["past_deadline"], true);
	assert_eq!(before["last_list"], list_source);
	let coverage = &before["coverage"];
	assert_eq!(coverage["processed_through"], "3");
	assert_eq!(coverage["received_through"], "3");
	assert_eq!(coverage["transport_gap"], false);
	assert_eq!(coverage["may_be_outdated"], false);
	assert_eq!(
		coverage["omitted"],
		json!({"invalid_events":0,"unreadable_lines":0,"ended_dropped":0})
	);
	assert_eq!(
		before["limits"],
		json!({"joined_goals":16,"ended_goals":32,"text_bytes":256})
	);

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	let (status, after) = read(&rebuilt, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(without_clock(after), without_clock(before));
}

#[tokio::test]
async fn goals_require_the_reader_credential_and_refuse_queries() {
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
		let mut request = Request::get("/v1/commander/community-goals");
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
	for invalid in ["?cgid=726", "?", "?limit=1"] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_community_goals_query", "{invalid}");
	}
	// An empty journal states nothing: no goals, and the answer is unknown.
	let (status, empty) = read(&router, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(empty["joined"], json!([]));
	assert_eq!(empty["ended"], json!([]));
	assert_eq!(empty["last_list"], Value::Null);
	assert_eq!(empty["coverage"]["may_be_outdated"], true);
}

#[tokio::test]
async fn missing_and_malformed_records_mark_the_answer_until_a_list_settles_it() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| ingest_all(&app, vec![record]);
	let router = router(app.clone());
	for record in records() {
		ingest(record);
	}
	// Record 4 never arrived, so record 5 waits.
	ingest(line(
		5,
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":5_000_000}),
	));
	let (_, gap) = read(&router, "").await;
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["may_be_outdated"], true);
	assert_eq!(ids(&gap["joined"]), ["726", "900"]);
	// It was torn. The reward ends the goal but settles nothing.
	ingest(rec(4, r#"{"event":"CommunityGo"#));
	let (_, torn) = read(&router, "").await;
	let coverage = &torn["coverage"];
	assert_eq!(coverage["transport_gap"], false);
	assert_eq!(coverage["omitted"]["unreadable_lines"], 1);
	assert_eq!(coverage["may_be_outdated"], true);
	assert_eq!(ids(&torn["joined"]), ["900"]);
	assert_eq!(ids(&torn["ended"]), ["726", "800"]);
	let rewarded = &torn["ended"][0];
	assert_eq!(rewarded["status"], "rewarded");
	assert_eq!(rewarded["reward"], 5_000_000);
	assert_eq!(rewarded["player_contribution"], 1_500);
	// A malformed event changes nothing and is counted.
	ingest(line(6, json!({"event":"CommunityGoalReward","CGID":900})));
	let (_, malformed) = read(&router, "").await;
	assert_eq!(malformed["coverage"]["omitted"]["invalid_events"], 1);
	assert_eq!(malformed["joined"], torn["joined"]);
	// A list longer than the bound is refused as a whole.
	let long: Vec<Value> = (1..=17).map(|id| json!({"CGID":id})).collect();
	ingest(line(7, list(&long)));
	let (_, refused) = read(&router, "").await;
	assert_eq!(refused["coverage"]["omitted"]["invalid_events"], 2);
	assert_eq!(refused["joined"], torn["joined"]);
	// The next list settles it, and leaves out the joined goal it lacks.
	let mut third = json!({"CGID":900,"PlayerContribution":0,"Expiry":"2099-02-01T00:00:00Z"});
	third["Title"] = json!("Synthetic Third");
	ingest(line(8, list(&[third])));
	let (_, settled) = read(&router, "").await;
	assert_eq!(settled["coverage"]["may_be_outdated"], false);
	assert_eq!(ids(&settled["joined"]), ["900"]);
	assert_eq!(settled["joined"][0]["player_contribution"], 0);
	assert_eq!(settled["last_list"]["sequence"], "8");
	ingest(line(9, list(&[])));
	let (_, left_out) = read(&router, "").await;
	assert_eq!(ids(&left_out["ended"]), ["900", "726", "800"]);
	assert_eq!(left_out["ended"][0]["status"], "not_listed");

	// Another commander has no goals yet.
	ingest(line(10, json!({"event":"NewCommander","Name":"Synthetic"})));
	let (_, reset) = read(&router, "").await;
	assert_eq!(reset["joined"], json!([]));
	assert_eq!(reset["ended"], json!([]));
	assert_eq!(reset["coverage"]["omitted"]["unreadable_lines"], 0);
	assert_eq!(reset["coverage"]["may_be_outdated"], true);
	ingest(line(11, list(&[research()])));
	ingest(line(
		12,
		json!({"event":"ClearSavedGame","Name":"Synthetic"}),
	));
	assert_eq!(read(&router, "").await.1["joined"], json!([]));
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 13;
	assert_eq!(read(&router, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn rejoining_drops_old_numbers_and_only_a_readable_list_settles_coverage() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(&app, records());
	let router = router(app.clone());
	ingest_all(
		&app,
		vec![line(4, json!({"event":"CommunityGoalJoin","CGID":800}))],
	);
	let (_, again) = read(&router, "").await;
	assert_eq!(ids(&again["joined"]), ["726", "800", "900"]);
	let reopened = &again["joined"][1];
	assert!(reopened["listed"].is_null());
	assert!(reopened["player_contribution"].is_null());
	let mut bad = haulage();
	bad["PlayerContribution"] = json!("unknown");
	ingest_all(&app, vec![line(5, list(&[bad]))]);
	let (_, partial) = read(&router, "").await;
	assert_eq!(partial["coverage"]["may_be_outdated"], true);
	assert_eq!(
		partial["joined"][0]["unreadable_fields"],
		json!(["PlayerContribution"])
	);
	ingest_all(&app, vec![line(6, list(&[haulage()]))]);
	let (_, current) = read(&router, "").await;
	assert_eq!(current["coverage"]["may_be_outdated"], false);
	assert_eq!(current["joined"][0]["player_contribution"], 0);
}

#[tokio::test]
async fn a_new_list_cannot_clear_an_ended_goals_missing_reward_warning() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(
		&app,
		vec![
			line(1, list(&[research()])),
			rec(2, r#"{"event":"CommunityGoalRewa"#),
			line(3, list(&[])),
		],
	);
	let (status, body) = read(&router(app), "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(body["coverage"]["may_be_outdated"], false);
	let ended = &body["ended"][0];
	assert_eq!(ended["status"], "not_listed");
	assert_eq!(ended["end_may_be_missed"], true);
	assert!(ended["reward"].is_null());
}

#[tokio::test]
async fn goals_replay_a_late_torn_record_like_incremental_ingest() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest_all(
		&app,
		records()
			.into_iter()
			.chain([
				line(
					5,
					json!({"event":"CommunityGoalReward","CGID":726,"Reward":10}),
				),
				rec(4, r#"{"event":"CommunityGo"#),
			])
			.collect(),
	);
	let live = router(app);
	let (status, before) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(before["ended"][0]["reward"], 10);
	drop(live);
	let rebuilt = router(query_test_app(&temp));
	let (status, after) = read(&rebuilt, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(without_clock(after), without_clock(before));
}

#[test]
fn goals_mark_processing_lag_even_without_a_transport_gap() {
	let mut goals = edd_commander_state::community_goals::CommunityGoals::default();
	goals.apply(
		&json!({"event":"CommunityGoal","CurrentGoals":[{"CGID":1}]}),
		1,
	);
	let now = chrono::Utc::now();
	for (received, pending) in [(2, true), (1, false)] {
		let view = crate::community_goals::view(
			&goals,
			now,
			crate::read_models::Position::at(1, received, false),
		);
		assert_eq!(view["coverage"]["transport_gap"], false);
		assert_eq!(view["coverage"]["may_be_outdated"], pending);
		// Unknown times stay unknown.
		assert_eq!(view["last_list"]["observed_at"], Value::Null);
	}
}
