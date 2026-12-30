//! The private vouchers read, from synthetic journals only. Requests go to the
//! router in process; nothing listens or connects.
use crate::application::App;
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_domain::query::VouchersQuery;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

const RED: &str = "Synthetic Red";
const BLUE: &str = "Synthetic Blue";

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/vouchers{query}")).await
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

fn bounty(rewards: &[(&str, u64)]) -> Value {
	let rows: Vec<_> = rewards
		.iter()
		.map(|(faction, reward)| json!({"Faction":faction,"Reward":reward}))
		.collect();
	let total: u64 = rewards.iter().map(|(_, reward)| reward).sum();
	json!({"event":"Bounty","Rewards":rows,"TotalReward":total})
}

fn bond(faction: &str, reward: u64) -> Value {
	json!({"event":"FactionKillBond","Reward":reward,"AwardingFaction":faction})
}

/// A new commander, awards, a redemption in part, one at a broker, and a lost
/// ship with one more bounty after it.
fn records() -> Vec<JournalRecord> {
	lines([
		json!({"event":"NewCommander","Name":"Synthetic"}),
		json!({"event":"FSDJump","StarSystem":"Synthetic","SystemAddress":1}),
		bounty(&[(RED, 1000), (BLUE, 200)]),
		bond(RED, 4000),
		json!({"event":"RedeemVoucher","Type":"bounty","Amount":400,"Factions":[{"Faction":RED,"Amount":400}]}),
		json!({"event":"RedeemVoucher","Type":"CombatBond","Amount":750,"Faction":RED,"BrokerPercentage":25.0}),
		json!({"event":"Died"}),
		json!({"event":"Resurrect","Option":"rebuy","Cost":1,"Bankrupt":false}),
		bounty(&[(BLUE, 70)]),
	])
}

#[tokio::test]
async fn vouchers_state_what_is_held_and_lost_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest(&app, records());
	let live = router(app.clone());
	let (status, held) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(held["schema_version"], 1);
	assert_eq!(
		held["bounties"],
		json!({
			"factions":1, "credits":70, "known_credits":70, "credits_are_estimated":false,
			"factions_with_unknown_credits":0,
			"settled_by":{"event":"Died","sequence":"7","observed_at":"2026-01-01T00:07:00Z"},
			"redeemed_without_faction":null, "may_be_outdated":false, "reasons":[],
		})
	);
	// Whether the bonds survived is not known, so nothing listed is not zero.
	let bonds = &held["combat_bonds"];
	assert_eq!(bonds["factions"], 0);
	assert_eq!(bonds["credits"], Value::Null);
	assert_eq!(bonds["may_be_outdated"], true);
	assert_eq!(bonds["reasons"], json!(["uncertain_death"]));
	assert_eq!(
		held["page"],
		json!({
			"view":"held", "offset":0, "total":1, "next_offset":null,
			"rows":[{
				"type":"bounty", "faction":BLUE, "faction_name":null, "credits":70,
				"known_credits":70, "credits_are_estimated":false, "first_award":evidence(9),
				"latest_award":evidence(9), "latest_redemption":null,
			}],
		})
	);
	assert_eq!(
		held["last_death"],
		json!({"evidence":evidence(7),"vehicle":"ship","rule":"bounties_lost"})
	);
	assert_eq!(
		held["coverage"],
		json!({
			"processed_through":"9", "received_through":"9", "transport_gap":false,
			"vouchers_may_be_outdated":true,
			"omitted":{"awards":0,"older_losses":0,"invalid_events":0,"unreadable_lines":0},
		})
	);
	assert_eq!(
		held["limits"],
		json!({"page_rows":50,"held_rows":1024,"losses":32,"lost_rows":2048})
	);
	let (_, lost) = read(&live, "?view=lost").await;
	let rows: Vec<_> = lost["page"]["rows"]
		.as_array()
		.unwrap()
		.iter()
		.map(|row| {
			json!([
				row["type"],
				row["faction"],
				row["credits"],
				row["loss_is_certain"]
			])
		})
		.collect();
	assert_eq!(
		json!(rows),
		json!([
			["bounty", BLUE, 200, true],
			["bounty", RED, 600, true],
			["combat_bond", RED, 3000, false],
		])
	);
	let bond = &lost["page"]["rows"][2];
	assert_eq!(bond["lost"], evidence(7));
	assert_eq!(bond["credits_are_estimated"], true);
	assert_eq!(bond["latest_redemption"], evidence(6));
	assert_eq!(bond["redeemed_later"], Value::Null);

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, held);
	assert_eq!(read(&rebuilt, "?view=lost").await.1, lost);
}

