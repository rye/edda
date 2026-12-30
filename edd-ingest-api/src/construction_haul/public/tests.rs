use super::*;
use crate::construction_haul::{MarketEvidence, suggest};

const NOW: &str = "2026-10-31T23:00:00Z";
const RECENT: &str = "2026-10-31T22:59:00Z";
const PUBLIC_RECENT: &str = "2026-10-31T22:58:00+00:00";

fn depot(rows: &[(&str, u64)]) -> Depot {
	Depot::from_view(json!({
		"status":"ok",
		"site":{"market_id":"1","identity":{"system_address":"99"},"latest_observation":{
			"sequence":"9","event_id":"report-digest",
			"observed_at":"2026-10-31T22:50:00Z","received_at_unix":90
		}},
		"snapshot":{"resources":rows.iter().map(|(name, remaining)| json!({
			"name":name,"display_name":format!("Display {name}"),"remaining":remaining
		})).collect::<Vec<_>>()}
	}))
	.unwrap()
}

fn limits(cargo_capacity: u64) -> Limits {
	Limits {
		cargo_capacity,
		max_market_age_seconds: 3600,
	}
}

fn options() -> Options {
	Options::new(None, None, None, HAUL_ROWS)
}

fn private(depot: &Depot, id: u64, items: Value) -> Market {
	depot.market(
		MarketEvidence {
			snapshot_id: format!("snapshot-{id}"),
			market_id: id,
			station_name: Some("Own".into()),
			star_system: Some("Own System".into()),
			observed_at: Some(RECENT.into()),
		},
		Some(&{
			let mut body = json!({});
			body["Items"] = items;
			body
		}),
	)
}

fn public_row(id: &str, commodity: &str, supply: i64, price: i64, distance: f64) -> MarketRow {
	serde_json::from_value(json!({
		"id": id, "name": format!("Public {id}"), "type": "coriolis",
		"system": {"address": "5", "name": "Public System", "position_ly": [0.0, 0.0, 0.0]},
		"distance_ly": distance, "arrival_ls": 100.0,
		"body_id": null, "latitude_deg": null, "longitude_deg": null,
		"faction": null, "allegiance": null, "government": null,
		"economy": null, "economies": null, "state": null, "docking_access": null,
		"pads": {"small": null, "medium": null, "large": null}, "largest_pad": "large",
		"services": null, "updated_at": PUBLIC_RECENT, "docked_at": null,
		"market_at": PUBLIC_RECENT, "modules_at": null, "ships_at": null,
		"commodity": commodity, "buy_price": price, "sell_price": 0,
		"supply": supply, "demand": 0,
	}))
	.unwrap()
}

fn time(text: &str) -> ObservationTime {
	text.to_owned().try_into().unwrap()
}

fn searched(depot: &Depot, state: &'static str) -> Context {
	let mut context = Context::new(options());
	for requirement in &depot.requirements {
		context.coverage.insert(requirement.name.clone(), state);
	}
	context
}

fn now() -> DateTime<Utc> {
	NOW.parse().unwrap()
}

