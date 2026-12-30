//! The private trades read, from synthetic journals only. Requests go to the
//! router in process; nothing listens or connects.
use crate::application::App;
use crate::routes::router;
use crate::tests::{Temp, batch, query_test_app, read_private, rec};
use axum::http::StatusCode;
use edd_domain::query::TradesQuery;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};

async fn read(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/trades{query}")).await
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

fn buy(commodity: &str, units: u64, price: u64) -> Value {
	json!({"event":"MarketBuy","MarketID":u64::MAX,"Type":commodity,"Count":units,"BuyPrice":price,"TotalCost":units * price})
}

fn sell(commodity: &str, units: u64, price: u64, paid: u64) -> Value {
	json!({"event":"MarketSell","MarketID":u64::MAX,"Type":commodity,"Count":units,"SellPrice":price,"TotalSale":units * price,"AvgPricePaid":paid})
}

/// Two purchases at different prices, a partial sale, a stolen unit sold on the
/// black market, and one mined unit.
fn records() -> Vec<JournalRecord> {
	let mut fenced = sell("tea", 1, 90, 0);
	fenced["StolenGoods"] = json!(true);
	fenced["BlackMarket"] = json!(true);
	let mut gold = buy("gold", 10, 100);
	gold["Type_Localised"] = json!("Gold");
	lines([
		json!({"event":"NewCommander","Name":"Synthetic"}),
		json!({"event":"Docked","StationName":"Synthetic Hub","StarSystem":"Synthetic","MarketID":u64::MAX}),
		gold,
		buy("gold", 10, 200),
		sell("gold", 5, 400, 150),
		json!({"event":"CollectCargo","Type":"tea","Stolen":true}),
		fenced,
		json!({"event":"MiningRefined","Type":"$silver_name;"}),
	])
}

#[tokio::test]
async fn trades_state_the_profit_and_the_cost_aboard_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest(&app, records());
	let live = router(app.clone());
	let (status, trades) = read(&live, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(trades["schema_version"], 1);
	assert_eq!(
		trades["trades"],
		json!({
			"from":null, "to":null,
			"sales":{
				"sales":2, "units":6, "credits":2090, "cost":750, "profit":1340, "known_profit":1340,
				"sales_with_unknown_profit":0, "sales_without_price_paid":1,
				"credits_without_price_paid":90, "stolen_sales":1, "black_market_sales":1,
			},
			"purchases":{"purchases":2, "units":20, "credits":3000},
			"may_be_outdated":false, "reasons":[],
		})
	);
	assert_eq!(
		trades["cargo"],
		json!({
			"rows":2, "units":16, "cost":null, "known_cost":2250, "cost_is_estimated":false,
			"rows_with_unknown_cost":1,
			"settled_by":{"event":"NewCommander","sequence":"1","observed_at":"2026-01-01T00:01:00Z"},
			"latest_count":null, "may_be_outdated":false, "reasons":[],
		})
	);
	assert_eq!(trades["page"]["total"], 4);
	assert_eq!(
		trades["page"]["rows"][1],
		json!({
			"type":"sale", "commodity":"gold", "commodity_name":null, "units":5, "price":400,
			"credits":2000, "average_price_paid":150, "cost":750, "profit":1250,
			"without_price_paid":false, "stolen":false, "illegal":false, "black_market":false,
			"market_id":u64::MAX.to_string(), "station_name":"Synthetic Hub",
			"star_system":"Synthetic", "sequence":"5", "observed_at":"2026-01-01T00:05:00Z",
		})
	);
	assert_eq!(
		trades["page"]["rows"][3],
		json!({
			"type":"purchase", "commodity":"gold", "commodity_name":"Gold", "units":10, "price":100,
			"credits":1000, "market_id":u64::MAX.to_string(), "station_name":"Synthetic Hub",
			"star_system":"Synthetic", "sequence":"3", "observed_at":"2026-01-01T00:03:00Z",
		})
	);
	assert_eq!(
		trades["coverage"],
		json!({
			"processed_through":"8", "received_through":"8", "transport_gap":false,
			"omitted":{"older_trades":0,"invalid_events":0,"unreadable_lines":0},
		})
	);
	assert_eq!(
		trades["limits"],
		json!({"page_rows":50,"trades":10000,"cargo_rows":1024})
	);
	let (_, cargo) = read(&live, "?view=cargo").await;
	assert_eq!(
		cargo["page"]["rows"],
		json!([
			{
				"commodity":"gold", "commodity_name":"Gold", "stack":"legal", "units":15, "cost":2250,
				"known_cost":2250, "average_price":150, "cost_is_estimated":false, "unpriced":[],
				"first_added":evidence(3), "latest_added":evidence(4),
			},
			{
				"commodity":"silver", "commodity_name":null, "stack":"legal", "units":1, "cost":null,
				"known_cost":null, "average_price":null, "cost_is_estimated":false,
				"unpriced":["mined"], "first_added":evidence(8), "latest_added":evidence(8),
			},
		])
	);

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	assert_eq!(read(&rebuilt, "").await.1, trades);
	assert_eq!(read(&rebuilt, "?view=cargo").await.1, cargo);
}

#[tokio::test]
async fn a_time_range_has_its_own_totals_and_rows() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	ingest(&app, records());
	let router = router(app);
	// 00:04 inclusive, in another time zone, until 00:05 exclusive.
	let (status, bought) = read(
		&router,
		"?from=2026-01-01T01:04:00%2B01:00&to=2026-01-01T00:05:00Z",
	)
	.await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(bought["trades"]["from"], "2026-01-01T01:04:00+01:00");
	assert_eq!(bought["page"]["total"], 1);
	assert_eq!(bought["trades"]["purchases"]["credits"], 2000);
	assert_eq!(bought["trades"]["sales"]["profit"], 0);
	// The cargo is what is aboard now, whatever the range.
	assert_eq!(bought["cargo"]["known_cost"], 2250);
	let (_, sold) = read(&router, "?from=2026-01-01T00:05:00Z&limit=1").await;
	assert_eq!(sold["trades"]["sales"]["profit"], 1340);
	assert_eq!(sold["page"]["rows"].as_array().unwrap().len(), 1);
	assert_eq!(sold["page"]["next_offset"], 1);
}

