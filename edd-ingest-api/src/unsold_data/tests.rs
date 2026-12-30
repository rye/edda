//! Synthetic sales only, read through the query string, the window and the view.
use super::*;
use axum::extract::Query as UriQuery;
use edd_commander_state::unsold_data::Limits;

const NOW_MS: i64 = 1_798_761_600_000; // 2027-01-01T00:00:00Z

fn query(query: &str) -> Query {
	let uri = format!("http://synthetic/v1/commander/unsold-data?{query}")
		.parse()
		.unwrap();
	UriQuery::<Query>::try_from_uri(&uri).unwrap().0
}

fn exploration(at: &str, total_earnings: Option<u64>) -> Value {
	json!({"timestamp":at,"event":"MultiSellExplorationData",
		"Discovered":[{"SystemName":"Synthetic Alpha","NumBodies":3}],
		"BaseValue":900_000,"Bonus":100_000,"TotalEarnings":total_earnings})
}

fn organic(at: &str, value: u64, bonus: u64) -> Value {
	json!({"timestamp":at,"event":"SellOrganicData","MarketID":1,
		"BioData":[{"Genus":"$Codex_Ent_Bacterial_Genus_Name;","Species":"$Codex_Ent_Bacterial_01_Name;",
			"Value":value,"Bonus":bonus}]})
}

fn reduce(limits: Limits, events: &[Value]) -> UnsoldData {
	let mut data = UnsoldData::with_limits(limits);
	for (sequence, event) in (1..).zip(events) {
		data.apply(event, sequence);
	}
	data
}

fn read(data: &UnsoldData, text: &str, gap: bool) -> Option<Value> {
	view_at(data, &query(text), Position::at(9, 9, gap), NOW_MS)
}

const WINDOW: &str = "earnings_from=2026-12-01T10:00:00Z&earnings_to=2026-12-01T12:00:00Z";

fn sales() -> Vec<Value> {
	vec![
		exploration("2026-12-01T09:59:59Z", Some(7_000_000)),
		exploration("2026-12-01T10:00:00Z", Some(1_000_000)),
		// TotalEarnings can be smaller than BaseValue + Bonus; it is what was paid.
		exploration("2026-12-01T10:30:00Z", Some(800_000)),
		organic("2026-12-01T11:00:00+01:00", 1_000_000, 4_000_000),
		organic("2026-12-01T11:15:00Z", 2_000_000, 0),
		exploration("2026-12-01T12:00:00Z", Some(9_000_000)),
	]
}

#[test]
fn the_window_sums_reported_proceeds_of_every_retained_sale_regardless_of_the_page() {
	let data = reduce(LIMITS, &sales());
	let view = read(&data, &format!("view=systems&limit=1&{WINDOW}"), false).unwrap();
	let earned = &view["realized_earnings"];
	assert_eq!(earned["window"]["from"], "2026-12-01T10:00:00Z");
	assert_eq!(earned["window"]["to"], "2026-12-01T12:00:00Z");
	assert_eq!(earned["window"]["interval"], "from_inclusive_to_exclusive");
	assert_eq!(earned["window"]["elapsed_milliseconds"], 7_200_000);
	assert_eq!(earned["window"]["ends_after_read_time"], false);
	// 10:00 is in, 09:59:59 and 12:00 are out. 11:00+01:00 is 10:00Z.
	assert_eq!(earned["sales"], 4);
	assert_eq!(earned["exploration"]["sales"], 2);
	assert_eq!(earned["exploration"]["credits"], 1_800_000);
	assert_eq!(earned["exobiology"]["sales"], 2);
	assert_eq!(earned["exobiology"]["credits"], 7_000_000);
	assert_eq!(earned["credits"], 8_800_000);
	assert_eq!(earned["credits_per_hour"], 4_400_000);
	assert_eq!(earned["credits_are_lower_bound"], false);
	assert_eq!(earned["first_sale_at"], "2026-12-01T10:00:00Z");
	assert_eq!(earned["last_sale_at"], "2026-12-01T11:15:00Z");
	assert_eq!(earned["coverage"]["sales_may_be_missing"], false);
	assert_eq!(earned["coverage"]["reasons"], json!([]));
	assert_eq!(view["page"]["rows"].as_array().unwrap().len(), 0);

	// The sales view pages the same sales; the window does not change.
	let paged = read(
		&data,
		&format!("view=sales&limit=1&offset=5&{WINDOW}"),
		false,
	)
	.unwrap();
	assert_eq!(paged["page"]["rows"].as_array().unwrap().len(), 1);
	assert_eq!(paged["realized_earnings"], view["realized_earnings"]);
}

