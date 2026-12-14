//! Synthetic journals only.
use super::*;
use serde_json::json;

const ALPHA: u64 = 100;
const BETA: u64 = 200;

fn time(minute: u64) -> String {
	format!("2026-01-01T00:{minute:02}:00Z")
}

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`.
fn reduce_with(limits: Limits, events: &[Value]) -> OwnedShips {
	let mut data = OwnedShips::with_limits(limits);
	for (index, event) in events.iter().enumerate() {
		next(&mut data, index as u64 + 1, event);
	}
	data
}

/// `null` stands for an unreadable line.
fn next(data: &mut OwnedShips, sequence: u64, event: &Value) {
	if event.is_null() {
		data.unreadable_line(sequence);
		return;
	}
	let mut event = event.clone();
	event["timestamp"] = json!(time(sequence));
	data.apply(&event, sequence);
}

fn reduce(events: &[Value]) -> OwnedShips {
	reduce_with(LIMITS, events)
}

/// Adds fields to an event.
fn with(mut event: Value, fields: Value) -> Value {
	let Value::Object(fields) = fields else {
		panic!("an object of fields");
	};
	event.as_object_mut().unwrap().extend(fields);
	event
}

fn market(id: u64) -> Value {
	let name = if id == ALPHA { "Alpha" } else { "Beta" };
	json!({"MarketID":id, "StarSystem":name, "StationName":format!("{name} Port")})
}

fn docked(id: u64) -> Value {
	with(json!({"event":"Docked"}), market(id))
}

fn here(id: u64, ship_type: &str) -> Value {
	json!({"ShipID":id, "ShipType":ship_type, "Value":1000, "Hot":false})
}

fn remote(id: u64, ship_type: &str, at: u64) -> Value {
	json!({"ShipID":id, "ShipType":ship_type, "Name":" ", "Value":1000, "Hot":false,
		"StarSystem":market(at)["StarSystem"], "ShipMarketID":at,
		"TransferPrice":50, "TransferTime":600})
}

fn in_transit(id: u64, ship_type: &str) -> Value {
	json!({"ShipID":id, "ShipType":ship_type, "Name":"", "Value":1000, "InTransit":true})
}

fn list(at: u64, here: &[Value], remote: &[Value]) -> Value {
	with(
		json!({"event":"StoredShips", "ShipsHere":here, "ShipsRemote":remote}),
		market(at),
	)
}

fn loadout(id: u64, ship_type: &str) -> Value {
	json!({"event":"Loadout", "Ship":ship_type, "ShipID":id, "ShipName":" ", "ShipIdent":"AB-1",
	"HullHealth":1.0, "UnladenMass":280.5, "CargoCapacity":64, "MaxJumpRange":31.5,
	"FuelCapacity":{"Main":16.0,"Reserve":0.6}, "Rebuy":5000,
	"Modules":[
		{"Slot":"PowerPlant", "Item":"int_powerplant_size4_class5", "On":true, "Priority":1,
			"Health":1.0, "Engineering":{"Engineer":"Synthetic", "EngineerID":1,
			"BlueprintID":2, "BlueprintName":"PowerPlant_Boosted", "Level":3, "Quality":0.5,
			"ExperimentalEffect":"special_powerplant_highcharge",
			"ExperimentalEffect_Localised":"Monstered", "Modifiers":[]}},
		{"Slot":"MainEngines", "Item":"int_engine_size4_class5", "On":true, "Priority":0,
			"Health":0.9, "Value":100},
	]})
}

fn swap(id: u64, ship_type: &str, old: u64, old_type: &str, at: u64) -> Value {
	json!({"event":"ShipyardSwap", "ShipType":ship_type, "ShipID":id,
		"StoreOldShip":old_type, "StoreShipID":old, "MarketID":at})
}

fn transfer(id: u64, ship_type: &str, from: u64, to: u64) -> Value {
	json!({"event":"ShipyardTransfer", "ShipType":ship_type, "ShipID":id, "System":"Beta",
		"ShipMarketID":from, "Distance":9.5, "TransferPrice":50, "TransferTime":600,
		"MarketID":to})
}

fn module_event(kind: &str, ship: u64) -> Value {
	json!({"event":kind, "MarketID":ALPHA, "Ship":"adder", "ShipID":ship})
}

fn stored_modules(items: &[Value]) -> Value {
	with(
		json!({"event":"StoredModules", "Items":items}),
		market(ALPHA),
	)
}

/// Kind, system, station and market of one ship's place.
fn place(data: &OwnedShips, id: u64) -> (PlaceKind, Option<String>, Option<String>, Option<u64>) {
	let place = data.ship(id).unwrap().place;
	(
		place.kind,
		place.star_system,
		place.station_name,
		place.market_id,
	)
}

fn at(kind: PlaceKind, id: u64) -> (PlaceKind, Option<String>, Option<String>, Option<u64>) {
	let text = |key: &str| market(id)[key].as_str().map(str::to_owned);
	(kind, text("StarSystem"), text("StationName"), Some(id))
}

const NOWHERE: (PlaceKind, Option<String>, Option<String>, Option<u64>) =
	(PlaceKind::Unknown, None, None, None);

fn ids(data: &OwnedShips) -> Vec<u64> {
	data.ships().iter().map(|ship| ship.ship_id).collect()
}

fn active(data: &OwnedShips) -> Option<u64> {
	data.active().map(|active| active.ship_id)
}

fn former(data: &OwnedShips) -> Vec<(u64, FormerReason)> {
	data.former_ships()
		.map(|ship| (ship.ship_id, ship.reason))
		.collect()
}

#[test]
fn a_list_and_a_loadout_give_every_ship_its_place() {
	let data = reduce(&[
		docked(ALPHA),
		loadout(1, "Python"),
		docked(BETA),
		docked(ALPHA),
		list(
			ALPHA,
			&[with(
				here(3, "Adder"),
				json!({"Name":"Tug","ShipType_Localised":"Adder"}),
			)],
			&[remote(2, "asp", BETA), in_transit(4, "hauler")],
		),
	]);
	assert_eq!(ids(&data), [1, 2, 3, 4]);
	assert_eq!(active(&data), Some(1));
	assert_eq!(place(&data, 1), at(PlaceKind::Flown, ALPHA));
	assert_eq!(place(&data, 2), at(PlaceKind::Stored, BETA));
	assert_eq!(place(&data, 3), at(PlaceKind::Stored, ALPHA));
	assert_eq!(place(&data, 4), (PlaceKind::InTransit, None, None, None));
	let [first, second, third, _] = data.ships().try_into().unwrap();
	assert!(first.active && !second.active);
	assert_eq!(first.ship_type, "python");
	assert_eq!((first.name, first.ident), (None, Some("AB-1".into())));
	assert_eq!(second.place.transfer_price, Some(50));
	assert_eq!(second.place.transfer_time_seconds, Some(600));
	assert_eq!(second.name, None);
	assert_eq!(third.name.as_deref(), Some("Tug"));
	assert_eq!(third.place.transfer_price, None);
	assert_eq!(
		json!(third.last_listing),
		json!({"value":1000, "hot":false, "source":{
			"event":"StoredShips", "sequence":"5", "observed_at":time(5)}})
	);
	assert!(!data.ships_may_be_outdated());
	assert_eq!(data.omissions(), Omissions::default());
}

#[test]
fn a_loadout_reports_its_figures_and_the_engineering() {
	let data = reduce(&[loadout(1, "python")]);
	let summary = data.ship(1).unwrap().loadout.unwrap();
	assert_eq!(summary.cargo_capacity, Some(64));
	assert_eq!(summary.max_jump_range_ly, Some(31.5));
	assert_eq!(summary.fuel_capacity_main, Some(16.0));
	assert_eq!(summary.rebuy, Some(5000));
	assert_eq!(summary.modules_value, None);
	assert_eq!(summary.module_count, 2);
	assert!(!summary.may_be_outdated);
	let [plant, engines] = data.fitted_modules(1) else {
		panic!("two modules");
	};
	assert_eq!(
		json!(plant.engineering),
		json!({"blueprint_name":"PowerPlant_Boosted", "level":3, "quality":0.5,
			"experimental_effect":"special_powerplant_highcharge",
			"experimental_effect_name":"Monstered", "engineer":"Synthetic"})
	);
	assert_eq!(engines.engineering, None);
	assert_eq!(engines.value, Some(100));
	// Nothing says where the ship is, and no list says what else is owned.
	assert_eq!(place(&data, 1), NOWHERE);
	assert!(data.ships_may_be_outdated());
	assert_eq!(data.fitted_modules(2), []);
}

#[test]
fn the_active_ship_follows_its_own_movements_only() {
	let jump = |system: &str| json!({"event":"FSDJump", "StarSystem":system});
	let mut events = vec![docked(ALPHA), loadout(1, "python")];
	events.push(json!({"event":"Undocked", "MarketID":ALPHA, "StationName":"Alpha Port"}));
	let system = |name: &str| (PlaceKind::Flown, Some(name.to_owned()), None, None);
	assert_eq!(place(&reduce(&events), 1), system("Alpha"));
	events.push(jump("Gamma"));
	assert_eq!(place(&reduce(&events), 1), system("Gamma"));
	for elsewhere in [
		with(docked(BETA), json!({"Taxi":true})),
		with(jump("Delta"), json!({"Multicrew":true})),
		json!({"event":"Location", "StarSystem":"Delta", "OnFoot":true}),
		json!({"event":"Undocked", "Taxi":true}),
	] {
		events.push(elsewhere);
		assert_eq!(place(&reduce(&events), 1), system("Gamma"));
	}
	events.push(with(
		json!({"event":"Location", "Docked":true}),
		market(BETA),
	));
	assert_eq!(place(&reduce(&events), 1), at(PlaceKind::Flown, BETA));
}

#[test]
fn swaps_apply_before_the_next_list() {
	let mut data = reduce(&[
		docked(ALPHA),
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		swap(2, "asp", 1, "Python", ALPHA),
	]);
	assert_eq!(active(&data), Some(2));
	assert_eq!(place(&data, 1), at(PlaceKind::Stored, ALPHA));
	assert_eq!(place(&data, 2), at(PlaceKind::Flown, ALPHA));
	assert_eq!(data.ship(1).unwrap().place.source.event, "ShipyardSwap");
	// The last Loadout of a stored ship is kept, with its own time.
	let kept = data.ship(1).unwrap().loadout.unwrap();
	assert_eq!(kept.source.evidence.sequence, 2);
	let before = data.ships();
	next(&mut data, 5, &list(ALPHA, &[here(1, "python")], &[]));
	let places = |ships: &[ShipRow]| -> Vec<_> {
		let key = |ship: &ShipRow| (ship.ship_id, ship.place.kind, ship.place.market_id);
		ships.iter().map(key).collect()
	};
	assert_eq!(places(&before), places(&data.ships()));
	assert_eq!(former(&data), []);
}

#[test]
fn a_swap_can_sell_the_old_ship() {
	let data = reduce(&[
		docked(ALPHA),
		loadout(1, "python"),
		json!({"event":"ShipyardSwap", "ShipType":"asp", "ShipID":2,
			"SellOldShip":"python", "SellShipID":1, "MarketID":ALPHA}),
	]);
	assert_eq!(ids(&data), [2]);
	assert_eq!(former(&data), [(1, FormerReason::Sold)]);
	let sold = data.former_ships().next().unwrap();
	assert_eq!(sold.last_place.market_id, Some(ALPHA));
	assert_eq!(sold.last_place.station_name.as_deref(), Some("Alpha Port"));
}

#[test]
fn a_bought_ship_gets_its_id_from_the_next_event() {
	let buy = |fields| {
		with(
			json!({"event":"ShipyardBuy", "ShipType":"asp", "ShipPrice":9, "MarketID":ALPHA}),
			fields,
		)
	};
	let stored = buy(json!({"StoreOldShip":"python", "StoreShipID":1}));
	let mut data = reduce(&[docked(ALPHA), loadout(1, "python"), stored]);
	assert_eq!(active(&data), None);
	assert_eq!(place(&data, 1), at(PlaceKind::Stored, ALPHA));
	let new = json!({"event":"ShipyardNew", "ShipType":"asp", "NewShipID":2});
	next(&mut data, 4, &new);
	assert_eq!(active(&data), Some(2));
	assert_eq!(ids(&data), [2, 1]);
	assert_eq!(place(&data, 2), at(PlaceKind::Flown, ALPHA));
	assert_eq!(data.ship(2).unwrap().loadout, None);

	let sold = buy(json!({"SellOldShip":"python", "SellShipID":1}));
	let data = reduce(&[docked(ALPHA), loadout(1, "python"), sold, new]);
	assert_eq!(ids(&data), [2]);
	assert_eq!(former(&data), [(1, FormerReason::Sold)]);
}

#[test]
fn a_redeemed_ship_waits_until_a_list_places_it() {
	let mut data = reduce(&[
		docked(ALPHA),
		loadout(1, "python"),
		json!({"event":"ShipyardRedeem", "ShipType":"asp", "BundleID":1, "MarketID":ALPHA}),
		json!({"event":"ShipRedeemed", "ShipType":"asp", "NewShipID":2}),
	]);
	assert_eq!(active(&data), Some(1));
	assert_eq!(place(&data, 2), NOWHERE);
	next(&mut data, 5, &list(ALPHA, &[here(2, "asp")], &[]));
	assert_eq!(place(&data, 2), at(PlaceKind::Stored, ALPHA));
}

#[test]
fn a_sold_ship_and_a_new_one_with_its_id_stay_apart() {
	let sale = json!({"event":"ShipyardSell", "ShipType":"asp", "SellShipID":2, "ShipPrice":9,
		"MarketID":ALPHA});
	let mut data = reduce(&[
		loadout(2, "asp"),
		swap(1, "python", 2, "asp", ALPHA),
		json!({"event":"SetUserShipName", "Ship":"asp", "ShipID":2,
			"UserShipName":"Old", "UserShipId":"OL-1"}),
		sale,
	]);
	assert_eq!(ids(&data), [1]);
	let sold = data.former_ships().next().unwrap();
	assert_eq!(
		(sold.reason, sold.name.as_deref()),
		(FormerReason::Sold, Some("Old"))
	);
	assert_eq!(sold.source.event, "ShipyardSell");
	// The same type and ID again: nothing of the old ship carries over.
	next(&mut data, 5, &list(ALPHA, &[here(2, "asp")], &[]));
	let ship = data.ship(2).unwrap();
	assert_eq!((ship.name, ship.loadout), (None, None));
	assert_eq!(former(&data), [(2, FormerReason::Sold)]);
}

#[test]
fn another_type_under_a_known_id_is_another_ship() {
	let data = reduce(&[
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		list(ALPHA, &[here(2, "hauler")], &[]),
	]);
	assert_eq!(data.ship(2).unwrap().ship_type, "hauler");
	assert_eq!(former(&data), [(2, FormerReason::IdReused)]);
	// A purchase under a known ID is new even when the type matches.
	let new = json!({"event":"ShipyardNew", "ShipType":"asp", "NewShipID":1});
	let data = reduce(&[loadout(1, "asp"), loadout(2, "python"), new.clone()]);
	assert_eq!(data.ship(1).unwrap().loadout, None);
	assert_eq!(former(&data), [(1, FormerReason::IdReused)]);
	// Unless the new ship is boarded already.
	let data = reduce(&[loadout(1, "asp"), new]);
	assert!(data.ship(1).unwrap().loadout.is_some());
	assert_eq!(former(&data), []);
}

#[test]
fn a_ship_that_a_list_leaves_out_is_reported() {
	let mut data = reduce(&[
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		list(BETA, &[], &[]),
	]);
	assert_eq!(ids(&data), [1]);
	assert_eq!(former(&data), [(2, FormerReason::NotListed)]);
	// It was there after all.
	next(&mut data, 4, &list(ALPHA, &[here(2, "asp")], &[]));
	assert_eq!(ids(&data), [1, 2]);
	assert_eq!(former(&data), []);
}

#[test]
fn a_transfer_keeps_its_destination_until_a_list_shows_the_arrival() {
	let mut data = reduce(&[
		docked(ALPHA),
		loadout(1, "python"),
		list(ALPHA, &[], &[remote(2, "asp", BETA)]),
		transfer(2, "asp", BETA, ALPHA),
	]);
	let check = |data: &OwnedShips| {
		assert_eq!(place(data, 2), at(PlaceKind::InTransit, ALPHA));
		let place = data.ship(2).unwrap().place;
		assert_eq!(place.arrival_due_at, Some(time(14)));
		assert_eq!(place.transfer_price, None);
		assert_eq!(place.source.event, "ShipyardTransfer");
	};
	check(&data);
	next(&mut data, 5, &list(ALPHA, &[], &[in_transit(2, "asp")]));
	check(&data);
	// Passing the due time alone is no evidence of the arrival.
	next(&mut data, 20, &docked(BETA));
	check(&data);
	next(&mut data, 21, &list(BETA, &[], &[remote(2, "asp", ALPHA)]));
	assert_eq!(place(&data, 2), at(PlaceKind::Stored, ALPHA));
	assert_eq!(data.ship(2).unwrap().place.arrival_due_at, None);
}

/// After a taxi ride, the list includes the ship flown last. A swap then names
/// it as stored although it is on its way or somewhere else.
#[test]
fn a_taxi_ride_leaves_the_ship_where_it_was() {
	let ride = [
		docked(ALPHA),
		loadout(1, "python"),
		with(docked(BETA), json!({"Taxi":true})),
		list(BETA, &[here(2, "asp")], &[remote(1, "python", ALPHA)]),
	];
	let mut data = reduce(&ride);
	assert_eq!(active(&data), None);
	assert_eq!(place(&data, 1), at(PlaceKind::Stored, ALPHA));
	let mut back = data.clone();
	next(&mut back, 5, &loadout(1, "python"));
	assert_eq!(active(&back), Some(1));
	assert_eq!(place(&back, 1), at(PlaceKind::Flown, ALPHA));

	next(&mut data, 5, &transfer(1, "python", ALPHA, BETA));
	next(&mut data, 6, &swap(2, "asp", 1, "python", BETA));
	assert_eq!(active(&data), Some(2));
	assert_eq!(place(&data, 1), at(PlaceKind::InTransit, BETA));
	assert_eq!(place(&data, 2), at(PlaceKind::Flown, BETA));
}

/// Every event that names the carrier's market in another system moves what is
/// recorded there: the ship flown, stored ships, transfers and modules.
#[test]
fn everything_on_a_carrier_follows_it() {
	let on = |system: &str, event: Value| {
		with(
			event,
			json!({"MarketID":7, "StarSystem":system, "StationName":"X9X-99X"}),
		)
	};
	let module = |system: &str| {
		json!({"Name":"x", "StorageSlot":1, "StarSystem":system, "MarketID":7,
			"TransferCost":70, "TransferTime":60})
	};
	let on_carrier = |id| with(remote(id, "asp", 7), json!({"StarSystem":"Gamma"}));
	let base = reduce(&[
		on("Alpha", json!({"event":"Docked"})),
		loadout(1, "python"),
		list(
			BETA,
			&[],
			&[
				with(remote(2, "asp", 7), json!({"StarSystem":"Alpha"})),
				remote(3, "adder", BETA),
				remote(4, "hauler", BETA),
			],
		),
		transfer(4, "hauler", BETA, 7),
		stored_modules(&[module("Alpha")]),
	]);
	assert_eq!(base.ship(2).unwrap().place.transfer_price, Some(50));
	for event in [
		on("Gamma", json!({"event":"CarrierJump", "Docked":true})),
		on(
			"Gamma",
			json!({"event":"CarrierJump", "Docked":false, "OnFoot":true}),
		),
		on("Gamma", json!({"event":"Docked", "Taxi":true})),
		on(
			"Gamma",
			json!({"event":"Location", "Docked":true, "OnFoot":true}),
		),
		on(
			"Gamma",
			json!({"event":"StoredShips", "ShipsHere":[here(2, "asp")],
			"ShipsRemote":[remote(3, "adder", BETA), in_transit(4, "hauler")]}),
		),
		list(
			ALPHA,
			&[],
			&[
				on_carrier(2),
				remote(3, "adder", BETA),
				in_transit(4, "hauler"),
			],
		),
		stored_modules(&[module("Gamma")]),
	] {
		let mut data = base.clone();
		next(&mut data, 6, &event);
		let system = |id| data.ship(id).unwrap().place.star_system.unwrap();
		let systems = [system(1), system(2), system(3), system(4)];
		assert_eq!(systems, ["Gamma", "Gamma", "Beta", "Gamma"], "{event}");
		let order = data.ship(4).unwrap().place;
		assert_eq!(order.arrival_due_at, Some(time(14)));
		assert_eq!(order.source.event, "ShipyardTransfer");
		let kind = event["event"].as_str().unwrap();
		assert_eq!(order.system_source.unwrap().event, kind);
		let stored = data.stored_modules().next().unwrap();
		assert_eq!(stored.star_system.as_deref(), Some("Gamma"), "{event}");
		if kind != "StoredModules" {
			assert_eq!(stored.transfer_cost, None);
			assert_eq!(stored.system_source.unwrap().event, kind);
		}
		assert!(!data.ships_may_be_outdated(), "{event}");
	}
}

#[test]
fn a_jump_of_an_unnamed_carrier_leaves_every_place_in_doubt() {
	let mut data = reduce(&[
		docked(ALPHA),
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		stored_modules(&[]),
		json!({"event":"CarrierJump", "Docked":false, "OnFoot":true, "StarSystem":"Gamma"}),
	]);
	assert_eq!(data.omissions(), Omissions::default());
	assert!(data.ships_may_be_outdated() && data.modules_may_be_outdated());
	assert!(!data.ship(1).unwrap().loadout.unwrap().may_be_outdated);
	next(&mut data, 6, &list(ALPHA, &[here(2, "asp")], &[]));
	next(&mut data, 7, &stored_modules(&[]));
	assert!(data.ships_may_be_outdated() && !data.modules_may_be_outdated());
	next(&mut data, 8, &docked(ALPHA));
	assert!(!data.ships_may_be_outdated());
}

/// A list leaves out the ship that the commander came in, so it can't end the
/// doubt about it.
#[test]
fn a_list_never_settles_which_ship_is_flown() {
	let buy = json!({"event":"ShipyardBuy", "ShipType":"asp", "StoreOldShip":"python",
		"StoreShipID":1, "MarketID":ALPHA});
	let full = list(ALPHA, &[here(1, "python")], &[]);
	let start = [docked(ALPHA), loadout(1, "python"), full.clone()];
	let torn = Value::Null;
	let refused = with(loadout(2, "asp"), json!({"Modules":[{"Slot":"x"}]}));
	for journal in [
		// It starts after the login.
		vec![docked(ALPHA), full.clone()],
		vec![docked(ALPHA), torn.clone(), full.clone()],
		vec![docked(ALPHA), refused, full.clone()],
		[
			&start[..2],
			&[buy, torn.clone(), torn.clone(), full.clone()],
		]
		.concat(),
		// The missed line was a swap to ship 2.
		[&start[..2], &[torn.clone(), full.clone()]].concat(),
		// No line is missing, but ship 2 can be the one flown now.
		[
			&start[..2],
			&[list(ALPHA, &[here(2, "asp")], &[]), full.clone()],
		]
		.concat(),
	] {
		let mut data = reduce(&journal);
		assert_eq!(active(&data), None, "{journal:?}");
		assert!(data.ships_may_be_outdated(), "{journal:?}");
		next(&mut data, 10, &docked(ALPHA));
		next(&mut data, 11, &loadout(2, "asp"));
		assert!(!data.ships_may_be_outdated(), "{journal:?}");
	}
	// A taxi ride without a missed record leaves no doubt.
	assert!(!reduce(&start).ships_may_be_outdated());
}

#[test]
fn an_old_place_of_the_flown_ship_stays_in_doubt() {
	let new = json!({"event":"ShipyardNew", "ShipType":"asp", "NewShipID":2});
	let undocked = json!({"event":"Undocked", "MarketID":BETA});
	let mut data = reduce(&[
		docked(ALPHA),
		loadout(1, "python"),
		// Both the arrival at Beta and the purchase there are missing.
		Value::Null,
		new,
		list(BETA, &[here(1, "python")], &[]),
		undocked,
	]);
	assert_eq!(place(&data, 2).1.as_deref(), Some("Alpha"));
	assert!(data.ships_may_be_outdated());
	next(&mut data, 7, &docked(BETA));
	assert!(!data.ships_may_be_outdated());
}

#[test]
fn a_boarding_without_a_swap_leaves_the_old_ship_unplaced() {
	let data = reduce(&[docked(ALPHA), loadout(1, "python"), loadout(2, "asp")]);
	assert_eq!(active(&data), Some(2));
	assert_eq!(place(&data, 1), NOWHERE);
	assert_eq!(place(&data, 2), at(PlaceKind::Flown, ALPHA));
	// A list from before that does not cover ship 1.
	let listed = [
		loadout(1, "python"),
		list(ALPHA, &[], &[]),
		loadout(2, "asp"),
	];
	assert!(reduce(&listed).ships_may_be_outdated());
}

#[test]
fn only_the_free_ship_after_a_death_ends_the_ownership() {
	let died = json!({"event":"Died"});
	let back = |option: &str| json!({"event":"Resurrect", "Option":option, "Cost":0});
	let login = with(
		json!({"event":"Location", "Docked":true, "Taxi":false, "Multicrew":false}),
		market(ALPHA),
	);
	let start = [login.clone(), loadout(1, "python"), died.clone()];
	let mut data = reduce(&start);
	let lost = data.ship(1).unwrap().possibly_lost.unwrap();
	assert_eq!((lost.event.as_str(), lost.evidence.sequence), ("Died", 3));
	for option in ["rebuy", "recover", "rejoin"] {
		let mut data = data.clone();
		next(&mut data, 4, &back(option));
		assert_eq!(active(&data), Some(1));
		assert_eq!(data.ship(1).unwrap().possibly_lost, None);
		assert_eq!(former(&data), []);
	}
	let mut unexplained = data.clone();
	next(&mut unexplained, 4, &loadout(1, "python"));
	assert_eq!(unexplained.ship(1).unwrap().possibly_lost, None);

	next(&mut data, 4, &back("free"));
	assert_eq!(former(&data), [(1, FormerReason::Lost)]);
	assert_eq!((ids(&data), active(&data)), (vec![], None));
	next(&mut data, 5, &docked(BETA));
	next(&mut data, 6, &loadout(5, "sidewinder"));
	assert_eq!(place(&data, 5), at(PlaceKind::Flown, BETA));
	// Without a death, the event says nothing about the ship.
	let alone = reduce(&[loadout(1, "python"), back("free")]);
	assert_eq!(ids(&alone), [1]);

	// Outside the ship, or when that is unclear, the ship may still be there.
	for before in [
		json!({"event":"Disembark"}),
		json!({"event":"LaunchSRV", "PlayerControlled":true}),
		json!({"event":"Embark", "Taxi":true}),
		json!({"event":"JoinACrew"}),
		Value::Null,
	] {
		let mut data = reduce(&[
			login.clone(),
			loadout(1, "python"),
			before.clone(),
			died.clone(),
			back("free"),
		]);
		assert_eq!(former(&data), [], "{before}");
		assert!(data.ship(1).unwrap().possibly_lost.is_some());
		assert!(data.ships_may_be_outdated());
		next(&mut data, 6, &login);
		next(&mut data, 7, &loadout(5, "sidewinder"));
		next(&mut data, 8, &list(ALPHA, &[here(1, "python")], &[]));
		assert_eq!(ids(&data), [5, 1]);
		assert_eq!(data.ship(1).unwrap().possibly_lost, None);
		assert!(!data.ships_may_be_outdated());
	}
}

#[test]
fn a_stored_ship_can_be_sold_to_pay_the_rebuy() {
	let data = reduce(&[
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		json!({"event":"Died"}),
		json!({"event":"SellShipOnRebuy", "ShipType":"asp", "System":"Alpha",
			"SellShipId":2, "ShipPrice":9}),
		json!({"event":"Resurrect", "Option":"rebuy"}),
	]);
	assert_eq!(ids(&data), [1]);
	assert_eq!(former(&data), [(2, FormerReason::Sold)]);
}

#[test]
fn a_new_name_applies_at_once_and_a_list_corrects_it() {
	let rename = json!({"event":"SetUserShipName", "Ship":"asp", "ShipID":2,
		"UserShipName":"Kite", "UserShipId":"KI-1"});
	let named = |name: &str| with(here(2, "asp"), json!({"Name":name}));
	let mut data = reduce(&[rename, list(ALPHA, &[named("Kite")], &[])]);
	let ship = data.ship(2).unwrap();
	assert_eq!(ship.ident.as_deref(), Some("KI-1"));
	assert_eq!(ship.name_source.unwrap().event, "SetUserShipName");
	next(&mut data, 3, &list(ALPHA, &[named("Lark")], &[]));
	let ship = data.ship(2).unwrap();
	assert_eq!((ship.name.as_deref(), ship.ident), (Some("Lark"), None));
	assert_eq!(ship.name_source.unwrap().event, "StoredShips");
}

#[test]
fn module_changes_mark_what_they_make_old() {
	let item = json!({"Name":"$int_engine_size3_class5_name;", "Name_Localised":"Thrusters",
		"StorageSlot":5, "StarSystem":"Beta", "MarketID":BETA, "TransferCost":70,
		"TransferTime":600, "BuyPrice":900, "Hot":false,
		"EngineerModifications":"Engine_Dirty", "Level":5, "Quality":0.9});
	let moving = json!({"Name":"$hpt_cloudscanner_size0_class1_name;", "StorageSlot":6,
		"BuyPrice":1, "InTransit":true});
	let start = [
		docked(BETA),
		list(ALPHA, &[here(2, "asp")], &[]),
		loadout(2, "asp"),
		loadout(1, "adder"),
		stored_modules(&[item, moving]),
	];
	let base = reduce(&start);
	let rows: Vec<_> = base.stored_modules().collect();
	assert_eq!(rows[0].station_name.as_deref(), Some("Beta Port"));
	assert_eq!(rows[0].transfer_cost, Some(70));
	assert_eq!(
		json!(rows[0].engineering),
		json!({"blueprint_name":"Engine_Dirty", "level":5, "quality":0.9})
	);
	assert!(rows[1].in_transit && rows[1].star_system.is_none());
	assert!(!base.modules_may_be_outdated());

	let keeps_old = with(module_event("ModuleBuy", 1), json!({"StoredItem":"x"}));
	for (event, ship, storage) in [
		(module_event("ModuleBuy", 1), true, false),
		(keeps_old, true, true),
		(module_event("ModuleSell", 1), true, false),
		(module_event("ModuleSwap", 1), true, false),
		(module_event("ModuleStore", 1), true, true),
		(module_event("ModuleRetrieve", 1), true, true),
		(module_event("MassModuleStore", 1), true, true),
		(module_event("ModuleSellRemote", 1), false, true),
		(module_event("FetchRemoteModule", 1), false, true),
		(json!({"event":"EngineerCraft"}), true, false),
	] {
		let mut data = base.clone();
		next(&mut data, 6, &event);
		let kind = event["event"].as_str().unwrap();
		let outdated = |id| data.ship(id).unwrap().loadout.unwrap().may_be_outdated;
		assert_eq!((outdated(1), outdated(2)), (ship, false), "{event}");
		assert_eq!(data.modules_may_be_outdated(), storage, "{event}");
		let marks = [
			data.ship(1).unwrap().loadout.unwrap().changed_since,
			data.modules_changed_since().cloned(),
		];
		assert!(marks.iter().flatten().all(|mark| mark.event == kind));
		// The modules stay as last stated. The next full statement ends it.
		assert_eq!(data.fitted_modules(1), base.fitted_modules(1));
		assert_eq!(data.stored_modules().len(), 2);
		next(&mut data, 7, &loadout(1, "adder"));
		next(&mut data, 8, &stored_modules(&[]));
		assert!(!data.ship(1).unwrap().loadout.unwrap().may_be_outdated);
		assert!(!data.modules_may_be_outdated());
	}
}

#[test]
fn another_commander_starts_empty() {
	for kind in ["ClearSavedGame", "NewCommander"] {
		let mut data = reduce(&[loadout(1, "python"), json!({"event":"Docked"})]);
		assert!(data.omissions().truncated());
		next(&mut data, 3, &json!({"event":kind}));
		assert_eq!(data, OwnedShips::default());
	}
}

#[test]
fn malformed_events_change_nothing_and_are_reported() {
	let start = [
		docked(ALPHA),
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		stored_modules(&[]),
	];
	let base = reduce(&start);
	let twice = [remote(2, "asp", BETA)];
	let without = |mut event: Value, key: &str| {
		event.as_object_mut().unwrap().remove(key);
		event
	};
	for event in [
		list(ALPHA, &[json!({"ShipID":2})], &[]),
		list(ALPHA, &[here(2, "asp")], &twice),
		without(list(ALPHA, &[], &[]), "ShipsRemote"),
		without(list(ALPHA, &[], &[]), "MarketID"),
		list(ALPHA, &[], &[json!({"ShipID":2, "ShipType":"asp"})]),
		stored_modules(&[json!({"StorageSlot":1})]),
		without(loadout(1, "python"), "Modules"),
		with(loadout(1, "python"), json!({"Modules":[{"Slot":"x"}]})),
		without(swap(2, "asp", 1, "python", ALPHA), "ShipID"),
		without(swap(2, "asp", 1, "python", ALPHA), "StoreOldShip"),
		without(transfer(2, "asp", BETA, ALPHA), "MarketID"),
		json!({"event":"ShipyardSell"}),
		json!({"event":"ShipyardNew", "NewShipID":9}),
		json!({"event":"SetUserShipName", "ShipID":2}),
		json!({"event":"ModuleStore"}),
		json!({"event":"Resurrect"}),
		json!({"event":"FSDJump"}),
		json!({"event":"Docked", "StarSystem":"Alpha"}),
	] {
		let mut data = base.clone();
		next(&mut data, 5, &event);
		assert_eq!(data.omissions().invalid_events, 1, "{event}");
		assert_eq!((ids(&data), active(&data)), (vec![1, 2], Some(1)));
		assert_eq!(former(&data), [], "{event}");
		assert_eq!(place(&data, 1), place(&base, 1), "{event}");
		assert_eq!(place(&data, 2), place(&base, 2), "{event}");
		assert!(data.ships_may_be_outdated(), "{event}");
		assert!(data.modules_may_be_outdated(), "{event}");
	}
}

#[test]
fn later_full_statements_end_the_doubt_of_an_unreadable_line() {
	let mut data = reduce(&[
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
		stored_modules(&[]),
	]);
	data.unreadable_line(4);
	let outdated = |data: &OwnedShips| {
		(
			data.ships_may_be_outdated(),
			data.modules_may_be_outdated(),
			data.ship(1).unwrap().loadout.unwrap().may_be_outdated,
		)
	};
	assert_eq!(outdated(&data), (true, true, true));
	next(&mut data, 5, &list(ALPHA, &[here(2, "asp")], &[]));
	// The missed line can have been a swap.
	assert_eq!(outdated(&data), (true, true, true));
	next(&mut data, 6, &stored_modules(&[]));
	next(&mut data, 7, &loadout(1, "python"));
	assert_eq!(outdated(&data), (false, false, false));
	assert_eq!(data.omissions().unreadable_lines, 1);
	assert!(data.omissions().truncated());
}

#[test]
fn every_bound_holds_and_is_reported() {
	let limits = Limits {
		ships: 2,
		modules_per_ship: 1,
		stored_modules: 1,
		markets: 1,
		former_ships: 1,
	};
	let small = |id, ship_type| with(loadout(id, ship_type), json!({"Modules":[]}));
	let start = [
		docked(ALPHA),
		small(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[]),
	];
	let base = reduce_with(limits, &start);
	assert_eq!(base.omissions(), Omissions::default());
	let refused = |event: &Value| {
		let mut data = base.clone();
		next(&mut data, 4, event);
		assert!(data.ships_may_be_outdated());
		assert_eq!(ids(&data), [1, 2]);
		data.omissions()
	};
	let item = json!({"Name":"x", "InTransit":true});
	let rows = [here(2, "asp"), here(3, "asp"), here(4, "asp")];
	for long in [
		loadout(1, "python"),
		stored_modules(&[item.clone(), item]),
		list(ALPHA, &rows, &[]),
	] {
		assert_eq!(refused(&long).invalid_events, 1);
	}
	let redeemed = json!({"event":"ShipRedeemed", "ShipType":"asp", "NewShipID":3});
	assert_eq!(refused(&redeemed).ships, 1);

	let sell = |id: u64| json!({"event":"ShipyardSell", "SellShipID":id});
	let mut data = base.clone();
	next(&mut data, 4, &sell(2));
	next(&mut data, 5, &redeemed);
	next(&mut data, 6, &sell(3));
	next(&mut data, 7, &docked(BETA));
	assert_eq!(former(&data), [(3, FormerReason::Sold)]);
	let omitted = data.omissions();
	assert_eq!((omitted.former_ships, omitted.market_names), (1, 1));
	assert_eq!(place(&data, 1).1.as_deref(), Some("Beta"));
	assert_eq!(place(&data, 1).2, None);
}

#[test]
fn a_rebuild_from_the_same_prefix_is_identical() {
	let events = [
		docked(ALPHA),
		loadout(1, "python"),
		list(ALPHA, &[here(2, "asp")], &[remote(3, "adder", BETA)]),
		transfer(3, "adder", BETA, ALPHA),
		swap(2, "asp", 1, "python", ALPHA),
		loadout(2, "asp"),
		module_event("ModuleStore", 2),
		stored_modules(&[]),
		json!({"event":"Docked"}),
		json!({"event":"Died"}),
		json!({"event":"Resurrect", "Option":"free"}),
	];
	let mut live = OwnedShips::default();
	for (index, event) in events.iter().enumerate() {
		next(&mut live, index as u64 + 1, event);
		assert_eq!(live, reduce(&events[..=index]));
	}
}