#[test]
fn private_and_public_candidates_are_labeled_and_bounded() {
	for capacity in [1, 40, 100, 400] {
		let depot = depot(&[("steel", 100), ("copper", 50)]);
		let mut markets = vec![private(
			&depot,
			2,
			json!([{"Name":"$steel_name;","Stock":30,"BuyPrice":10}]),
		)];
		let (public, truncated) = stations(vec![
			("steel".into(), public_row("3", "Steel", 80, 12, 4.5)),
			("copper".into(), public_row("3", "Copper", 70, 20, 4.5)),
		]);
		assert!(truncated.is_empty());
		markets.extend(public);
		let context = searched(&depot, "complete");
		let out = suggest(
			&depot,
			&markets,
			now(),
			limits(capacity),
			false,
			Some(&context),
		);
		let summaries = out["market_summaries"].as_array().unwrap();
		assert_eq!(summaries[0]["source"], "private_snapshot");
		assert_eq!(summaries[0]["observed_at"], RECENT);
		assert_eq!(summaries[1]["source"], "public_market");
		assert_eq!(summaries[1]["observed_at"], PUBLIC_RECENT);
		assert_eq!(summaries[1]["age_seconds"], 120);
		for (fact, expected) in [
			("station_name", json!("Public 3")),
			("station_type", json!("coriolis")),
			("star_system", json!("Public System")),
			("system_address", json!("5")),
			("distance_ly", json!(4.5)),
			("arrival_ls", json!(100.0)),
			("largest_pad", json!("large")),
		] {
			assert_eq!(summaries[1][fact], expected, "{fact}");
		}
		assert_eq!(summaries[1]["buy_prices"], json!({"copper":20,"steel":12}));
		let mut total = 0;
		for line in out["load"].as_array().unwrap() {
			let quantity = line["quantity"].as_u64().unwrap();
			assert!(quantity <= line["remaining"].as_u64().unwrap());
			assert!(quantity <= line["stock"].as_u64().unwrap());
			assert!(quantity <= line["capacity_left_before_line"].as_u64().unwrap());
			total += quantity;
		}
		assert_eq!(out["total_units"], total);
		assert!(total <= capacity);
		// The public station offers more of what is needed in one stop, unless
		// one unit of steel fits either way and the newer private snapshot wins.
		let expected = if capacity == 1 {
			"private_snapshot"
		} else {
			"public_market"
		};
		assert_eq!(out["market"]["source"], expected, "capacity {capacity}");
		assert_eq!(out["total_units"], capacity.min(130));
		let requirements = out["requirements"].as_array().unwrap();
		assert_eq!(requirements[0]["commodity"], "steel");
		assert_eq!(requirements[0]["status"], "supplied");
		assert_eq!(requirements[0]["private_candidates"], 1);
		assert_eq!(requirements[0]["public_candidates"], 1);
		assert_eq!(requirements[1]["public_candidates"], 1);
		assert_eq!(out["public_supply"]["status"], "searched");
	}
}

#[test]
fn default_mode_adds_no_public_fields() {
	let depot = depot(&[("steel", 10)]);
	let markets = vec![private(
		&depot,
		2,
		json!([{"Name":"steel","Stock":30,"BuyPrice":10}]),
	)];
	let out = suggest(&depot, &markets, now(), limits(5), false, None);
	for field in ["public_supply", "requirements"] {
		assert!(out.get(field).is_none(), "{field}");
	}
	assert!(out["market"].get("source").is_none());
	assert!(out["market_summaries"][0].get("source").is_none());
	assert_eq!(
		out["note"],
		"Advice only. This does not mark cargo loaded or delivered."
	);
}

#[test]
fn no_known_supply_needs_every_source_read_in_full() {
	let depot = depot(&[("titanium", 10)]);
	let markets = vec![private(
		&depot,
		2,
		json!([{"Name":"steel","Stock":30,"BuyPrice":10}]),
	)];
	let complete = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(5), false, Some(&complete));
	assert_eq!(out["status"], "no_known_supply");
	assert_eq!(out["requirements"][0]["status"], "no_known_supply");
	assert_eq!(out["load"], json!([]));

	let truncated = suggest(&depot, &markets, now(), limits(5), true, Some(&complete));
	assert_eq!(truncated["status"], "no_eligible_market");
	assert_eq!(
		truncated["requirements"][0]["incomplete_reasons"],
		json!(["private_candidates_truncated"])
	);

	for (context, reason) in [
		(
			searched(&depot, "public_search_incomplete"),
			"public_search_incomplete",
		),
		(Context::new(options()), "public_search_not_run"),
		(
			Context::new(options()).unavailable("galaxy_not_configured"),
			"galaxy_not_configured",
		),
		(
			Context {
				progress: Progress::DepotPositionUnknown,
				..Context::new(options())
			},
			"depot_position_unknown",
		),
	] {
		let out = suggest(&depot, &markets, now(), limits(5), false, Some(&context));
		assert_eq!(out["status"], "no_eligible_market", "{reason}");
		assert_eq!(out["requirements"][0]["status"], "incomplete_evidence");
		assert_eq!(
			out["requirements"][0]["incomplete_reasons"],
			json!([reason])
		);
	}

	let partial = vec![depot.market(
		MarketEvidence {
			snapshot_id: "unreadable".into(),
			market_id: 2,
			station_name: None,
			star_system: None,
			observed_at: Some(RECENT.into()),
		},
		None,
	)];
	let out = suggest(&depot, &partial, now(), limits(5), false, Some(&complete));
	assert_eq!(
		out["requirements"][0]["incomplete_reasons"],
		json!(["private_snapshot_partial"])
	);
}