#[test]
fn the_default_response_is_unchanged_without_a_window() {
	let data = reduce(LIMITS, &sales());
	let plain = read(&data, "", false).unwrap();
	assert!(plain.get("realized_earnings").is_none());
	let mut windowed = read(&data, WINDOW, false).unwrap();
	windowed
		.as_object_mut()
		.unwrap()
		.remove("realized_earnings");
	assert_eq!(windowed, plain);
}

#[test]
fn invalid_bounds_are_refused() {
	let data = reduce(LIMITS, &sales());
	for text in [
		"earnings_from=2026-12-01T10:00:00Z",
		"earnings_to=2026-12-01T10:00:00Z",
		"earnings_from=yesterday&earnings_to=2026-12-01T10:00:00Z",
		"earnings_from=2026-12-01T12:00:00Z&earnings_to=2026-12-01T10:00:00Z",
		"earnings_from=2026-12-01T10:00:00Z&earnings_to=2026-12-01T10:00:00Z",
	] {
		assert_eq!(read(&data, text, false), None, "{text}");
	}
}

#[test]
fn unknown_amounts_and_untimed_sales_make_the_total_a_lower_bound() {
	let mut events = sales();
	events.push(exploration("2026-12-01T10:45:00Z", None));
	events.push(organic("not a time", 5_000_000, 0));
	let mut untimed = exploration("", Some(1));
	untimed.as_object_mut().unwrap().remove("timestamp");
	events.push(untimed);
	let data = reduce(LIMITS, &events);
	let earned = read(&data, WINDOW, true).unwrap()["realized_earnings"].clone();
	assert_eq!(earned["sales"], 5);
	assert_eq!(earned["unknown_amount_sales"], 1);
	assert_eq!(earned["exploration"]["unknown_amount_sales"], 1);
	assert_eq!(earned["credits"], 8_800_000, "unknown amounts are not zero");
	assert_eq!(earned["credits_are_lower_bound"], true);
	assert_eq!(earned["coverage"]["sales_without_a_valid_time"], 2);
	assert_eq!(
		earned["coverage"]["reasons"],
		json!(["transport_gap", "sales_without_a_valid_time"])
	);
}

#[test]
fn a_window_before_the_retained_sales_may_miss_sales() {
	let limits = Limits { sales: 2, ..LIMITS };
	let data = reduce(
		limits,
		&[
			exploration("2026-12-01T10:05:00Z", Some(1)),
			exploration("2026-12-01T10:10:00Z", Some(2)),
			exploration("2026-12-01T10:20:00Z", Some(4)),
		],
	);
	let earned = read(&data, WINDOW, false).unwrap()["realized_earnings"].clone();
	assert_eq!(earned["credits"], 6);
	assert_eq!(
		earned["coverage"]["latest_omitted_sale_at"],
		"2026-12-01T10:05:00Z"
	);
	assert_eq!(
		earned["coverage"]["reasons"],
		json!(["sale_retention_limit"])
	);
	let later = "earnings_from=2026-12-01T10:15:00Z&earnings_to=2026-12-01T11:00:00Z";
	let earned = read(&data, later, false).unwrap()["realized_earnings"].clone();
	assert_eq!(earned["credits"], 4);
	assert_eq!(earned["coverage"]["sales_may_be_missing"], false);
}

#[test]
fn overflow_is_reported_and_a_future_end_is_flagged() {
	let data = reduce(
		LIMITS,
		&[
			exploration("2026-12-01T10:05:00Z", Some(u64::MAX)),
			exploration("2026-12-01T10:10:00Z", Some(1)),
		],
	);
	let future = "earnings_from=2026-12-01T10:00:00Z&earnings_to=2027-02-01T00:00:00Z";
	let earned = read(&data, future, false).unwrap()["realized_earnings"].clone();
	assert_eq!(earned["credits"], Value::Null);
	assert_eq!(earned["credits_per_hour"], Value::Null);
	assert_eq!(earned["credits_overflowed"], true);
	assert_eq!(earned["exploration"]["credits"], Value::Null);
	assert_eq!(earned["window"]["ends_after_read_time"], true);
}

