use super::*;
use serde_json::{Value, json};

const ADDRESS: u64 = 2_557_351_138_058;

#[expect(clippy::needless_pass_by_value, reason = "callers pass literals")]
fn system(bodies: Value, stations: Value) -> SystemReport {
	let system = json!({
		"id64": ADDRESS, "name": "Col 359 Sector IL-V c3-9",
		"coords": {"x": -251.25, "y": 130.75, "z": 294.6875},
		"date": "2026-01-02T03:04:05Z", "bodies": bodies, "stations": stations,
	});
	read(system.to_string().as_bytes()).unwrap()
}

#[expect(clippy::needless_pass_by_value, reason = "callers pass literals")]
fn planet(fields: Value) -> Value {
	let mut planet = json!({
		"id64": ADDRESS + (2_u64 << 55), "bodyId": 2, "name": "Col 359 Sector IL-V c3-9 1",
		"type": "Planet", "subType": "Rocky body", "earthMasses": 0.5,
		"parents": [{"Null": 1}, {"Star": 0}],
		"updateTime": "2026-01-02T03:04:05Z",
	});
	planet
		.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	planet
}

#[test]
fn bodies_bring_their_ancestors_along() {
	let report = system(json!([planet(json!({}))]), json!([]));
	let kinds: Vec<_> = report
		.bodies
		.iter()
		.map(|(&id, body)| (id, body.kind, body.parent, body.scan.is_some()))
		.collect();
	assert_eq!(
		kinds,
		[
			(0, Some(BodyKind::Star), None, false),
			(1, Some(BodyKind::Barycenter), Some(0), false),
			(2, Some(BodyKind::Planet), Some(1), true),
		]
	);
	assert_eq!(
		report.bodies[&2].name,
		Some(BodyName::Designation("1".into()))
	);
}

#[test]
fn unknown_and_none_stay_apart() {
	let atmosphere = |fields| {
		let report = system(json!([planet(fields)]), json!([]));
		report.bodies[&2].scan.clone().unwrap().atmosphere
	};
	let none = Some(Code::Known(0));
	assert_eq!(atmosphere(json!({"atmosphereType": "No atmosphere"})), none);
	assert_eq!(atmosphere(json!({"atmosphereType": null})), none);
	assert_eq!(atmosphere(json!({})), None);
	// There is an atmosphere, and Spansh does not name it.
	let gases = json!({"atmosphereType": null, "atmosphereComposition": {"Oxygen": 100.0}});
	assert_eq!(atmosphere(gases), None);

	let volcanism = |fields| {
		let report = system(json!([planet(fields)]), json!([]));
		report.bodies[&2].scan.clone().unwrap().volcanism
	};
	assert_eq!(volcanism(json!({})), none);
	assert_eq!(volcanism(json!({"earthMasses": null})), None);
}

#[test]
fn facts_without_a_place_are_kept() {
	let fields = json!({
		"shininess": 3, "subType": "Chocolate world",
		"materials": {"Iron": 20.0, "Unobtainium": 1.5},
	});
	let report = system(json!([planet(fields)]), json!([]));
	let scan = report.bodies[&2].scan.as_ref().unwrap();
	assert_eq!(scan.class, Some(Code::New("Chocolate world".into())));
	assert_eq!(scan.materials[6], Some(20.0));
	let unmapped: Vec<_> = report
		.unmapped
		.iter()
		.map(|fact| (&*fact.subject, &*fact.path, &fact.value))
		.collect();
	assert_eq!(
		unmapped,
		[
			("body 2", "shininess", &json!(3)),
			("body 2", "materials.Unobtainium", &json!(1.5)),
		]
	);
}

#[test]
fn rings_and_belts_have_ordinals() {
	let ring = |name: &str| json!({"name": name, "type": "Icy", "mass": 1.0, "innerRadius": 2000.0, "outerRadius": 3000.0});
	let name = "Col 359 Sector IL-V c3-9 1";
	let fields = json!({
		"rings": [ring(&format!("{name} B Ring")), ring("Halo")],
		"belts": [ring(&format!("{name} A Belt"))],
	});
	let report = system(json!([planet(fields)]), json!([]));
	let rings: Vec<_> = report.bodies[&2]
		.rings
		.iter()
		.flatten()
		.map(|ring| (ring.ordinal, ring.name.as_deref(), ring.inner_radius_km))
		.collect();
	assert_eq!(
		rings,
		[
			(2, None, Some(2.0)),
			(1, Some("Halo"), Some(2.0)),
			(101, None, Some(2.0)),
		]
	);
}