#[test]
fn stale_unknown_and_depot_public_reports_promise_nothing() {
	let depot = depot(&[("steel", 10)]);
	let mut stale = public_row("3", "Steel", 50, 1, 1.0);
	stale.station.market_at = Some(time("2026-10-31T21:00:00+00:00"));
	let mut unknown = public_row("4", "Steel", 50, 1, 2.0);
	unknown.station.market_at = None;
	let at_depot = public_row("1", "Steel", 50, 1, 0.0);
	let (markets, _) = stations(vec![
		("steel".into(), stale),
		("steel".into(), unknown),
		("steel".into(), at_depot),
	]);
	let context = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(10), false, Some(&context));
	let reasons: Vec<_> = out["market_summaries"]
		.as_array()
		.unwrap()
		.iter()
		.map(|summary| summary["reason"].as_str().unwrap())
		.collect();
	assert_eq!(reasons, ["depot_market", "stale", "unknown_age"]);
	assert_eq!(out["load"], json!([]));
	assert_eq!(out["status"], "no_known_supply");
}

#[test]
fn search_rows_group_by_station_nearest_first() {
	let (markets, truncated) = stations(vec![
		("steel".into(), public_row("9", "Steel", 5, 1, 9.0)),
		("steel".into(), public_row("8", "Steel", 5, 1, 3.0)),
		("copper".into(), public_row("9", "Copper", 7, 2, 9.0)),
		// Ambiguous: two rows for one requirement at one station.
		("steel".into(), public_row("8", "Steel", 6, 1, 3.0)),
		// Not offered, or not an ID of the game.
		("steel".into(), public_row("7", "Steel", 0, 1, 1.0)),
		("steel".into(), public_row("6", "Steel", 5, 0, 1.0)),
		("steel".into(), public_row("-5", "Steel", 5, 1, 1.0)),
	]);
	assert!(truncated.is_empty());
	let ids: Vec<_> = markets
		.iter()
		.map(|market| market.source.market_id())
		.collect();
	assert_eq!(ids, [8, 9]);
	assert_eq!(
		markets[0].stock,
		Some(BTreeMap::from([("steel".into(), 0)]))
	);
	assert_eq!(
		markets[1].stock,
		Some(BTreeMap::from([("copper".into(), 7), ("steel".into(), 5)]))
	);

	let rows = (0..=MAX_STATIONS)
		.map(|id| {
			(
				"steel".into(),
				public_row(&(id + 10).to_string(), "Steel", 1, 1, 1.0),
			)
		})
		.collect();
	let (markets, truncated) = stations(rows);
	assert_eq!(truncated, BTreeSet::from(["steel".into()]));
	assert_eq!(markets.len(), MAX_STATIONS);
}

