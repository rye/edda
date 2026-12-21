use super::*;
use crate::market_history::Query as ListQuery;
use edd_journal_protocol::CompanionSnapshot;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

struct Fixture {
	root: PathBuf,
	history: History,
}

impl Drop for Fixture {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.root);
	}
}

fn fixture() -> Fixture {
	let root = std::env::temp_dir().join(format!("edd-market-diff-{}", uuid::Uuid::new_v4()));
	let history = History::open(root.clone()).unwrap();
	Fixture { root, history }
}

/// Captures one synthetic Market.json observation and returns its snapshot ID.
fn capture(history: &mut History, market_id: u64, timestamp: &str, items: &Value) -> String {
	let content = json!({"MarketID":market_id,"StationName":"Synthetic Station","StarSystem":"Synthetic","timestamp":timestamp,"Items":items}).to_string();
	let sha256 = format!("{:x}", Sha256::digest(content.as_bytes()));
	let snapshot = CompanionSnapshot {
		schema_version: 1,
		collector_id: "fixture".into(),
		name: "Market.json".into(),
		captured_at_unix: 100,
		sha256: sha256.clone(),
		content,
	};
	history
		.capture(&json!({"snapshot":snapshot,"received_at_unix":200}))
		.unwrap();
	sha256
}

fn item(name: &str, stock: u64, demand: u64, buy: u64, sell: u64) -> Value {
	json!({"Name":name,"Name_Localised":symbol(name).to_uppercase(),"Stock":stock,"Demand":demand,"BuyPrice":buy,"SellPrice":sell})
}

fn query(market_id: u64) -> Query {
	Query {
		market_id: Some(market_id.to_string()),
		..Query::default()
	}
}

fn statuses(view: &Value) -> Vec<(String, String)> {
	view["commodities"]
		.as_array()
		.unwrap()
		.iter()
		.map(|row| {
			(
				row["name"].as_str().unwrap().to_owned(),
				row["status"].as_str().unwrap().to_owned(),
			)
		})
		.collect()
}

const MARKET: u64 = u64::MAX;

/// Two snapshots of one market: platinum changes, gold disappears, painite
/// appears and silver is unchanged. Returns the older and newer IDs.
fn two_snapshots(fx: &mut Fixture) -> (String, String) {
	let market = MARKET;
	let old = capture(
		&mut fx.history,
		market,
		"2026-10-31T22:00:00Z",
		&json!([
			item("$platinum_name;", 10, 0, 0, 100),
			item("$gold_name;", 5, 0, 0, 50),
			item("$silver_name;", 1, 2, 3, 4),
		]),
	);
	let new = capture(
		&mut fx.history,
		market,
		"2026-10-31T23:00:00Z",
		&json!([
			item("$platinum_name;", 4, 0, 0, 120),
			item("$silver_name;", 1, 2, 3, 4),
			item("$painite_name;", 7, 0, 0, 900),
		]),
	);
	(old, new)
}

#[test]
fn two_snapshots_report_changed_added_and_removed_commodities() {
	let mut fx = fixture();
	let market = MARKET;
	let (old, new) = two_snapshots(&mut fx);
	let view = diff(&fx.history, &query(market)).unwrap();
	assert_eq!(view["status"], "compared");
	assert_eq!(view["market_id"], market.to_string());
	assert_eq!(view["from"]["snapshot_id"], old);
	assert_eq!(view["to"]["snapshot_id"], new);
	assert_eq!(view["from"]["observed_at"], "2026-10-31T22:00:00Z");
	assert_eq!(view["to"]["observed_at"], "2026-10-31T23:00:00Z");
	assert_eq!(
		view["selection"],
		json!({"from":"preceding_to","to":"latest"})
	);
	assert_eq!(
		statuses(&view),
		[
			("$gold_name;".to_owned(), "removed".to_owned()),
			("$painite_name;".to_owned(), "added".to_owned()),
			("$platinum_name;".to_owned(), "changed".to_owned()),
		]
	);
	assert_eq!(
		view["counts"],
		json!({"added":1,"changed":1,"removed":1,"unchanged":1})
	);
	let platinum = &view["commodities"][2];
	assert_eq!(platinum["name_localised"], "PLATINUM");
	assert_eq!(
		platinum["stock"],
		json!({"before":10,"after":4,"change":-6})
	);
	assert_eq!(
		platinum["sell_price"],
		json!({"before":100,"after":120,"change":20})
	);
	assert_eq!(platinum["demand"]["change"], 0);
	let removed = &view["commodities"][0];
	assert_eq!(
		removed["stock"],
		json!({"before":5,"after":null,"change":null})
	);

	// Explicit snapshots compare in the requested direction.
	let reverse = Query {
		from: Some(new.clone()),
		to: Some(old.clone()),
		..Query::default()
	};
	let view = diff(&fx.history, &reverse).unwrap();
	assert_eq!(
		view["selection"],
		json!({"from":"explicit","to":"explicit"})
	);
	assert_eq!(
		statuses(&view),
		[
			("$gold_name;".to_owned(), "added".to_owned()),
			("$painite_name;".to_owned(), "removed".to_owned()),
			("$platinum_name;".to_owned(), "changed".to_owned()),
		]
	);
	assert_eq!(view["commodities"][2]["stock"]["change"], 6);
}