#[test]
fn stations_keep_the_time_of_each_list() {
	let station = json!({
		"id": 128_000_000, "name": "Example", "type": "Outpost",
		"updateTime": "2026-01-02T03:04:05Z", "primaryEconomy": "Extraction",
		"market": {
			"updateTime": "2026-01-01T00:00:00Z", "prohibitedCommodities": ["Slaves"],
			"commodities": [{
				"symbol": "Gold", "name": "Gold", "category": "Metals", "commodityId": 128_049_154,
				"buyPrice": 10, "sellPrice": 9, "supply": 8, "demand": 0,
			}],
		},
	});
	let report = system(json!([]), json!([station]));
	let [station] = &report.stations[..] else {
		panic!("one station");
	};
	let market = station.market.as_ref().unwrap();
	assert!(market.observed_at < station.observed_at);
	assert_eq!(station.kind, STATION_TYPE.read("Outpost"));
	assert_eq!(station.economy, ECONOMY.read("Extraction"));
	assert_eq!(market.items[0].commodity, COMMODITY.read("gold").unwrap());
	assert_eq!(market.items[0].buy_price, 10);
	assert_eq!(market.prohibited.as_ref().map(Vec::len), Some(1));
	assert_eq!(station.modules, None);
}

#[test]
fn a_body_must_belong_to_its_system() {
	let mut planet = planet(json!({}));
	planet["id64"] = json!(ADDRESS + (3_u64 << 55));
	let system = json!({"id64": ADDRESS, "date": "2026-01-02T03:04:05Z", "bodies": [planet]});
	read(system.to_string().as_bytes()).unwrap_err();
}

#[test]
fn a_time_in_the_future_never_wins() {
	let report = system(
		json!([planet(json!({"updateTime": "2198-09-24T02:41:44Z"}))]),
		json!([]),
	);
	let scan = report.bodies[&2].scan.as_ref().unwrap();
	assert_eq!(scan.observed_at, report.observed_at);
	let odd = json!({"id64": ADDRESS, "date": "2198-09-24T02:41:44Z"});
	let report = read(odd.to_string().as_bytes()).unwrap();
	assert_eq!(report.observed_at, EARLIEST);
}

#[test]
fn a_mean_anomaly_moves_to_the_time_of_the_scan() {
	let anomaly = |fields: Value| {
		let report = system(json!([planet(fields)]), json!([]));
		report.bodies[&2]
			.scan
			.clone()
			.unwrap()
			.orbit
			.mean_anomaly_deg
	};
	let known = |at: &str, period: Option<f64>| json!({"meanAnomaly": 350.0, "orbitalPeriod": period, "timestamps": {"meanAnomaly": at}});
	// The scan is from 03:04:05 on January 2.
	let day_before = "2026-01-01T03:04:05Z";
	assert_eq!(anomaly(json!({"meanAnomaly": 350.0})), Some(350.0));
	assert_eq!(anomaly(known("2026-01-02T03:04:05Z", None)), Some(350.0));
	// A quarter of an orbit in a day, and four orbits and a half.
	assert_eq!(anomaly(known(day_before, Some(4.0))), Some(80.0));
	assert_eq!(anomaly(known(day_before, Some(1.0 / 4.5))), Some(170.0));
	// A negative period runs the other way.
	assert_eq!(anomaly(known(day_before, Some(-4.0))), Some(260.0));
	assert_eq!(
		anomaly(known("2026-01-03T03:04:05Z", Some(4.0))),
		Some(260.0)
	);
	assert_eq!(anomaly(known(day_before, None)), None);
	assert_eq!(anomaly(known(day_before, Some(0.0))), None);
	assert_eq!(anomaly(json!({"orbitalPeriod": 4.0})), None);
}