#[test]
fn ship_filters_reach_the_search_and_exclude_private_markets() {
	let options = Options::new(
		Some(120.0),
		Some(LandingPad::Large),
		Some(2000.0),
		HAUL_ROWS,
	);
	let request = market_search(
		"steel",
		options,
		Limits {
			cargo_capacity: 1,
			max_market_age_seconds: 3601,
		},
	);
	assert_eq!(request.commodity.as_deref(), Some("steel"));
	assert_eq!(request.side, Side::Buy);
	assert_eq!(request.order, MarketOrder::Distance);
	assert_eq!(request.min_quantity, Some(1));
	assert_eq!(request.max_market_age_hours, Some(2));
	assert_eq!(request.station.min_pad, Some(Pad::Large));
	assert_eq!(request.station.max_arrival_ls, Some(2000.0));
	assert!(!request.station.include_carriers);

	let station = |pad: Value, arrival: Value| StationFacts {
		largest_pad: serde_json::from_value(pad).unwrap(),
		arrival_ls: serde_json::from_value(arrival).unwrap(),
		..public_row("2", "Steel", 1, 1, 1.0).station
	};
	for (facts, expected) in [
		(None, Some("dock_unverified")),
		(Some(station(json!("large"), json!(10.0))), None),
		(
			Some(station(json!("medium"), json!(10.0))),
			Some("pad_too_small"),
		),
		(Some(station(Value::Null, json!(10.0))), Some("pad_unknown")),
		(
			Some(station(json!("large"), json!(2500.0))),
			Some("arrival_too_far"),
		),
		(
			Some(station(json!("large"), Value::Null)),
			Some("arrival_unknown"),
		),
	] {
		assert_eq!(dock_check(facts.as_ref(), options), expected);
	}
	let medium = Options::new(None, Some(LandingPad::Medium), None, HAUL_ROWS);
	assert_eq!(
		dock_check(Some(&station(json!("medium"), Value::Null)), medium),
		None
	);

	let depot = depot(&[("steel", 10)]);
	let mut markets = vec![private(
		&depot,
		2,
		json!([{"Name":"steel","Stock":30,"BuyPrice":10}]),
	)];
	markets[0].dock = dock_check(Some(&station(json!("medium"), json!(10.0))), options);
	let context = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(10), false, Some(&context));
	assert_eq!(out["market_summaries"][0]["reason"], "pad_too_small");
	assert_eq!(out["load"], json!([]));
	assert_eq!(out["status"], "no_known_supply");
}

#[tokio::test]
async fn without_a_galaxy_pool_private_markets_with_filters_stay_unverified() {
	let depot = depot(&[("steel", 10)]);
	let mut markets = vec![
		private(&depot, 2, json!([{"Name":"steel","Stock":3,"BuyPrice":1}])),
		private(&depot, 3, json!([{"Name":"copper","Stock":3,"BuyPrice":1}])),
	];
	let (context, public) = gather(
		None,
		&depot,
		&mut markets,
		Options::new(None, Some(LandingPad::Small), None, HAUL_ROWS),
		limits(10),
	)
	.await;
	assert!(public.is_empty());
	assert_eq!(context.render()["status"], "unavailable");
	assert_eq!(context.render()["reason"], "galaxy_not_configured");
	assert_eq!(markets[0].dock, Some("dock_unverified"));
	// Nothing it could supply, so nothing to check.
	assert_eq!(markets[1].dock, None);

	let mut unfiltered = vec![private(
		&depot,
		2,
		json!([{"Name":"steel","Stock":3,"BuyPrice":1}]),
	)];
	gather(None, &depot, &mut unfiltered, options(), limits(10)).await;
	assert_eq!(unfiltered[0].dock, None);
}