#[test]
fn filters_threshold_and_pages_narrow_reported_rows() {
	let mut fx = fixture();
	let market = MARKET;
	two_snapshots(&mut fx);
	let mut unchanged = query(market);
	unchanged.include_unchanged = Some(true);
	let view = diff(&fx.history, &unchanged).unwrap();
	assert_eq!(view["total"], 4);
	assert_eq!(view["commodities"][3]["status"], "unchanged");

	let mut filtered = query(market);
	filtered.commodities = Some(" Platinum ,painite".into());
	let view = diff(&fx.history, &filtered).unwrap();
	assert_eq!(
		statuses(&view),
		[
			("$painite_name;".to_owned(), "added".to_owned()),
			("$platinum_name;".to_owned(), "changed".to_owned()),
		]
	);
	assert_eq!(
		view["counts"],
		json!({"added":1,"changed":1,"removed":0,"unchanged":0})
	);

	let mut threshold = query(market);
	threshold.min_change = Some(21);
	let view = diff(&fx.history, &threshold).unwrap();
	assert_eq!(
		statuses(&view),
		[
			("$gold_name;".to_owned(), "removed".to_owned()),
			("$painite_name;".to_owned(), "added".to_owned()),
		]
	);
	threshold.min_change = Some(20);
	assert_eq!(diff(&fx.history, &threshold).unwrap()["total"], 3);

	let mut page = query(market);
	page.offset = Some(1);
	page.limit = Some(1);
	let view = diff(&fx.history, &page).unwrap();
	assert_eq!(statuses(&view)[0].0, "$painite_name;");
	assert_eq!(view["has_more"], true);
	assert_eq!(view["total"], 3);
	page.offset = Some(usize::MAX);
	let view = diff(&fx.history, &page).unwrap();
	assert_eq!(view["commodities"], json!([]));
	assert_eq!(view["has_more"], false);
	assert_eq!(view["total"], 3);
}

#[test]
fn changes_stay_exact_beyond_signed_64_bit_values() {
	let mut fx = fixture();
	capture(
		&mut fx.history,
		7,
		"2026-10-31T22:00:00Z",
		&json!([item("tritium", u64::MAX, 0, 0, 0)]),
	);
	capture(
		&mut fx.history,
		7,
		"2026-10-31T22:01:00Z",
		&json!([item("tritium", 0, 0, 0, 0)]),
	);
	let view = diff(&fx.history, &query(7)).unwrap();
	let stock = &view["commodities"][0]["stock"];
	assert_eq!(stock["before"].as_u64(), Some(u64::MAX));
	assert_eq!(stock["change"], format!("-{}", u64::MAX));
}

#[test]
fn snapshots_from_different_markets_are_refused() {
	let mut fx = fixture();
	let first = capture(&mut fx.history, 1, "2026-10-31T22:00:00Z", &json!([]));
	let second = capture(&mut fx.history, 2, "2026-10-31T22:01:00Z", &json!([]));
	let pair = Query {
		from: Some(first.clone()),
		to: Some(second.clone()),
		..Query::default()
	};
	assert_eq!(diff(&fx.history, &pair), Err(Refusal::DifferentMarkets));
	let mismatched = Query {
		market_id: Some("1".into()),
		to: Some(second),
		..Query::default()
	};
	assert_eq!(
		diff(&fx.history, &mismatched),
		Err(Refusal::DifferentMarkets)
	);
	let unknown = Query {
		from: Some(first),
		to: Some("f".repeat(64)),
		..Query::default()
	};
	assert_eq!(diff(&fx.history, &unknown), Err(Refusal::NotFound));
}