#[tokio::test]
async fn trades_page_within_bounds_and_refuse_bad_queries() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = router(app.clone());
	// An empty journal must not read as no trade and an empty hold.
	let (_, empty) = read(&router, "").await;
	for (part, key) in [("trades", "sales"), ("trades", "purchases")] {
		assert_eq!(empty[part][key]["credits"], Value::Null, "{key}");
	}
	assert_eq!(empty["trades"]["reasons"], json!(["start_unknown"]));
	assert_eq!(empty["cargo"]["cost"], Value::Null);
	assert_eq!(empty["cargo"]["units"], Value::Null);
	assert_eq!(empty["cargo"]["reasons"], json!(["start_unknown"]));
	ingest(&app, lines((1..=55).map(|n| sell("gold", 1, n, 0))));
	let (_, first) = read(&router, "").await;
	assert_eq!(first["page"]["rows"].as_array().unwrap().len(), 20);
	assert_eq!(first["page"]["rows"][0]["price"], 55);
	assert_eq!(first["page"]["next_offset"], 20);
	assert_eq!(first["trades"]["sales"]["profit"], 1540);
	let (_, last) = read(&router, "?offset=50&limit=50").await;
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
		"?view=sales",
		"?commodity=gold",
		"?from=yesterday",
		"?to=2026-01-01",
		"?from=2026-01-01T00:00:00Z&to=2026-01-01T00:00:00Z",
		"?from=2026-01-02T00:00:00Z&to=2026-01-01T00:00:00Z",
	] {
		let (status, body) = read(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_trades_query", "{invalid}");
	}
}

