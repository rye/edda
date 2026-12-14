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
	assert_eq!(data.omissions().invalid_events, 7);
	assert!(!data.omissions().truncated());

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
		],
	);
	assert_eq!(unsold(&data), [1, 2]);
	assert_eq!(data.organisms().len(), 1);
	let omitted = data.omissions();
	assert_eq!(
		(
			omitted.unsold_bodies,
			omitted.unsold_organisms,
			omitted.system_names
		),
		(1, 1, 1)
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
			json!({"event":"Died"}),
			scan(1, "Alpha", 1),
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