#[test]
fn one_snapshot_reports_insufficient_history() {
	let mut fx = fixture();
	assert_eq!(
		diff(&fx.history, &query(3)).unwrap()["status"],
		"insufficient_history"
	);
	let only = capture(&mut fx.history, 3, "2026-10-31T22:00:00Z", &json!([]));
	capture(&mut fx.history, 4, "2026-10-31T22:01:00Z", &json!([]));
	let view = diff(&fx.history, &query(3)).unwrap();
	assert_eq!(view["status"], "insufficient_history");
	assert_eq!(view["retained_snapshots"], 1);
	assert_eq!(view["to"]["snapshot_id"], only);
	assert!(view["from"].is_null());
	// Starting from the latest snapshot leaves nothing newer to compare.
	let from_latest = Query {
		from: Some(only.clone()),
		..Query::default()
	};
	assert_eq!(
		diff(&fx.history, &from_latest).unwrap()["status"],
		"insufficient_history"
	);
	let same = Query {
		from: Some(only.clone()),
		to: Some(only),
		..Query::default()
	};
	assert_eq!(diff(&fx.history, &same), Err(Refusal::Invalid));
}

#[test]
fn one_sided_defaults_need_history_in_the_selected_range() {
	let mut fx = fixture();
	let (old, new) = two_snapshots(&mut fx);
	for query in [
		Query {
			to: Some(old),
			..Query::default()
		},
		Query {
			from: Some(new),
			..Query::default()
		},
	] {
		let view = diff(&fx.history, &query).unwrap();
		assert_eq!(view["retained_snapshots"], 2);
		assert_eq!(view["status"], "insufficient_history");
	}
}

#[test]
fn defaults_follow_listing_order_with_snapshot_id_ties() {
	let mut fx = fixture();
	let tie = "2026-10-31T22:00:00Z";
	for price in 1..=3 {
		capture(
			&mut fx.history,
			5,
			tie,
			&json!([item("water", 0, 0, 0, price)]),
		);
	}
	capture(
		&mut fx.history,
		5,
		"2026-10-31T21:00:00Z",
		&json!([item("water", 0, 0, 0, 9)]),
	);
	let listed = fx
		.history
		.list(&ListQuery {
			market_id: Some("5".into()),
			..ListQuery::default()
		})
		.unwrap();
	let view = diff(&fx.history, &query(5)).unwrap();
	assert_eq!(
		view["to"]["snapshot_id"],
		listed["snapshots"][0]["snapshot_id"]
	);
	assert_eq!(
		view["from"]["snapshot_id"],
		listed["snapshots"][1]["snapshot_id"]
	);
	// An explicit `to` defaults `from` to the next older listed snapshot.
	let older = Query {
		to: Some(
			listed["snapshots"][2]["snapshot_id"]
				.as_str()
				.unwrap()
				.into(),
		),
		..Query::default()
	};
	let view = diff(&fx.history, &older).unwrap();
	assert_eq!(
		view["from"]["snapshot_id"],
		listed["snapshots"][3]["snapshot_id"]
	);
	assert_eq!(view["from"]["observed_at"], "2026-10-31T21:00:00Z");
}

#[test]
fn only_an_explicit_empty_list_proves_the_market_is_empty() {
	for data in [
		json!({}),
		json!({"Items":null}),
		json!({"Items":[{"Name":" "}]}),
	] {
		assert_eq!(rows(&data), Err(Refusal::Unreadable));
	}
	let mut fx = fixture();
	capture(
		&mut fx.history,
		6,
		"2026-10-31T22:00:00Z",
		&json!([item("gold", 1, 0, 0, 0)]),
	);
	capture(&mut fx.history, 6, "2026-10-31T22:01:00Z", &json!([]));
	let view = diff(&fx.history, &query(6)).unwrap();
	assert_eq!(statuses(&view), vec![("gold".into(), "removed".into())]);
}

#[test]
fn malformed_queries_and_snapshots_are_refused() {
	let mut fx = fixture();
	let invalid = [
		Query::default(),
		Query {
			market_id: Some("01".into()),
			..Query::default()
		},
		Query {
			from: Some("../secret".into()),
			..query(1)
		},
		Query {
			limit: Some(101),
			..query(1)
		},
		Query {
			commodities: Some("gold,,".into()),
			..query(1)
		},
		Query {
			commodities: Some(["gold"; 65].join(",")),
			..query(1)
		},
		Query {
			commodities: Some("x".repeat(101)),
			..query(1)
		},
	];
	for query in &invalid {
		assert_eq!(diff(&fx.history, query), Err(Refusal::Invalid));
	}
	let duplicate = json!([item("gold", 1, 0, 0, 0), item("gold", 2, 0, 0, 0)]);
	capture(&mut fx.history, 6, "2026-10-31T22:00:00Z", &duplicate);
	capture(&mut fx.history, 6, "2026-10-31T22:01:00Z", &json!([]));
	assert_eq!(diff(&fx.history, &query(6)), Err(Refusal::Unreadable));
}