#[tokio::test]
async fn missing_records_mark_the_answer_until_something_settles_it_and_replay_alike() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let live = router(app.clone());
	ingest(
		&app,
		lines([json!({"event":"NewCommander","Name":"Synthetic"})]),
	);
	let (_, clean) = read(&live, "").await;
	assert_eq!(clean["cargo"]["cost"], 0);
	assert_eq!(clean["trades"]["sales"]["profit"], 0);
	assert_eq!(clean["trades"]["may_be_outdated"], false);
	// Record 2 never arrived, so record 3 waits.
	ingest(&app, [line(3, sell("gold", 4, 200, 100))]);
	let (_, gap) = read(&live, "").await;
	for part in ["trades", "cargo"] {
		assert_eq!(gap[part]["reasons"], json!(["transport_gap"]), "{part}");
	}
	assert_eq!(gap["trades"]["sales"]["profit"], Value::Null);
	assert_eq!(gap["cargo"]["cost"], Value::Null);
	// It was torn. It was the purchase.
	ingest(&app, [rec(2, r#"{"event":"MarketBu"#)]);
	ingest(&app, [line(4, buy("tea", 1, 9))]);
	let (_, torn) = read(&live, "").await;
	assert_eq!(torn["trades"]["sales"]["profit"], 400);
	assert_eq!(torn["trades"]["may_be_outdated"], true);
	assert_eq!(torn["trades"]["sales"]["known_profit"], 400);
	assert_eq!(torn["trades"]["reasons"], json!(["unreadable_line"]));
	assert_eq!(torn["cargo"]["cost"], Value::Null);
	assert_eq!(torn["cargo"]["known_cost"], 9);
	assert_eq!(
		torn["cargo"]["reasons"],
		json!(["unreadable_line", "more_than_known"])
	);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	// The range after it lacks nothing.
	let (_, later) = read(&live, "?from=2026-01-01T00:04:00Z").await;
	assert_eq!(later["trades"]["reasons"], json!([]));
	drop((live, app));
	let app = query_test_app(&temp);
	let live = router(app.clone());
	assert_eq!(read(&live, "").await.1, torn);

	// The hold is empty, so nothing about it is unknown. The trade stays missing.
	ingest(
		&app,
		[line(5, json!({"event":"Cargo","Vessel":"Ship","Count":0}))],
	);
	let (_, settled) = read(&live, "").await;
	assert_eq!(settled["cargo"]["cost"], 0);
	assert_eq!(settled["cargo"]["reasons"], json!([]));
	assert_eq!(settled["cargo"]["settled_by"]["event"], "Cargo");
	assert_eq!(settled["trades"]["reasons"], json!(["unreadable_line"]));

	ingest(
		&app,
		[line(
			6,
			json!({"event":"ClearSavedGame","Name":"Synthetic"}),
		)],
	);
	let (_, reset) = read(&live, "").await;
	assert_eq!(reset["trades"]["reasons"], json!([]));
	assert_eq!(reset["page"]["total"], 0);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 7;
	assert_eq!(read(&live, "").await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn records_that_wait_leave_no_known_zero() {
	let mut trades = edd_commander_state::trades::Trades::default();
	trades.apply(&json!({"event":"NewCommander"}), 1);
	for (received, zero, reasons) in [
		(1, json!(0), json!([])),
		(2, Value::Null, json!(["events_not_yet_processed"])),
	] {
		let position = crate::read_models::Position::at(1, received, false);
		let view = crate::trades::view(&trades, &TradesQuery::default(), position).unwrap();
		assert_eq!(view["trades"]["sales"]["profit"], zero);
		assert_eq!(view["cargo"]["cost"], zero);
		assert_eq!(view["cargo"]["reasons"], reasons);
	}
}