#[test]
fn sources_list_each_requirement_by_source_without_adding_units() {
	let depot = depot(&[("steel", 40), ("copper", 5)]);
	let mut markets = vec![
		private(
			&depot,
			2,
			json!([{"Name":"steel","Stock":30,"BuyPrice":10}]),
		),
		private(&depot, 4, json!([{"Name":"steel","Stock":2,"BuyPrice":10}])),
	];
	let (public, _) = stations(vec![
		("steel".into(), public_row("3", "Steel", 80, 12, 4.5)),
		("copper".into(), public_row("3", "Copper", 3, 20, 4.5)),
	]);
	markets.extend(public);
	let context = searched(&depot, "complete");
	let all = Selection {
		commodity: None,
		limit: 1,
	};
	let out = sources(&depot, &markets, now(), limits(0), false, &context, all);
	assert_eq!(out["status"], "ok");
	let steel = &out["requirements"][0];
	assert_eq!(steel["commodity"], "steel");
	assert_eq!(steel["status"], "supplied");
	assert_eq!(steel["private_candidates"], 2);
	assert_eq!(steel["private"].as_array().unwrap().len(), 1);
	assert_eq!(steel["private"][0]["source"], "private_snapshot");
	assert_eq!(steel["private"][0]["up_to_units"], 30);
	assert_eq!(steel["public"][0]["source"], "public_market");
	assert_eq!(steel["public"][0]["stock"], 80);
	assert_eq!(steel["public"][0]["up_to_units"], 40);
	let copper = &out["requirements"][1];
	assert_eq!(copper["public"][0]["up_to_units"], 3);
	assert_eq!(copper["private"], json!([]));

	let one = Selection {
		commodity: Some("Display copper"),
		limit: 5,
	};
	let out = sources(&depot, &markets, now(), limits(0), false, &context, one);
	assert_eq!(out["commodity_match"], true);
	assert_eq!(out["requirements"].as_array().unwrap().len(), 1);
	let none = Selection {
		commodity: Some("gold"),
		limit: 5,
	};
	let out = sources(&depot, &markets, now(), limits(0), false, &context, none);
	assert_eq!(out["commodity_match"], false);
	assert_eq!(out["requirements"], json!([]));

	let gated = Depot::from_view(json!({"status":"ok","site":{},"snapshot":null})).unwrap();
	let out = sources(
		&gated,
		&markets,
		now(),
		limits(0),
		false,
		&Context::not_needed(options()),
		all,
	);
	assert_eq!(out["status"], "no_report");
	assert_eq!(out["requirements"], json!([]));
	assert_eq!(out["public_supply"]["status"], "not_needed");
}

#[test]
fn capped_station_set_does_not_prove_absence() {
	let depot = depot(&[("steel", 10)]);
	let context = searched(&depot, "public_stations_truncated");
	let out = suggest(&depot, &[], now(), limits(10), false, Some(&context));
	assert_eq!(out["requirements"][0]["status"], "incomplete_evidence");
}

#[test]
fn newer_private_observation_of_no_stock_rules_out_an_older_public_pickup() {
	let depot = depot(&[("steel", 10)]);
	let mut markets = vec![private(
		&depot,
		3,
		json!([{"Name":"steel","Stock":0,"BuyPrice":1}]),
	)];
	let (public, _) = stations(vec![("steel".into(), public_row("3", "Steel", 50, 1, 1.0))]);
	markets.extend(public);
	let context = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(10), false, Some(&context));
	assert_eq!(out["load"], json!([]));
	assert_eq!(
		out["market_summaries"][1]["reason"],
		"superseded_by_private_snapshot"
	);
	let list = sources(
		&depot,
		&markets,
		now(),
		limits(0),
		false,
		&context,
		Selection {
			commodity: None,
			limit: 1,
		},
	);
	assert_eq!(list["requirements"][0]["public"], json!([]));
}

#[test]
fn repeated_public_offers_are_ambiguous() {
	let depot = depot(&[("steel", 10)]);
	let row = public_row("3", "Steel", 50, 1, 1.0);
	let (markets, _) = stations(vec![("steel".into(), row.clone()), ("steel".into(), row)]);
	let context = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(10), false, Some(&context));
	assert_eq!(out["requirements"][0]["status"], "incomplete_evidence");
}

