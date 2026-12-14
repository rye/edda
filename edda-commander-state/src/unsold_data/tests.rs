//! Synthetic journals only.
use super::*;
use edda_exploration_scoring::body_value::estimate_body_value;
use serde_json::json;

fn time(minute: u64) -> String {
	format!("2026-01-01T00:{minute:02}:00Z")
}

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`.
fn reduce_with(limits: Limits, events: &[Value]) -> UnsoldData {
	let mut data = UnsoldData::with_limits(limits);
	for (index, event) in events.iter().enumerate() {
		let sequence = index as u64 + 1;
		let mut event = event.clone();
		event["timestamp"] = json!(time(sequence));
		data.apply(&event, sequence);
	}
	data
}

fn reduce(events: &[Value]) -> UnsoldData {
	reduce_with(LIMITS, events)
}

fn jump(system: u64, name: &str) -> Value {
	json!({"event":"FSDJump","SystemAddress":system,"StarSystem":name,"StarPos":[0,0,0]})
}

fn scan(system: u64, name: &str, body: u64) -> Value {
	json!({
		"event":"Scan", "ScanType":"Detailed", "SystemAddress":system, "StarSystem":name,
		"BodyID":body, "BodyName":format!("{name} {body}"), "PlanetClass":"Water world",
		"TerraformState":"Terraformable", "MassEM":0.8,
		"WasDiscovered":false, "WasMapped":false,
	})
}

fn map(system: u64, body: u64, probes: u64) -> Value {
	json!({"event":"SAAScanComplete","SystemAddress":system,"BodyID":body,
		"BodyName":"Synthetic", "ProbesUsed":probes, "EfficiencyTarget":6})
}

fn honk(system: u64, bodies: u64) -> Value {
	json!({"event":"FSSDiscoveryScan","SystemAddress":system,"SystemName":"Synthetic",
		"BodyCount":bodies,"NonBodyCount":7})
}

fn embark() -> Value {
	json!({"event":"Embark","SRV":false,"Taxi":false,"Multicrew":false})
}

fn sale(systems: &[(&str, u64)], base: u64, bonus: u64) -> Value {
	let rows: Vec<_> = systems
		.iter()
		.map(|(name, bodies)| json!({"SystemName":name,"NumBodies":bodies}))
		.collect();
	json!({"event":"MultiSellExplorationData","Discovered":rows,
		"BaseValue":base,"Bonus":bonus,"TotalEarnings":base})
}

fn analyse(system: u64, body: u64, species: &str) -> Value {
	json!({"event":"ScanOrganic","ScanType":"Analyse","SystemAddress":system,"Body":body,
		"Genus":"$Synthetic_Genus;", "Species":species, "Species_Localised":"Synthetic",
		"Variant":format!("{species}V"), "WasLogged":false})
}

fn organic_sale(rows: &[(&str, u64, u64)]) -> Value {
	let rows: Vec<_> = rows
		.iter()
		.map(|(species, value, bonus)| {
			json!({"Species":species,"Variant":format!("{species}V"),"Value":value,"Bonus":bonus})
		})
		.collect();
	json!({"event":"SellOrganicData","MarketID":1,"BioData":rows})
}

fn value(scan: &Value) -> edda_exploration_scoring::body_value::BodyValueEstimate {
	estimate_body_value(BodyValueInput::from_journal_scan(scan).unwrap()).unwrap()
}

fn unsold(data: &UnsoldData) -> Vec<u64> {
	data.systems()
		.iter()
		.map(|row| row.system_address)
		.collect()
}

fn exploration_sale(sale: &Sale) -> &ExplorationSale {
	match &sale.detail {
		SaleDetail::Exploration(detail) => detail,
		SaleDetail::Exobiology(_) => panic!("expected an exploration sale"),
	}
}

#[test]
fn scans_a_partial_sale_and_a_death_give_the_right_sets_at_each_step() {
	let mut events = vec![
		jump(1, "Alpha"),
		scan(1, "Alpha", 1),
		jump(2, "Beta"),
		scan(2, "Beta", 1),
		jump(3, "Gamma"),
		scan(3, "Gamma", 1),
	];
	let scanned = reduce(&events);
	assert_eq!(unsold(&scanned), [1, 2, 3]);
	assert_eq!((scanned.sales().len(), scanned.losses().len()), (0, 0));

	events.push(sale(&[("Alpha", 1), ("Gamma", 1)], 900, 100));
	let sold = reduce(&events);
	assert_eq!(unsold(&sold), [2]);
	let detail = exploration_sale(sold.sales().next().unwrap());
	assert_eq!((detail.systems_listed, detail.systems_cleared), (2, 2));
	assert_eq!(
		detail
			.systems
			.iter()
			.map(|row| (row.system_address, row.outcome))
			.collect::<Vec<_>>(),
		[(Some(1), SaleMatch::Cleared), (Some(3), SaleMatch::Cleared)]
	);

	events.push(json!({"event":"Died"}));
	let dead = reduce(&events);
	assert_eq!(unsold(&dead), [] as [u64; 0]);
	assert_eq!(dead.exploration(), ExplorationTotals::default());
	let lost = dead.lost_systems();
	assert_eq!(lost.len(), 1);
	assert_eq!(lost[0].row.system_address, 2);
	assert_eq!(lost[0].lost.observed_at.as_deref(), Some(time(8).as_str()));
	assert_eq!(dead.sales().len(), 1);

	// A later scan of a lost system is new unsold data.
	events.push(scan(2, "Beta", 1));
	assert_eq!(unsold(&reduce(&events)), [2]);
}

#[test]
fn without_sales_everything_is_unsold_since_the_first_scan() {
	let data = reduce(&[
		jump(1, "Alpha"),
		scan(1, "Alpha", 1),
		scan(1, "Alpha", 2),
		jump(2, "Beta"),
		scan(2, "Beta", 1),
	]);
	let totals = data.exploration();
	assert_eq!((totals.systems, totals.bodies), (2, 3));
	assert_eq!(
		totals.oldest,
		Some(Evidence {
			sequence: 2,
			observed_at: Some(time(2))
		})
	);
	assert_eq!(
		totals.estimated_credits,
		Some(3 * value(&scan(1, "Alpha", 1)).scan_credits)
	);
}

#[test]
fn estimates_follow_the_formula_for_scans_and_maps() {
	let planet = scan(1, "Alpha", 1);
	let estimate = value(&planet);
	let credits = |events: &[Value]| reduce(events).exploration().estimated_credits;
	assert_eq!(
		credits(std::slice::from_ref(&planet)),
		Some(estimate.scan_credits)
	);
	assert_eq!(
		credits(&[planet.clone(), map(1, 1, 7)]),
		estimate.mapped_credits
	);
	assert_eq!(
		credits(&[planet.clone(), map(1, 1, 6)]),
		estimate.efficient_mapped_credits
	);
	// The game can report the map before the scan that follows it.
	assert_eq!(
		credits(&[map(1, 1, 6), planet.clone()]),
		estimate.efficient_mapped_credits
	);
	// Bonuses come from the commander's own flags.
	let mut claimed = planet.clone();
	claimed["WasDiscovered"] = json!(true);
	claimed["WasMapped"] = json!(true);
	assert!(value(&claimed).scan_credits < estimate.scan_credits);
	assert_eq!(
		credits(std::slice::from_ref(&claimed)),
		Some(value(&claimed).scan_credits)
	);
	let mut unknown = planet;
	unknown.as_object_mut().unwrap().remove("WasDiscovered");
	assert_eq!(reduce(&[unknown]).exploration().bonus_flags_unknown, 1);
}

#[test]
fn duplicate_scans_and_repeated_sales_count_once() {
	let planet = scan(1, "Alpha", 1);
	let mut auto = planet.clone();
	auto["ScanType"] = json!("AutoScan");
	let once = reduce(std::slice::from_ref(&planet)).exploration();
	let twice = reduce(&[auto, planet.clone(), planet.clone()]).exploration();
	assert_eq!(twice.bodies, 1);
	assert_eq!(twice.estimated_credits, once.estimated_credits);

	let data = reduce(&[
		planet,
		sale(&[("Alpha", 1)], 10, 0),
		sale(&[("Alpha", 1)], 10, 0),
	]);
	let sales: Vec<_> = data.sales().collect();
	assert_eq!(exploration_sale(sales[1]).systems_cleared, 1);
	let repeated = exploration_sale(sales[0]);
	assert_eq!(repeated.systems_nothing_held, 1);
	assert_eq!(repeated.held, ExplorationTotals::default());
	assert_eq!(sales[0].estimated_credits, None);
	assert_eq!(sales[0].reported_minus_estimated, None);
}

#[test]
fn beacon_scans_and_ring_maps_hold_nothing() {
	let mut beacon = scan(1, "Alpha", 1);
	beacon["ScanType"] = json!("NavBeaconDetail");
	let mut ring = map(1, 9, 1);
	ring["BodyName"] = json!("Alpha 3 A Ring");
	let data = reduce(&[beacon.clone(), ring]);
	assert_eq!(data.exploration(), ExplorationTotals::default());
	assert_eq!(data.omissions(), Omissions::default());
	// A beacon scan doesn't replace the commander's own scan either.
	let planet = scan(1, "Alpha", 1);
	beacon["WasDiscovered"] = json!(true);
	assert_eq!(
		reduce(&[planet.clone(), beacon])
			.exploration()
			.estimated_credits,
		Some(value(&planet).scan_credits)
	);
}

#[test]
fn missing_inputs_are_counted_by_reason_and_never_zero() {
	let edit = |body: u64, edit: fn(&mut Value)| {
		let mut event = scan(1, "Alpha", body);
		edit(&mut event);
		event
	};
	let no_class = |event: &mut Value| {
		event.as_object_mut().unwrap().remove("PlanetClass");
	};
	let mut belt = scan(1, "Alpha", 5);
	no_class(&mut belt);
	belt["BodyName"] = json!("Alpha A Belt Cluster 4");
	let events = [
		edit(1, |event| {
			event.as_object_mut().unwrap().remove("MassEM");
		}),
		edit(2, |event| event["MassEM"] = json!(0.0)),
		edit(3, |event| event["PlanetClass"] = json!("Future world")),
		edit(4, no_class),
		belt,
		map(1, 6, 3),
	];
	let totals = reduce(&events).exploration();
	assert_eq!(totals.bodies, 6);
	assert_eq!(totals.estimated_credits, None);
	assert_eq!(
		totals.unvalued_bodies.into_iter().collect::<Vec<_>>(),
		[
			(Unvalued::BeltOrRing, 1),
			(Unvalued::MissingClass, 1),
			(Unvalued::UnrecognizedClass, 1),
			(Unvalued::MissingMass, 2),
			(Unvalued::MappedWithoutScan, 1),
		]
	);
	// An incomplete rescan keeps the earlier usable facts.
	let planet = scan(1, "Alpha", 1);
	assert_eq!(
		reduce(&[planet.clone(), events[0].clone()])
			.exploration()
			.estimated_credits,
		Some(value(&planet).scan_credits)
	);
}

#[test]
fn an_ambiguous_name_clears_nothing_and_is_reported() {
	let data = reduce(&[
		jump(1, "Twin"),
		scan(1, "Twin", 1),
		jump(2, "Twin"),
		scan(2, "Twin", 1),
		jump(3, "Gamma"),
		scan(3, "Gamma", 1),
		sale(&[("Twin", 1), ("Gamma", 1), ("Elsewhere", 4)], 10, 0),
	]);
	assert_eq!(unsold(&data), [1, 2]);
	assert!(data.systems().iter().all(|row| row.possibly_sold));
	assert_eq!(data.exploration().possibly_sold_systems, 2);
	let detail = exploration_sale(data.sales().next().unwrap());
	assert_eq!(detail.systems_ambiguous, 1);
	assert_eq!(detail.systems_unknown_name, 1);
	assert_eq!(detail.systems_cleared, 1);
	assert_eq!(detail.bodies_reported, Some(6));
	assert_eq!(detail.held.bodies, 1);
}

#[test]
fn every_sale_compares_its_estimate_with_base_value_and_bonus() {
	let planet = scan(1, "Alpha", 1);
	let estimate = value(&planet).scan_credits;
	let data = reduce(&[planet, sale(&[("alpha", 1)], estimate, 700)]);
	let sale = data.sales().next().unwrap();
	assert_eq!(sale.estimated_credits, Some(estimate));
	assert_eq!(sale.reported.value, Some(estimate + 700));
	assert_eq!(sale.reported.total_earnings, Some(estimate));
	assert_eq!(sale.reported_minus_estimated, Some(700));

	let single = json!({"event":"SellExplorationData","Systems":["Beta"],
		"Discovered":["Beta 1"],"BaseValue":5,"Bonus":1,"TotalEarnings":6});
	let data = reduce(&[scan(1, "Alpha", 1), scan(2, "Beta", 1), single]);
	assert_eq!(unsold(&data), [1]);
	let detail = data.sales().next().unwrap();
	assert_eq!(exploration_sale(detail).bodies_reported, None);
	assert!(detail.reported_minus_estimated.unwrap() < 0);
}

#[test]
fn only_finished_samples_are_held_and_sales_set_the_species_value() {
	let mut log = analyse(1, 4, "$A;");
	log["ScanType"] = json!("Log");
	let mut sample = log.clone();
	sample["ScanType"] = json!("Sample");
	let mut events = vec![jump(1, "Alpha"), log, sample];
	assert_eq!(reduce(&events).exobiology(), ExobiologyTotals::default());

	events.extend([
		analyse(1, 4, "$A;"),
		analyse(1, 4, "$A;"),
		analyse(1, 4, "$B;"),
	]);
	let first = reduce(&events);
	let totals = first.exobiology();
	assert_eq!(totals.organisms, 2);
	assert_eq!(totals.estimated_credits, None);
	assert_eq!(totals.possible_first_logged_bonus, None);
	assert_eq!(totals.unvalued_organisms[&Unvalued::SpeciesNeverSold], 2);
	assert_eq!(totals.oldest.unwrap().sequence, 4);
	assert_eq!(first.organisms()[0].system_name.as_deref(), Some("Alpha"));

	events.push(organic_sale(&[("$A;", 100, 400)]));
	events.push(analyse(2, 1, "$A;"));
	let data = reduce(&events);
	let totals = data.exobiology();
	assert_eq!(totals.organisms, 2);
	assert_eq!(totals.estimated_credits, Some(100));
	assert_eq!(totals.possible_first_logged_bonus, Some(400));
	assert_eq!(totals.unvalued_organisms[&Unvalued::SpeciesNeverSold], 1);
	// The first sale had no earlier value to compare with.
	assert_eq!(data.sales().next().unwrap().estimated_credits, None);

	events.push(organic_sale(&[("$A;", 120, 0), ("$C;", 7, 0)]));
	let data = reduce(&events);
	let sale = data.sales().next().unwrap();
	assert_eq!(sale.estimated_credits, Some(100));
	assert_eq!(sale.reported.value, Some(127));
	let SaleDetail::Exobiology(detail) = &sale.detail else {
		panic!("expected an exobiology sale");
	};
	assert_eq!(
		(detail.organisms_cleared, detail.organisms_nothing_held),
		(1, 1)
	);
	assert_eq!(data.organisms().len(), 1);

	events.push(json!({"event":"Died"}));
	let data = reduce(&events);
	assert_eq!(data.exobiology(), ExobiologyTotals::default());
	assert_eq!(data.lost_organisms()[0].row.species, "$B;");
}

#[test]
fn an_organism_already_logged_has_no_possible_bonus() {
	let mut logged = analyse(1, 1, "$A;");
	logged["WasLogged"] = json!(true);
	let mut unknown = analyse(1, 2, "$A;");
	unknown.as_object_mut().unwrap().remove("WasLogged");
	let data = reduce(&[organic_sale(&[("$A;", 100, 0)]), logged, unknown]);
	let totals = data.exobiology();
	assert_eq!(totals.estimated_credits, Some(200));
	assert_eq!(totals.possible_first_logged_bonus, None);
	assert_eq!(totals.logged_flag_unknown, 1);
}

#[test]
fn a_sale_that_could_come_from_two_bodies_flags_the_one_left() {
	let data = reduce(&[
		analyse(1, 1, "$A;"),
		analyse(1, 2, "$A;"),
		analyse(1, 2, "$B;"),
		organic_sale(&[("$A;", 100, 0)]),
	]);
	assert_eq!(
		data.organisms()
			.iter()
			.map(|row| (row.body_id, row.body_ambiguous))
			.collect::<Vec<_>>(),
		[(2, true), (2, false)]
	);
}

#[test]
fn malformed_events_change_no_holdings_and_are_counted() {
	let held = [scan(1, "Alpha", 1), analyse(1, 1, "$A;")];
	let expected = reduce(&held);
	let malformed = [
		json!({"event":"Scan","SystemAddress":1}),
		json!({"event":"SAAScanComplete","SystemAddress":"1","BodyID":1}),
		json!({"event":"ScanOrganic","ScanType":"Analyse","SystemAddress":1,"Body":1}),
		json!({"event":"MultiSellExplorationData"}),
		json!({"event":"MultiSellExplorationData","Discovered":[{"SystemName":"Alpha"},{}]}),
		json!({"event":"SellExplorationData","Systems":[1]}),
		json!({"event":"SellOrganicData","BioData":[{"Value":1}]}),
	];
	let data = reduce(&[&held[..], &malformed[..]].concat());
	assert_eq!(data.systems(), expected.systems());
	assert_eq!(data.organisms(), expected.organisms());
	assert_eq!(data.sales().len(), 0);
	let omitted = data.omissions();
	assert_eq!((omitted.invalid_events, omitted.invalid_sales), (3, 4));
	assert!(omitted.truncated() && data.may_overstate());
	assert!(
		!reduce(&malformed[..3]).may_overstate(),
		"a lost scan can't overstate what is held"
	);

	let mut data = UnsoldData::default();
	let mut untimed = scan(1, "Alpha", 1);
	untimed["timestamp"] = json!("yesterday");
	data.apply(&untimed, 1);
	assert_eq!(data.exploration().oldest.unwrap().observed_at, None);
}

#[test]
fn every_bound_holds_and_reports_what_it_left_out() {
	let limits = Limits {
		unsold_bodies: 2,
		unsold_organisms: 1,
		discovery_scans: 1,
		system_names: 2,
		species_values: 1,
		sales: 1,
		systems_per_sale: 1,
		losses: 1,
		lost_items: 3,
	};
	let data = reduce_with(
		limits,
		&[
			scan(1, "Alpha", 1),
			scan(2, "Beta", 1),
			scan(2, "Beta", 1),
			scan(3, "Gamma", 1),
			analyse(1, 1, "$A;"),
			analyse(1, 1, "$B;"),
			honk(4, 9),
			honk(4, 9),
			honk(5, 9),
		],
	);
	assert_eq!(unsold(&data), [1, 2]);
	assert_eq!(data.organisms().len(), 1);
	let omitted = data.omissions();
	assert_eq!(
		(
			omitted.unsold_bodies,
			omitted.unsold_organisms,
			omitted.discovery_scans,
			omitted.system_names
		),
		(1, 1, 1, 1)
	);
	assert!(omitted.truncated());

	let data = reduce_with(
		limits,
		&[
			scan(1, "Alpha", 1),
			scan(2, "Beta", 1),
			sale(&[("Alpha", 1), ("Beta", 1)], 1, 0),
			organic_sale(&[("$A;", 1, 0), ("$B;", 1, 0)]),
			sale(&[("Alpha", 1), ("Beta", 1)], 1, 0),
			embark(),
			json!({"event":"Died"}),
			scan(1, "Alpha", 1),
			embark(),
			json!({"event":"Died"}),
		],
	);
	assert_eq!((data.sales().len(), data.losses().len()), (1, 1));
	let detail = exploration_sale(data.sales().next().unwrap());
	assert!(detail.systems_truncated);
	assert_eq!((detail.systems.len(), detail.systems_listed), (1, 2));
	assert_eq!(data.losses()[0].exploration.bodies, 1);
	let omitted = data.omissions();
	assert_eq!(
		(omitted.sales, omitted.losses, omitted.species_values),
		(2, 1, 1)
	);
}

#[test]
fn a_rebuild_from_the_same_prefix_is_identical() {
	let events: Vec<_> = (0..60)
		.map(|n| match n % 6 {
			0 => jump(n / 6, &format!("System {}", n / 6)),
			1 => scan(n / 6, &format!("System {}", n / 6), n),
			2 => map(n / 6, n - 1, n % 9),
			3 => analyse(n / 6, n, "$A;"),
			4 => sale(&[(&format!("System {}", n / 12), 1)], n, 1),
			_ if n == 35 => json!({"event":"Died"}),
			_ => organic_sale(&[("$A;", n, 0)]),
		})
		.collect();
	let live = reduce(&events);
	assert!(live.sales().len() > 10);
	assert_eq!(live, reduce(&events));
}

#[test]
fn a_discovery_scan_credits_every_body_but_the_arrival_star() {
	let star = |body: u64, distance: f64| {
		json!({"event":"Scan","ScanType":"AutoScan","SystemAddress":1,"StarSystem":"Alpha",
			"BodyID":body,"BodyName":format!("Alpha {body}"),"StarType":"M","StellarMass":0.5,
			"DistanceFromArrivalLS":distance,"WasDiscovered":true,"WasMapped":false})
	};
	let mut planet = scan(1, "Alpha", 3);
	let first_discovered = value(&planet).scan_credits;
	planet["WasDiscovered"] = json!(true);
	let third = value(&planet).scan_credits / 3;
	assert!(third > 500 && first_discovered > value(&planet).scan_credits);
	planet["WasDiscovered"] = json!(false);
	let mut belt = scan(1, "Alpha", 4);
	belt.as_object_mut().unwrap().remove("PlanetClass");
	belt["BodyName"] = json!("Alpha A Belt Cluster 4");
	let mut moon = scan(1, "Alpha", 5);
	moon["PlanetClass"] = json!("Icy body");
	moon["TerraformState"] = json!("");
	assert!(value(&moon).scan_credits / 3 < 500);
	let second_star = value(&star(2, 900.0)).scan_credits / 3;
	assert!(second_star < 500, "the minimum is for planets only");
	// Six bodies: the arrival star, a second star, the planet, the moon and two
	// that were never scanned.
	let mut events = vec![
		star(1, 0.0),
		star(2, 900.0),
		planet.clone(),
		moon.clone(),
		belt,
		honk(1, 6),
	];
	let credit = second_star + third + 3 * 500;
	let check = |events: &[Value]| {
		let totals = reduce(events).exploration();
		let bodies =
			2 * value(&star(1, 0.0)).scan_credits + first_discovered + value(&moon).scan_credits;
		assert_eq!(totals.body_credits, Some(bodies));
		assert_eq!(totals.discovery_scan_credits, Some(credit));
		assert_eq!(totals.estimated_credits, Some(bodies + credit));
		assert_eq!(totals.minimum_credit_bodies, 2);
	};
	check(&events);
	events.push(honk(1, 6));
	check(&events);
	// The order doesn't matter.
	events.rotate_right(1);
	events.pop();
	check(&events);
	// A map raises the body's value and leaves the discovery credit alone.
	let mapped = reduce(&[&events[..], &[map(1, 3, 9)]].concat()).exploration();
	assert_eq!(mapped.discovery_scan_credits, Some(credit));

	events.push(sale(&[("Alpha", 5)], 1, 0));
	let sold = reduce(&events);
	let detail = exploration_sale(sold.sales().next().unwrap());
	assert_eq!(detail.held.discovery_scan_credits, Some(credit));
	assert_eq!(detail.systems[0].discovery_scan_credits, Some(credit));
	// The credit was paid. A later scan doesn't bring it back.
	events.push(planet);
	let rescanned = reduce(&events).exploration();
	assert_eq!(rescanned.discovery_scan_credits, None);

	events.extend([honk(1, 5), embark(), json!({"event":"Died"})]);
	let dead = reduce(&events);
	assert_eq!(dead.exploration().discovery_scan_credits, None);
	assert_eq!(
		dead.losses()[0].exploration.discovery_scan_credits,
		Some(third + 3 * 500)
	);
}

#[test]
fn a_discovery_scan_without_a_held_body_is_counted_and_not_listed() {
	let mut events = vec![jump(1, "Alpha"), honk(1, 5)];
	let data = reduce(&events);
	assert_eq!(data.exploration(), ExplorationTotals::default());
	assert_eq!(data.systems(), []);
	assert_eq!(data.discovery_scan_only_systems(), 1);
	let lost = reduce(&[&events[..], &[json!({"event":"Died"})]].concat());
	assert_eq!(lost.discovery_scan_only_systems(), 0);
	events.push(scan(1, "Alpha", 1));
	let data = reduce(&events);
	assert_eq!(data.discovery_scan_only_systems(), 0);
	assert_eq!(data.exploration().minimum_credit_bodies, 3);
}

/// Holds one system and one sample, applies `events`, then dies.
fn die_after(events: &[Value]) -> Vec<Value> {
	let held = [jump(1, "Alpha"), scan(1, "Alpha", 1), analyse(1, 1, "$A;")];
	[&held[..], events, &[json!({"event":"Died"})]].concat()
}

#[test]
fn only_a_lost_ship_loses_exploration_data_for_certain() {
	let on = |kind: &str, flags: &[(&str, bool)]| {
		let mut event = json!({"event":kind,"StarSystem":"Alpha","SystemAddress":1});
		for (flag, value) in flags {
			event[flag] = json!(value);
		}
		event
	};
	let walk = on("Disembark", &[("SRV", false)]);
	let drive = on("LaunchSRV", &[("PlayerControlled", true)]);
	for (events, vehicle) in [
		(vec![], Vehicle::Ship),
		(vec![walk.clone()], Vehicle::OnFoot),
		(vec![walk.clone(), embark()], Vehicle::Ship),
		(
			vec![walk.clone(), on("Embark", &[("SRV", true)])],
			Vehicle::Srv,
		),
		(
			vec![walk, on("Embark", &[("Taxi", true)])],
			Vehicle::Unknown,
		),
		(vec![drive.clone()], Vehicle::Srv),
		(
			vec![on("LaunchSRV", &[("PlayerControlled", false)])],
			Vehicle::Ship,
		),
		(vec![drive, on("DockSRV", &[])], Vehicle::Ship),
		(vec![on("Location", &[("OnFoot", true)])], Vehicle::OnFoot),
		(vec![on("Location", &[("InSRV", true)])], Vehicle::Srv),
		(vec![on("Location", &[("Taxi", false)])], Vehicle::Ship),
		(vec![on("Location", &[])], Vehicle::Unknown),
		(
			vec![on("FSDJump", &[("Multicrew", true)])],
			Vehicle::Unknown,
		),
	] {
		let events = die_after(&events);
		let data = reduce(&events);
		let death = data.last_death().unwrap();
		let time = death.evidence.clone();
		assert_eq!(death.vehicle, vehicle, "{events:?}");
		assert_eq!(time.sequence, events.len() as u64);
		assert_eq!(data.organisms(), []);
		assert_eq!(data.lost_organisms().len(), 1);
		if vehicle == Vehicle::Ship {
			assert_eq!(death.rule, DeathRule::EverythingLost);
			assert_eq!(data.systems(), []);
			assert_eq!(data.lost_systems().len(), 1);
		} else {
			assert_eq!(death.rule, DeathRule::ExplorationPossiblyLost);
			assert_eq!(data.systems()[0].possibly_lost, Some(time));
			assert_eq!(data.exploration().possibly_lost_systems, 1);
			assert_eq!(data.lost_systems(), []);
		}
	}
	// One death says nothing about the place of the next.
	let mut events = die_after(&[]);
	events.extend([scan(2, "Beta", 1), json!({"event":"Died"})]);
	let data = reduce(&events);
	assert_eq!(data.last_death().unwrap().vehicle, Vehicle::Unknown);
	assert_eq!(unsold(&data), [2]);
}

#[test]
fn the_way_back_confirms_or_contradicts_a_lost_ship() {
	let back = |option: &str| json!({"event":"Resurrect","Option":option,"Cost":0});
	let taxi = json!({"event":"Embark","Taxi":true});
	let walk = json!({"event":"Disembark"});
	for (before, option, lost) in [
		(None, "rebuy", true),
		(None, "free", true),
		(None, "rejoin", false),
		(Some(&taxi), "rebuy", true),
		(Some(&taxi), "rejoin", false),
		(Some(&walk), "rebuy", false),
	] {
		let mut events = die_after(before.map_or_default(std::slice::from_ref));
		let held = reduce(&events[..events.len() - 1]).exploration();
		events.push(back(option));
		let data = reduce(&events);
		assert_eq!(unsold(&data).is_empty(), lost, "{before:?} {option}");
		assert_eq!(data.lost_systems().is_empty(), !lost);
		assert_eq!(
			data.last_death().unwrap().rule == DeathRule::EverythingLost,
			lost
		);
		if !lost {
			let totals = data.exploration();
			assert_eq!(totals.possibly_lost_systems, 1);
			assert_eq!(totals.estimated_credits, held.estimated_credits);
		}
		// A later, unrelated one changes nothing.
		events.extend([jump(3, "Gamma"), back("rejoin"), back("rebuy")]);
		assert_eq!(unsold(&reduce(&events)), unsold(&data));
	}
}

#[test]
fn a_new_commander_starts_with_nothing_sold_or_lost() {
	for kind in ["ClearSavedGame", "NewCommander"] {
		let mut events = die_after(&[]);
		events.extend([
			scan(2, "Beta", 1),
			honk(3, 4),
			organic_sale(&[("$A;", 100, 0)]),
			analyse(2, 1, "$A;"),
			json!({"event":kind}),
		]);
		assert_eq!(reduce(&events), UnsoldData::default(), "{kind}");
	}
}

#[test]
fn unreadable_lines_are_counted_and_may_overstate_holdings() {
	let mut data = reduce(&[scan(1, "Alpha", 1)]);
	assert!(!data.omissions().truncated());
	data.unreadable_line();
	data.apply(&json!({"timestamp":"2026-01-01T00:00:00Z"}), 3);
	assert_eq!(data.omissions().unreadable_lines, 2);
	assert!(data.omissions().truncated() && data.may_overstate());
	assert_eq!(unsold(&data), [1]);
}

#[test]
fn marked_systems_are_totaled_and_may_overstate_holdings() {
	let mut events = die_after(&[json!({"event":"Disembark"})]);
	let data = reduce(&events);
	let totals = data.exploration();
	assert!(totals.estimated_credits.is_some() && data.may_overstate());
	assert_eq!(totals.uncertain_credits, totals.estimated_credits);
	events.extend([embark(), scan(7, "Safe", 1)]);
	let later = reduce(&events).exploration();
	assert_eq!(later.uncertain_credits, totals.estimated_credits);
	assert!(later.estimated_credits > later.uncertain_credits);
}

#[test]
fn a_certain_ship_loss_ends_an_old_overstatement() {
	let die_and = |way_back: &str| {
		let mut data = reduce(&[scan(1, "Alpha", 1)]);
		data.unreadable_line();
		for (event, sequence) in [
			embark(),
			json!({"event":"Died"}),
			json!({"event":"Resurrect","Option":way_back}),
		]
		.iter()
		.zip(3..)
		{
			data.apply(event, sequence);
		}
		data
	};
	let lost = die_and("rebuy");
	assert!(!lost.may_overstate() && lost.omissions().truncated());
	assert!(die_and("recover").missed_clearing);
}

#[test]
fn a_contradicted_ship_loss_restores_discovery_scans_as_possibly_lost() {
	for (option, credit) in [("recover", true), ("rebuy", false)] {
		let data = reduce(&[
			embark(),
			honk(1, 40),
			json!({"event":"Died"}),
			json!({"event":"Resurrect","Option":option}),
			scan(1, "Alpha", 1),
		]);
		let row = &data.systems()[0];
		assert_eq!(row.discovery_scan_credits.is_some(), credit, "{option}");
		assert_eq!(row.possibly_lost.is_some(), credit, "{option}");
	}
	// A new discovery scan after the death is certain again.
	let data = reduce(&[
		honk(1, 40),
		json!({"event":"Died"}),
		honk(1, 40),
		scan(1, "Alpha", 1),
	]);
	assert_eq!(data.systems()[0].possibly_lost, None);
}

#[test]
fn a_destroyed_srv_does_not_hide_a_lost_ship() {
	let srv = [
		embark(),
		json!({"event":"LaunchSRV","PlayerControlled":true}),
		json!({"event":"SRVDestroyed"}),
	];
	let lift = json!({"event":"Liftoff","PlayerControlled":true});
	let died = |events: &[Value], option: &str| {
		let way_back = json!({"event":"Resurrect","Option":option});
		reduce(&[die_after(events), vec![way_back]].concat())
	};
	let lost = died(&srv, "rebuy");
	assert_eq!(unsold(&lost), [0_u64; 0]);
	// The confirmed death is not also a possible one.
	assert!(
		lost.lost_systems()
			.iter()
			.all(|system| system.row.possibly_lost.is_none())
	);
	assert_ne!(unsold(&died(&srv, "recover")), [0_u64; 0]);
	let flying = reduce(&die_after(&[&srv[..], &[lift]].concat()));
	assert_eq!(flying.last_death().unwrap().rule, DeathRule::EverythingLost);
	let crew = reduce(&die_after(&[embark(), json!({"event":"JoinACrew"})]));
	assert_eq!(crew.last_death().unwrap().vehicle, Vehicle::Unknown);
}

#[test]
fn absurd_masses_do_not_overflow() {
	let mut events = vec![honk(1, 9)];
	for body in 0..6 {
		events.push(
			json!({"event":"Scan","ScanType":"Detailed","SystemAddress":1,
			"StarSystem":"Alpha","BodyID":body,"StarType":"N","StellarMass":9e17,
			"DistanceFromArrivalLS":5.0}),
		);
	}
	assert!(reduce(&events).exploration().estimated_credits.is_some());
}
