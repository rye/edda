//! Synthetic journals only.
use super::*;
use serde_json::json;
use std::collections::BTreeSet;

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`, unless
/// it has a time.
fn reduce_with(limits: Limits, events: &[Value]) -> Trades {
	let mut data = Trades::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		apply(&mut data, event, sequence);
	}
	data
}

fn reduce(events: &[Value]) -> Trades {
	reduce_with(LIMITS, events)
}

/// From a new commander, so nothing is unknown.
fn from_start(events: &[Value]) -> Trades {
	let mut all = vec![new_commander()];
	all.extend_from_slice(events);
	reduce(&all)
}

/// A null event stands for a line that is not JSON.
fn apply(data: &mut Trades, event: &Value, sequence: u64) {
	if event.is_null() {
		return data.unreadable_line();
	}
	let mut event = event.clone();
	if event["timestamp"].is_null() {
		event["timestamp"] = json!(minute(sequence));
	}
	data.apply(&event, sequence);
}

fn minute(minute: u64) -> String {
	format!("2026-01-01T{:02}:{:02}:00Z", minute / 60, minute % 60)
}

fn at(time: &str, mut event: Value) -> Value {
	event["timestamp"] = json!(time);
	event
}

fn range(from: Option<u64>, to: Option<u64>) -> Range {
	let time = |minutes| {
		DateTime::parse_from_rfc3339(&minute(minutes))
			.unwrap()
			.to_utc()
	};
	Range {
		from: from.map(time),
		to: to.map(time),
	}
}

fn new_commander() -> Value {
	json!({"event":"NewCommander","Name":"Synthetic"})
}

fn buy(commodity: &str, units: u64, price: u64) -> Value {
	json!({"event":"MarketBuy","MarketID":7,"Type":commodity,"Count":units,"BuyPrice":price,"TotalCost":units * price})
}

fn sell(commodity: &str, units: u64, price: u64, paid: u64) -> Value {
	json!({"event":"MarketSell","MarketID":7,"Type":commodity,"Count":units,"SellPrice":price,
		"TotalSale":units * price,"AvgPricePaid":paid})
}

fn cargo_count(units: u64) -> Value {
	json!({"event":"Cargo","Vessel":"Ship","Count":units})
}

fn cargo_list(rows: &[(&str, u64)]) -> Value {
	let units: u64 = rows.iter().map(|(_, units)| units).sum();
	let rows: Vec<_> = rows
		.iter()
		.map(|(name, units)| json!({"Name":name,"Count":units,"Stolen":0}))
		.collect();
	json!({"event":"Cargo","Vessel":"Ship","Count":units,"Inventory":rows})
}

fn mined(commodity: &str) -> Value {
	json!({"event":"MiningRefined","Type":format!("${commodity}_name;")})
}

fn in_ship() -> Value {
	json!({"event":"FSDJump","StarSystem":"Synthetic","SystemAddress":1})
}

fn on_foot() -> Value {
	json!({"event":"Disembark","SRV":false,"OnStation":true})
}

fn died() -> Value {
	json!({"event":"Died"})
}

fn resurrect(option: &str) -> Value {
	json!({"event":"Resurrect","Option":option,"Cost":0,"Bankrupt":false})
}

/// The commodity, units, cost and known cost of a row.
type Row<'a> = (&'a str, Option<u64>, Option<u64>, Option<u64>);

fn cargo(data: &Trades) -> Vec<Row<'_>> {
	data.cargo(false)
		.iter()
		.map(|row| (row.commodity, row.units, row.cost, row.known_cost))
		.collect()
}

fn doubts(data: &Trades) -> Vec<CargoDoubt> {
	data.cargo_totals(false).doubts
}

fn cost(data: &Trades) -> Option<u64> {
	data.cargo_totals(false).cost
}

fn all(data: &Trades) -> Ledger<'_> {
	data.ledger(Range::default(), false)
}

#[test]
fn a_sale_states_its_profit_without_the_purchase() {
	let data = from_start(&[
		json!({"event":"Docked","StationName":"Synthetic Hub","StarSystem":"Synthetic","MarketID":7}),
		sell("gold", 10, 900, 400),
		sell("beer", 5, 100, 130),
		{
			let mut elsewhere = sell("tea", 1, 50, 20);
			elsewhere["MarketID"] = json!(8);
			elsewhere
		},
	]);
	let ledger = all(&data);
	let sales: Vec<_> = ledger
		.trades
		.iter()
		.map(|trade| {
			let sale = trade.sale().unwrap();
			(
				trade.commodity.as_deref().unwrap(),
				trade.credits,
				sale.cost,
				sale.profit,
				trade.station_name.as_deref(),
			)
		})
		.collect();
	assert_eq!(
		sales,
		[
			("tea", Some(50), Some(20), Some(30), None),
			(
				"beer",
				Some(500),
				Some(650),
				Some(-150),
				Some("Synthetic Hub")
			),
			(
				"gold",
				Some(9000),
				Some(4000),
				Some(5000),
				Some("Synthetic Hub")
			),
		]
	);
	assert_eq!(ledger.sales.profit, Some(4880));
	assert_eq!(ledger.sales.known_profit, Some(4880));
	assert_eq!(ledger.sales.units, Some(16));
	assert_eq!(ledger.purchases.credits, Some(0));
	assert_eq!(ledger.doubts, []);
}

#[test]
fn stolen_goods_the_black_market_and_a_missing_price_are_marked() {
	let mut fenced = sell("gold", 2, 100, 0);
	fenced["StolenGoods"] = json!(true);
	fenced["BlackMarket"] = json!(true);
	fenced["IllegalGoods"] = json!(true);
	let data = from_start(&[fenced, sell("gold", 1, 100, 60)]);
	let ledger = all(&data);
	let sale = ledger.trades[1].sale().unwrap();
	assert!(sale.stolen && sale.illegal && sale.black_market && sale.without_price_paid);
	assert_eq!(sale.profit, Some(200));
	let legal = ledger.trades[0].sale().unwrap();
	assert!(!legal.stolen && !legal.illegal && !legal.black_market && !legal.without_price_paid);
	let totals = &ledger.sales;
	assert_eq!((totals.stolen_sales, totals.black_market_sales), (1, 1));
	assert_eq!(totals.sales_without_price_paid, 1);
	assert_eq!(totals.credits_without_price_paid, Some(200));
	assert_eq!(totals.profit, Some(240));
}

#[test]
fn a_range_adds_up_its_own_trades() {
	let data = from_start(&[
		buy("gold", 10, 100),
		sell("gold", 5, 150, 100),
		sell("gold", 5, 200, 100),
	]);
	// From the start until before the end.
	let first = data.ledger(range(Some(2), Some(4)), false);
	assert_eq!(first.trades.len(), 2);
	assert_eq!(
		(first.purchases.credits, first.sales.profit),
		(Some(1000), Some(250))
	);
	let second = data.ledger(range(Some(4), None), false);
	assert_eq!((second.sales.sales, second.sales.profit), (1, Some(500)));
	assert_eq!(second.purchases.purchases, 0);
	let none = data.ledger(range(Some(30), Some(40)), false);
	assert_eq!((none.sales.sales, none.sales.profit), (0, Some(0)));
	// A record that waits can be a sale.
	let pending = data.ledger(range(Some(30), Some(40)), true);
	assert_eq!(pending.sales.profit, None);
}

#[test]
fn purchases_at_different_prices_leave_at_their_average() {
	let mut data = from_start(&[
		buy("gold", 10, 100),
		buy("gold", 30, 200),
		buy("beer", 2, 7),
	]);
	assert_eq!(
		cargo(&data),
		[
			("gold", Some(40), Some(7000), Some(7000)),
			("beer", Some(2), Some(14), Some(14)),
		]
	);
	assert_eq!(data.cargo(false)[0].average_price, Some(175));
	assert_eq!(cost(&data), Some(7014));
	apply(&mut data, &sell("gold", 15, 300, 175), 5);
	assert_eq!(cargo(&data)[0], ("gold", Some(25), Some(4375), Some(4375)));
	assert!(!data.cargo_totals(false).cost_is_estimated);
	// The rest is bought up again and sold in full.
	apply(&mut data, &buy("gold", 25, 225), 6);
	apply(&mut data, &sell("gold", 50, 300, 200), 7);
	apply(&mut data, &sell("beer", 2, 9, 7), 8);
	assert_eq!(cargo(&data), []);
	let totals = data.cargo_totals(false);
	assert_eq!((totals.units, totals.cost), (Some(0), Some(0)));
	assert_eq!(totals.doubts, []);
}

#[test]
fn many_partial_sales_lose_no_credit() {
	// 1,000 units at 3,333.334 on average.
	let mut data = from_start(&[buy("gold", 999, 3333), buy("gold", 1, 3667)]);
	for sequence in 4..1003 {
		apply(&mut data, &sell("gold", 1, 1, 3333), sequence);
	}
	assert_eq!(cargo(&data), [("gold", Some(1), Some(3333), Some(3333))]);
	assert_eq!(doubts(&data), []);
	assert!(data.cargo_totals(false).cost_is_estimated);
}

#[test]
fn cargo_without_a_price_leaves_the_cost_unknown() {
	let given = json!({"event":"MissionCompleted","MissionID":3,"CommodityReward":[{"Name":"$gold_name;","Count":4}]});
	let transferred = json!({"event":"CargoTransfer","Transfers":[{"Type":"gold","Count":4,"Direction":"toship"}]});
	for (event, units, origin) in [
		(mined("gold"), 1, Origin::Mined),
		(
			json!({"event":"CollectCargo","Type":"gold","Stolen":false}),
			1,
			Origin::Collected,
		),
		(given, 4, Origin::Mission),
		(transferred, 4, Origin::Transferred),
		(
			json!({"event":"PowerplayCollect","Power":"Synthetic","Type":"gold","Count":4}),
			4,
			Origin::Powerplay,
		),
	] {
		let mut data = from_start(&[buy("beer", 3, 10), event.clone()]);
		let rows = data.cargo(false);
		let gold = rows.iter().find(|row| row.commodity == "gold").unwrap();
		assert_eq!((gold.units, gold.cost), (Some(units), None), "{event}");
		assert_eq!(gold.known_cost, None, "{event}");
		assert_eq!(gold.unpriced, &BTreeSet::from([origin]), "{event}");
		let totals = data.cargo_totals(false);
		assert_eq!((totals.cost, totals.known_cost), (None, Some(30)));
		assert_eq!(totals.units, Some(3 + units));
		assert_eq!(totals.rows_with_unknown_cost, 1);
		assert_eq!(totals.doubts, [], "{event}");

		// Mixed with a purchase, only the purchase is known.
		apply(&mut data, &buy("gold", 10, 100), 4);
		assert_eq!(
			cargo(&data)[0],
			("gold", Some(units + 10), None, Some(1000))
		);
		// Which units were sold is unknown.
		apply(&mut data, &sell("gold", 2, 500, 90), 5);
		assert!(cargo(&data).contains(&("gold", Some(units + 8), None, None)));
		assert_eq!(doubts(&data), [], "{event}");
		// Once they are gone, the rest has a cost again.
		apply(&mut data, &sell("gold", units + 8, 500, 90), 6);
		assert_eq!(cost(&data), Some(30), "{event}");
	}
}

#[test]
fn stolen_cargo_is_kept_apart() {
	let stolen = json!({"event":"CollectCargo","Type":"gold","Stolen":true});
	let mut data = from_start(&[buy("gold", 10, 100), stolen]);
	assert_eq!(
		data.cargo(false)
			.iter()
			.map(|row| (row.stack, row.units, row.cost))
			.collect::<Vec<_>>(),
		[
			(Stack::Legal, Some(10), Some(1000)),
			(Stack::Stolen, Some(1), None),
		]
	);
	let mut fenced = sell("gold", 1, 100, 0);
	fenced["StolenGoods"] = json!(true);
	let mut after = data.clone();
	apply(&mut after, &fenced, 4);
	assert_eq!(cost(&after), Some(1000));
	assert_eq!(doubts(&after), []);
	// The event doesn't say which one was jettisoned.
	let ejected = json!({"event":"EjectCargo","Type":"gold","Count":1,"Abandoned":true});
	apply(&mut data, &ejected, 4);
	assert_eq!(cost(&data), None);
	assert!(data.cargo(false).iter().all(|row| row.units.is_none()));
}

#[test]
fn cargo_that_leaves_without_a_sale_takes_its_cost() {
	for event in [
		json!({"event":"EjectCargo","Type":"Gold","Count":4,"Abandoned":false}),
		json!({"event":"ColonisationContribution","MarketID":7,"Contributions":[{"Name":"$Gold_name;","Amount":4}]}),
		json!({"event":"CargoTransfer","Transfers":[{"Type":"gold","Count":4,"Direction":"tocarrier"}]}),
		json!({"event":"CargoTransfer","Transfers":[{"Type":"gold","Count":4,"Direction":"tosrv"}]}),
		json!({"event":"CargoDepot","MissionID":3,"UpdateType":"Deliver","CargoType":"Gold","Count":4}),
		json!({"event":"MissionCompleted","MissionID":3,"Commodity":"$Gold_Name;","Count":4}),
		json!({"event":"EngineerContribution","Engineer":"Synthetic","Type":"Commodity","Commodity":"gold","Quantity":4}),
		json!({"event":"TechnologyBroker","BrokerType":"human","Commodities":[{"Name":"gold","Count":4}]}),
		json!({"event":"SearchAndRescue","Name":"gold","Count":4,"Reward":1}),
	] {
		let data = from_start(&[buy("gold", 10, 100), event.clone()]);
		assert_eq!(
			cargo(&data),
			[("gold", Some(6), Some(600), Some(600))],
			"{event}"
		);
		assert_eq!(doubts(&data), [], "{event}");
		assert_eq!(all(&data).sales.sales, 0, "{event}");
	}
}

#[test]
fn a_mission_takes_its_cargo_once() {
	let delivered = json!({"event":"CargoDepot","MissionID":3,"UpdateType":"Deliver","CargoType":"Gold","Count":4});
	let completed =
		json!({"event":"MissionCompleted","MissionID":3,"Commodity":"$Gold_Name;","Count":4});
	let data = from_start(&[buy("gold", 10, 100), delivered, completed]);
	assert_eq!(cargo(&data), [("gold", Some(6), Some(600), Some(600))]);

	let collected = json!({"event":"CargoDepot","MissionID":4,"UpdateType":"Collect","CargoType":"Tea","Count":4});
	let wing = json!({"event":"CargoDepot","MissionID":4,"UpdateType":"WingUpdate"});
	let data = from_start(&[collected, wing]);
	assert_eq!(data.cargo(false)[0].stack, Stack::Mission);
	assert_eq!(cargo(&data), [("tea", Some(4), None, None)]);
}

#[test]
fn an_accepted_delivery_may_have_filled_the_hold() {
	let accepted = |name: &str| json!({"event":"MissionAccepted","MissionID":3,"Name":name,"Commodity":"$Tea_Name;","Count":4});
	let data = from_start(&[buy("gold", 1, 100), accepted("Mission_Delivery_Boom")]);
	assert_eq!(cargo(&data)[1], ("tea", None, None, None));
	assert_eq!(data.cargo_totals(false).units, None);
	assert_eq!(cost(&data), None);
	for needs in ["Mission_Collect", "Mission_DeliveryWing_Boom"] {
		let data = from_start(&[buy("gold", 1, 100), accepted(needs)]);
		assert_eq!(cost(&data), Some(100), "{needs}");
	}
}

#[test]
fn limpets_are_neither_cargo_nor_a_missing_unit() {
	let data = from_start(&[
		buy("gold", 1, 100),
		json!({"event":"BuyDrones","Type":"Drones","Count":4,"BuyPrice":101,"TotalCost":404}),
		cargo_count(5),
		json!({"event":"EjectCargo","Type":"drones","Count":1,"Abandoned":true}),
		cargo_list(&[("drones", 3), ("gold", 1)]),
	]);
	assert_eq!(cargo(&data), [("gold", Some(1), Some(100), Some(100))]);
	assert_eq!(doubts(&data), []);
	assert_eq!(data.cargo_totals(false).latest_count.unwrap().units, 4);
}

#[test]
fn an_empty_hold_settles_everything_that_was_missed() {
	let torn = Value::Null;
	let mut data = reduce(&[buy("gold", 10, 100), torn, buy("beer", 1, 5)]);
	assert_eq!(
		doubts(&data),
		[CargoDoubt::StartUnknown, CargoDoubt::UnreadableLine]
	);
	let totals = data.cargo_totals(false);
	assert_eq!((totals.units, totals.cost), (None, None));
	assert_eq!(totals.known_cost, Some(1005));
	apply(&mut data, &cargo_count(0), 5);
	apply(&mut data, &buy("tea", 2, 50), 6);
	assert_eq!(cargo(&data), [("tea", Some(2), Some(100), Some(100))]);
	assert_eq!(cost(&data), Some(100));
	let totals = data.cargo_totals(false);
	assert_eq!(totals.doubts, []);
	assert_eq!(totals.settled_by.unwrap().event, "Cargo");
	// Records that wait can be about cargo.
	assert_eq!(data.cargo_totals(true).cost, None);
	assert_eq!(data.cargo(true)[0].cost, None);
}

#[test]
fn a_full_list_settles_what_is_aboard_and_not_what_a_missed_purchase_cost() {
	let list = cargo_list(&[("gold", 10), ("tea", 5)]);
	let events = [buy("gold", 10, 100), buy("beer", 1, 5), list.clone()];
	// Nothing was missed, so gold keeps its cost. No event explains the tea.
	let known = from_start(&events);
	assert_eq!(
		cargo(&known),
		[
			("gold", Some(10), Some(1000), Some(1000)),
			("tea", Some(5), None, None),
		]
	);
	assert_eq!(doubts(&known), []);
	// Another purchase can be missing, also when the units agree.
	let unknown = reduce(&events);
	assert_eq!(
		cargo(&unknown),
		[("gold", Some(10), None, None), ("tea", Some(5), None, None)]
	);
	let totals = unknown.cargo_totals(false);
	assert_eq!((totals.units, totals.doubts), (Some(15), vec![]));
	// The SRV has a hold of its own.
	let mut srv = list;
	srv["Vessel"] = json!("SRV");
	let data = from_start(&[buy("gold", 1, 100), srv]);
	assert_eq!(cost(&data), Some(100));
}

#[test]
fn a_list_keeps_stolen_and_mission_cargo_apart() {
	let mut list = cargo_list(&[("gold", 5), ("gold", 3)]);
	list["Inventory"][0]["Stolen"] = json!(2);
	list["Inventory"][1]["MissionID"] = json!(9);
	let data = reduce(&[list]);
	let rows = data.cargo(false);
	let mut stacks: Vec<_> = rows.iter().map(|row| (row.stack, row.units)).collect();
	stacks.sort();
	assert_eq!(
		stacks,
		[
			(Stack::Legal, Some(3)),
			(Stack::Stolen, Some(2)),
			(Stack::Mission, Some(3)),
		]
	);
}

#[test]
fn a_missed_purchase_shows_in_a_later_sale() {
	// More was sold than bought.
	let short = from_start(&[buy("gold", 10, 100), sell("gold", 12, 150, 100)]);
	assert_eq!(doubts(&short), [CargoDoubt::MoreThanKnown]);
	assert_eq!(cost(&short), None);
	// The profit is stated by the game all the same.
	assert_eq!(all(&short).sales.profit, Some(600));
	assert_eq!(all(&short).doubts, []);

	// The game knows another average.
	let mut other = from_start(&[buy("gold", 10, 100), sell("gold", 5, 150, 130)]);
	assert_eq!(doubts(&other), [CargoDoubt::PriceDisagrees]);
	assert_eq!(cargo(&other), [("gold", Some(5), None, Some(500))]);
	// A whole number can be off by one.
	let rounded = from_start(&[
		buy("gold", 1, 100),
		buy("gold", 1, 101),
		sell("gold", 1, 9, 101),
	]);
	assert_eq!(doubts(&rounded), []);

	apply(&mut other, &cargo_count(0), 4);
	assert_eq!(cost(&other), Some(0));
}

#[test]
fn a_lower_count_shows_that_cargo_left_unseen() {
	let mut data = from_start(&[buy("gold", 10, 100), cargo_count(7)]);
	assert_eq!(doubts(&data), [CargoDoubt::FewerAboard]);
	assert_eq!(cost(&data), None);
	// It stays in doubt after the next purchase.
	apply(&mut data, &buy("gold", 5, 100), 4);
	assert_eq!(doubts(&data), [CargoDoubt::FewerAboard]);
	apply(&mut data, &cargo_list(&[("gold", 12)]), 5);
	assert_eq!(doubts(&data), []);
	assert_eq!(cargo(&data), [("gold", Some(12), None, None)]);
}

#[test]
fn a_count_can_come_just_before_or_after_the_change() {
	let time = "2026-01-01T01:00:00Z";
	for (first, second) in [
		(sell("gold", 6, 150, 100), cargo_count(4)),
		(cargo_count(4), sell("gold", 6, 150, 100)),
	] {
		let data = from_start(&[buy("gold", 10, 100), at(time, first), at(time, second)]);
		assert_eq!(cargo(&data), [("gold", Some(4), Some(400), Some(400))]);
		assert_eq!(doubts(&data), []);
	}
	for (first, second) in [
		(sell("gold", 10, 150, 100), cargo_count(0)),
		(cargo_count(0), sell("gold", 10, 150, 100)),
	] {
		let data = from_start(&[buy("gold", 10, 100), at(time, first), at(time, second)]);
		assert_eq!(cost(&data), Some(0));
		assert_eq!(all(&data).sales.profit, Some(500));
	}
	let handed_in =
		json!({"event":"MissionCompleted","MissionID":3,"Commodity":"$Gold_Name;","Count":10});
	let data = from_start(&[
		buy("gold", 10, 100),
		at(time, cargo_count(0)),
		at(time, handed_in),
	]);
	assert_eq!(cost(&data), Some(0));
	// Much later, something came aboard unseen.
	let data = from_start(&[cargo_count(0), sell("gold", 10, 150, 100)]);
	assert_eq!(doubts(&data), [CargoDoubt::MoreThanKnown]);
}

#[test]
fn losing_the_ship_costs_the_cargo() {
	let data = from_start(&[
		in_ship(),
		buy("gold", 10, 100),
		died(),
		resurrect("rebuy"),
		buy("beer", 1, 5),
	]);
	let death = data.last_death().unwrap();
	assert_eq!(death.rule, DeathRule::CargoLost);
	assert_eq!((death.units, death.cost), (Some(10), Some(1000)));
	assert_eq!(cargo(&data), [("beer", Some(1), Some(5), Some(5))]);
	assert_eq!(cost(&data), Some(5));
	// A lost hold is empty, whatever was missed before.
	let unknown = reduce(&[in_ship(), buy("gold", 10, 100), Value::Null, died()]);
	assert_eq!(cost(&unknown), Some(0));
	let death = unknown.last_death().unwrap();
	assert_eq!((death.cost, death.known_cost), (None, Some(1000)));
}

#[test]
fn a_death_elsewhere_or_a_way_back_with_the_ship_is_uncertain() {
	for events in [
		vec![on_foot(), buy("gold", 10, 100), died(), resurrect("rebuy")],
		vec![buy("gold", 10, 100), died(), resurrect("recover")],
		vec![in_ship(), buy("gold", 10, 100), died(), resurrect("rejoin")],
	] {
		let mut data = from_start(&events);
		assert_eq!(
			data.last_death().unwrap().rule,
			DeathRule::PossiblyLost,
			"{events:?}"
		);
		assert_eq!(
			cargo(&data),
			[("gold", Some(10), None, Some(1000))],
			"{events:?}"
		);
		assert_eq!(doubts(&data), [CargoDoubt::UncertainDeath], "{events:?}");
		// The list at the next game start says that it was kept.
		apply(&mut data, &cargo_list(&[("gold", 10)]), 9);
		assert_eq!(cost(&data), Some(1000), "{events:?}");
	}
	// It is only clear afterwards that the ship was lost.
	let data = from_start(&[buy("gold", 10, 100), died(), resurrect("rebuy")]);
	assert_eq!(data.last_death().unwrap().rule, DeathRule::CargoLost);
	assert_eq!(cost(&data), Some(0));
	// Nothing was aboard.
	assert_eq!(doubts(&from_start(&[on_foot(), died()])), []);
}

#[test]
fn a_line_missed_around_a_death_stays_in_doubt() {
	let data = from_start(&[
		in_ship(),
		buy("gold", 10, 100),
		died(),
		Value::Null,
		resurrect("rejoin"),
	]);
	assert_eq!(
		doubts(&data),
		[CargoDoubt::UnreadableLine, CargoDoubt::UncertainDeath]
	);
	// The new ship is empty at that time.
	let data = from_start(&[in_ship(), died(), Value::Null, resurrect("rebuy")]);
	assert_eq!(doubts(&data), []);
}

#[test]
fn unusable_parts_are_unknown_and_never_zero() {
	let mut unread = sell("gold", 2, 100, 50);
	unread["AvgPricePaid"] = json!("50");
	let data = from_start(&[unread, sell("gold", 1, 100, 40)]);
	let ledger = all(&data);
	assert_eq!(ledger.trades[1].sale().unwrap().profit, None);
	assert_eq!(ledger.trades[1].credits, Some(200));
	assert_eq!(ledger.sales.profit, None);
	assert_eq!(ledger.sales.known_profit, Some(60));
	assert_eq!(ledger.sales.sales_with_unknown_profit, 1);
	assert_eq!(ledger.sales.credits, Some(300));
	assert_eq!(ledger.doubts, [TradeDoubt::MalformedEvent]);
	assert_eq!(data.omissions().invalid_events, 1);

	let mut unpriced = buy("gold", 10, 100);
	unpriced["TotalCost"] = json!(-1);
	let data = from_start(&[unpriced, buy("gold", 1, 7)]);
	assert_eq!(cargo(&data), [("gold", Some(11), None, Some(7))]);
	assert_eq!(doubts(&data), [CargoDoubt::MalformedEvent]);
	assert_eq!(all(&data).purchases.credits, None);
	assert_eq!(all(&data).purchases.units, Some(11));

	for broken in [
		json!({"event":"MarketSell"}),
		json!({"event":"MarketBuy","Type":"gold","Count":0,"BuyPrice":1,"TotalCost":0}),
		json!({"event":"CollectCargo","Type":7}),
		json!({"event":"CargoTransfer","Transfers":[{"Type":"gold","Count":1,"Direction":"away"}]}),
		json!({"event":"Cargo","Vessel":"Ship","Count":3,"Inventory":[{"Name":"gold","Count":2}]}),
		json!({"event":"Cargo","Vessel":"Ship","Count":"3"}),
	] {
		let data = from_start(&[buy("beer", 1, 5), broken.clone()]);
		assert_eq!(doubts(&data), [CargoDoubt::MalformedEvent], "{broken}");
		assert_eq!(cost(&data), None, "{broken}");
		assert_eq!(data.omissions().invalid_events, 1, "{broken}");
	}
}

#[test]
fn a_missed_record_puts_only_its_own_time_in_doubt() {
	let data = from_start(&[
		sell("gold", 1, 100, 60),
		in_ship(),
		Value::Null,
		in_ship(),
		sell("gold", 1, 100, 60),
	]);
	let doubts = |from, to| data.ledger(range(from, to), false).doubts;
	assert_eq!(doubts(None, None), [TradeDoubt::UnreadableLine]);
	assert_eq!(doubts(Some(5), Some(6)), [TradeDoubt::UnreadableLine]);
	assert_eq!(doubts(None, Some(3)), []);
	assert_eq!(doubts(Some(7), None), []);
	// An empty range that can lack a sale has no known profit.
	let empty = data.ledger(range(Some(4), Some(5)), false);
	assert_eq!((empty.sales.sales, empty.sales.profit), (0, None));

	// The latest record of all is the one that is missing.
	let open = from_start(&[Value::Null]);
	let later = open.ledger(range(Some(50), None), false);
	assert_eq!(later.doubts, [TradeDoubt::UnreadableLine]);

	// Nothing is known from before the first record.
	let late = reduce(&[in_ship(), sell("gold", 1, 100, 60)]);
	assert_eq!(all(&late).doubts, [TradeDoubt::StartUnknown]);
	let after = late.ledger(range(Some(2), None), false);
	assert_eq!((after.sales.profit, after.doubts), (Some(40), vec![]));
}

#[test]
fn a_trade_without_a_time_belongs_to_no_bounded_range() {
	let data = from_start(&[at("yesterday", sell("gold", 1, 100, 60))]);
	assert_eq!(all(&data).sales.profit, Some(40));
	let bounded = data.ledger(range(Some(30), None), false);
	assert_eq!(bounded.sales.profit, None);
	assert_eq!(bounded.doubts, [TradeDoubt::MalformedEvent]);
}

#[test]
fn a_reset_or_another_commander_starts_over() {
	let events = [
		json!({"event":"Commander","Name":"Synthetic"}),
		buy("gold", 10, 100),
		json!({"event":"LoadGame","Commander":"SYNTHETIC"}),
	];
	assert_eq!(all(&reduce(&events)).purchases.purchases, 1);
	for kind in ["ClearSavedGame", "NewCommander"] {
		let mut events = events.to_vec();
		events.push(json!({"event":kind,"Name":"Synthetic"}));
		let data = reduce(&events);
		assert_eq!(cost(&data), Some(0), "{kind}");
		assert_eq!(all(&data).sales.profit, Some(0), "{kind}");
		assert_eq!(all(&data).purchases.purchases, 0, "{kind}");
	}
	let mut events = events.to_vec();
	events.push(json!({"event":"LoadGame","Commander":"Synthetic Other"}));
	let data = reduce(&events);
	assert_eq!(cost(&data), None);
	assert_eq!(doubts(&data), [CargoDoubt::StartUnknown]);
	assert_eq!(all(&data).trades.len(), 0);
	assert_eq!(all(&data).doubts, [TradeDoubt::StartUnknown]);
}

#[test]
fn the_bounds_drop_old_trades_and_new_commodities_and_say_so() {
	let limits = Limits {
		trades: 2,
		cargo: 2,
	};
	let data = reduce_with(
		limits,
		&[
			new_commander(),
			buy("gold", 1, 100),
			buy("beer", 1, 5),
			buy("tea", 1, 9),
			buy("gold", 1, 100),
		],
	);
	assert_eq!(data.omissions().older_trades, 2);
	assert_eq!(all(&data).trades.len(), 2);
	assert_eq!(all(&data).doubts, [TradeDoubt::LimitReached]);
	// The dropped trades were before this range.
	let kept = data.ledger(range(Some(4), None), false);
	assert_eq!((kept.purchases.credits, kept.doubts), (Some(109), vec![]));
	assert_eq!(doubts(&data), [CargoDoubt::LimitReached]);
	let known: Vec<_> = cargo(&data).iter().map(|row| row.0).collect();
	assert_eq!(known, ["gold", "beer"]);
}

#[test]
fn sums_that_do_not_fit_are_unknown() {
	let mut huge = buy("gold", 1, 1);
	huge["TotalCost"] = json!(u64::MAX);
	let data = from_start(&[huge.clone(), huge]);
	assert_eq!(cargo(&data), [("gold", Some(2), None, None)]);
	assert_eq!(cost(&data), None);
	assert_eq!(all(&data).purchases.credits, None);
	let data = from_start(&[sell("gold", 1, u64::MAX, 0), sell("gold", 2, 1, u64::MAX)]);
	assert_eq!(all(&data).sales.profit, None);
}