#[test]
fn dropped_sales_follow_journal_order_even_when_game_times_tie_or_go_backwards() {
	let limits = Limits { sales: 1, ..LIMITS };
	for at in ["2026-12-01T10:00:00Z", "2026-12-01T11:00:00Z", "bad"] {
		let mut data = reduce(
			limits,
			&[
				exploration(at, Some(10)),
				exploration("2026-12-01T10:00:00Z", Some(20)),
				exploration("2026-12-01T09:59:59Z", Some(30)),
			],
		);
		let value = read(&data, WINDOW, false).unwrap();
		let earned = &value["realized_earnings"];
		assert_eq!(earned["coverage"]["sales_may_be_missing"], true, "{at}");
		assert_eq!(earned["credits_are_lower_bound"], true);
		data.apply(&json!({"event":"NewCommander"}), 4);
		let reset = read(&data, WINDOW, false).unwrap();
		assert_eq!(
			reset["realized_earnings"]["coverage"]["sales_may_be_missing"],
			false
		);
	}
}

#[test]
fn unknown_only_sales_do_not_claim_zero_proceeds() {
	let data = reduce(LIMITS, &[exploration("2026-12-01T10:00:00Z", None)]);
	let view = read(&data, WINDOW, false).unwrap();
	let earned = &view["realized_earnings"];
	assert!(earned["credits"].is_null());
	assert!(earned["credits_per_hour"].is_null());
	assert!(earned["exploration"]["credits"].is_null());
	assert_eq!(earned["credits_overflowed"], false);
	assert_eq!(earned["unknown_amount_sales"], 1);
}

#[test]
fn rate_uses_the_whole_duration_and_flags_rate_only_overflow() {
	let interval = "earnings_from=2026-12-01T10:00:00Z&earnings_to=2026-12-01T10:00:01.000500Z";
	let data = reduce(LIMITS, &[exploration("2026-12-01T10:00:00Z", Some(1))]);
	let value = read(&data, interval, false).unwrap();
	assert_eq!(value["realized_earnings"]["credits_per_hour"], 3598);
	let data = reduce(
		LIMITS,
		&[exploration("2026-12-01T10:00:00Z", Some(u64::MAX))],
	);
	let value = read(&data, interval, false).unwrap();
	let earned = &value["realized_earnings"];
	assert_eq!(earned["credits"], u64::MAX);
	assert!(earned["credits_per_hour"].is_null());
	assert_eq!(earned["credits_overflowed"], false);
	assert_eq!(earned["rate_overflowed"], true);
}

#[test]
fn pending_journal_events_can_hide_sales() {
	let sale = json!({"event":"SellExplorationData", "timestamp":"2026-12-01T10:00:00Z",
		"Systems":["Synthetic"], "TotalEarnings":300});
	let data = reduce(LIMITS, &[sale]);
	let bounds = "earnings_from=2026-12-01T11:00:00%2B01:00&earnings_to=2026-12-01T12:00:00Z";
	let view = view_at(&data, &query(bounds), Position::at(1, 2, false), NOW_MS).unwrap();
	let earned = &view["realized_earnings"];
	assert_eq!(earned["credits_per_hour"], 150);
	assert_eq!(earned["credits_are_lower_bound"], true);
	assert_eq!(
		earned["coverage"]["reasons"],
		json!(["events_not_yet_processed"])
	);
}

#[test]
fn overflowing_species_amounts_cannot_wrap_into_a_payout() {
	let mut event = organic("2026-12-01T10:00:00Z", u64::MAX, 0);
	event["BioData"]
		.as_array_mut()
		.unwrap()
		.push(json!({"Species":"another", "Value":2, "Bonus":0}));
	let data = reduce(LIMITS, &[event]);
	let view = read(&data, WINDOW, false).unwrap();
	let earned = &view["realized_earnings"];
	assert_eq!(earned["unknown_amount_sales"], 1);
	assert!(earned["credits"].is_null());
}

#[tokio::test]
async fn unsold_data_route_requires_both_bounds_and_reports_ingested_sales() {
	use crate::routes::router;
	use crate::tests::{Temp, batch, query_test_app, read_private, rec};
	use axum::http::StatusCode;

	let temp = Temp::new();
	let app = query_test_app(&temp);
	let sale = exploration("2026-12-01T10:00:00Z", Some(800_000));
	app.store
		.lock()
		.unwrap()
		.ingest(batch(vec![rec(1, &sale.to_string())]))
		.unwrap();
	let router = router(app);
	let path = "/v1/commander/unsold-data";
	let (status, body) = read_private(&router, &format!("{path}?{WINDOW}")).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(body["realized_earnings"]["credits_per_hour"], 400_000);
	let (status, body) = read_private(
		&router,
		&format!("{path}?earnings_from=2026-12-01T10:00:00Z"),
	)
	.await;
	assert_eq!(status, StatusCode::BAD_REQUEST);
	assert_eq!(body["error"], "invalid_unsold_data_query");
}