#[test]
fn filled_nearest_page_of_stale_rows_is_not_a_negative_result() {
	let depot = depot(&[("steel", 10)]);
	let mut stale = public_row("3", "Steel", 50, 1, 1.0);
	stale.station.market_at = Some(time("2026-10-31T21:50:00Z"));
	let (markets, _) = stations(vec![("steel".into(), stale)]);
	let context = searched(&depot, coverage(true, 1, 1));
	let out = suggest(
		&depot,
		&markets,
		now(),
		Limits {
			cargo_capacity: 10,
			max_market_age_seconds: 3700,
		},
		false,
		Some(&context),
	);
	assert_eq!(out["requirements"][0]["status"], "incomplete_evidence");
	assert_eq!(
		out["requirements"][0]["incomplete_reasons"],
		json!(["public_row_limit"])
	);
	assert_eq!(coverage(true, 0, 1), "complete");
}

#[test]
fn selected_commodity_gets_the_search_budget_even_after_sixteen_larger_requirements() {
	let mut depot = depot(&[("copper", 1)]);
	for n in 0..MAX_COMMODITIES {
		depot.requirements.insert(
			0,
			Requirement {
				name: format!("other{n}"),
				display_name: format!("Other {n}"),
				remaining: 50,
			},
		);
	}
	depot.select_commodity("Display copper");
	assert_eq!(depot.requirements.len(), 1);
	assert_eq!(depot.requirements[0].name, "copper");
	depot.select_commodity("steel");
	assert!(depot.requirements_empty());
}

#[test]
fn a_market_update_between_searches_is_not_one_combined_offer() {
	let depot = depot(&[("steel", 10), ("copper", 5)]);
	let mut copper = public_row("3", "Copper", 4, 1, 1.0);
	copper.station.market_at = Some(time(RECENT));
	let (markets, _) = stations(vec![
		("steel".into(), public_row("3", "Steel", 8, 1, 1.0)),
		("copper".into(), copper),
	]);
	let context = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(20), false, Some(&context));
	assert_eq!(out["total_units"], 8);
	assert_eq!(out["requirements"][1]["status"], "incomplete_evidence");
}

#[test]
fn newer_public_report_wins_over_a_larger_private_estimate_at_the_same_station() {
	let depot = depot(&[("steel", 20), ("copper", 5)]);
	let mut markets = vec![private(
		&depot,
		3,
		json!([
			{"Name":"steel","Stock":20,"BuyPrice":2}, {"Name":"copper","Stock":5,"BuyPrice":1}
		]),
	)];
	let mut row = public_row("3", "Steel", 2, 1, 1.0);
	row.station.market_at = Some(time(NOW));
	markets.extend(stations(vec![("steel".into(), row)]).0);
	let context = searched(&depot, "complete");
	let out = suggest(&depot, &markets, now(), limits(25), false, Some(&context));
	assert_eq!(out["market"]["source"], "public_market");
	assert_eq!(out["total_units"], 2);
	assert_eq!(out["requirements"][1]["status"], "incomplete_evidence");
}

#[test]
fn stale_first_report_does_not_mask_a_later_market_update() {
	let depot = depot(&[("steel", 10), ("copper", 5)]);
	let mut steel = public_row("3", "Steel", 8, 1, 1.0);
	steel.station.market_at = Some(time("2026-10-31T21:50:00Z"));
	let (markets, _) = stations(vec![
		("steel".into(), steel),
		("copper".into(), public_row("3", "Copper", 4, 1, 1.0)),
	]);
	let context = searched(&depot, "complete");
	let out = suggest(
		&depot,
		&markets,
		now(),
		Limits {
			cargo_capacity: 20,
			max_market_age_seconds: 3700,
		},
		false,
		Some(&context),
	);
	assert_eq!(out["load"], json!([]));
	assert_eq!(out["requirements"][1]["status"], "incomplete_evidence");
	assert_eq!(
		out["requirements"][1]["incomplete_reasons"],
		json!(["ambiguous_public_offer"])
	);
}