#[tokio::test]
async fn vouchers_page_within_bounds_and_refuse_bad_queries() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = router(app.clone());
	// An empty journal must not read as a commander without vouchers.
	let (_, empty) = read(&router, "").await;
	for kind in ["bounties", "combat_bonds"] {
		assert_eq!(empty[kind]["credits"], Value::Null, "{kind}");
		assert_eq!(empty[kind]["known_credits"], Value::Null, "{kind}");
		assert_eq!(empty[kind]["reasons"], json!(["start_unknown"]), "{kind}");
	}
	let factions: Vec<_> = (1..=60).map(|n| (format!("Synthetic {n:02}"), n)).collect();
	let rewards: Vec<_> = factions
		.iter()
		.map(|(name, n)| (name.as_str(), *n))
		.collect();
	ingest(&app, lines([bounty(&rewards)]));
	let (_, first) = read(&router, "").await;
	assert_eq!(first["page"]["rows"].as_array().unwrap().len(), 20);
	assert_eq!(first["page"]["rows"][0]["credits"], 60);
	assert_eq!(first["page"]["next_offset"], 20);
	assert_eq!(first["bounties"]["credits"], 1830);
	let (_, last) = read(&router, "?offset=50&limit=50").await;
	assert_eq!(last["page"]["rows"].as_array().unwrap().len(), 10);
	assert_eq!(last["page"]["next_offset"], Value::Null);
	let (status, beyond) = read(&router, &format!("?offset={}", usize::MAX)).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(beyond["page"]["rows"], json!([]));
	for invalid in [
		"?limit=0",
		"?limit=51",
		"?limit=-1",
		"?offset=-1",
		"?view=redeemed",
		"?faction=Synthetic",
	] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_vouchers_query", "{invalid}");
	}
}

#[tokio::test]
async fn missing_records_mark_the_answer_until_a_reset_and_replay_alike() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let live = router(app.clone());
	ingest(
		&app,
		lines([
			json!({"event":"NewCommander","Name":"Synthetic"}),
			bounty(&[(RED, 100)]),
		]),
	);
	let (_, settled) = read(&live, "").await;
	assert_eq!(settled["coverage"]["vouchers_may_be_outdated"], false);
	assert_eq!(settled["combat_bonds"]["credits"], 0);
	// Record 3 never arrived, so record 4 waits.
	ingest(&app, [line(4, bond(RED, 5))]);
	let (_, gap) = read(&live, "").await;
	assert_eq!(gap["bounties"]["reasons"], json!(["transport_gap"]));
	assert_eq!(gap["bounties"]["credits"], 100);
	assert_eq!(gap["combat_bonds"]["credits"], Value::Null);
	assert_eq!(gap["coverage"]["vouchers_may_be_outdated"], true);
	// It was torn. It may have been a redemption.
	ingest(&app, [rec(3, r#"{"event":"RedeemVouch"#)]);
	ingest(
		&app,
		[line(
			5,
			json!({"event":"Bounty","Rewards":[{"Faction":BLUE}]}),
		)],
	);
	let (_, torn) = read(&live, "").await;
	assert_eq!(
		torn["bounties"]["reasons"],
		json!(["unreadable_line", "malformed_event"])
	);
	assert_eq!(torn["combat_bonds"]["reasons"], json!(["unreadable_line"]));
	assert_eq!(torn["bounties"]["credits"], Value::Null);
	assert_eq!(torn["bounties"]["known_credits"], 100);
	assert_eq!(torn["page"]["rows"][1]["credits"], Value::Null);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(torn["coverage"]["omitted"]["invalid_events"], 1);
	drop((live, app));
	let app = query_test_app(&temp);
	let live = router(app.clone());
	assert_eq!(read(&live, "").await.1, torn);

	ingest(
		&app,
		[line(
			6,
			json!({"event":"ClearSavedGame","Name":"Synthetic"}),
		)],
	);
	let (_, reset) = read(&live, "").await;
	assert_eq!(reset["coverage"]["vouchers_may_be_outdated"], false);
	assert_eq!(reset["bounties"]["credits"], 0);
	assert_eq!(reset["page"]["total"], 0);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 7;
	assert_eq!(read(&live, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn records_that_wait_leave_no_certain_zero() {
	let mut vouchers = edd_commander_state::vouchers::Vouchers::default();
	vouchers.apply(&json!({"event":"NewCommander"}), 1);
	for (received, credits, reasons) in [
		(1, json!(0), json!([])),
		(2, Value::Null, json!(["events_not_yet_processed"])),
	] {
		let position = crate::read_models::Position::at(1, received, false);
		let view = crate::vouchers::view(&vouchers, &VouchersQuery::default(), position).unwrap();
		assert_eq!(view["bounties"]["credits"], credits);
		assert_eq!(view["bounties"]["reasons"], reasons);
	}
}
