use super::*;
use serde_json::{Value, json};

const ADDRESS: u64 = 2_557_351_138_058;

#[expect(clippy::needless_pass_by_value, reason = "callers pass literals")]
fn message(schema: &str, fields: Value) -> Result<Message> {
	let mut message = json!({
		"timestamp": "2026-01-02T03:04:05Z", "StarSystem": "Col 359 Sector IL-V c3-9",
		"SystemAddress": ADDRESS, "StarPos": [-251.25, 130.75, 294.6875],
	});
	message
		.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	let envelope = json!({
		"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
		"header": {"gameversion": "4.5.0.0"}, "message": message,
	});
	read(envelope.to_string().as_bytes())
}

fn system(schema: &str, fields: Value) -> SystemReport {
	match message(schema, fields) {
		Ok(Message::Systems(mut reports)) if reports.len() == 1 => reports.remove(0),
		other => panic!("not one system: {other:?}"),
	}
}

#[test]
fn other_galaxies_and_tests_are_left_out() {
	let envelope = |schema: &str, version: &str| {
		let text = json!({
			"$schemaRef": schema, "header": {"gameversion": version}, "message": {"event": "Scan"},
		});
		read(text.to_string().as_bytes())
	};
	let journal = "https://eddn.edcd.io/schemas/journal/1";
	for (schema, version) in [
		(journal, "3.8.0.1"),
		(journal, "CAPI-Legacy-market"),
		(journal, "unknown"),
		(journal, ""),
		("https://eddn.edcd.io/schemas/journal/1/test", "4.0.0.1"),
	] {
		assert!(matches!(envelope(schema, version), Ok(Message::Nothing(_))));
	}
	for version in ["4.0.0.1", "5.0.0.0", "CAPI-Live-market"] {
		envelope(journal, version).unwrap_err();
	}
	let new = envelope("https://eddn.edcd.io/schemas/journal/2", "4.0.0.1");
	assert_eq!(new.unwrap(), Message::Nothing(UNKNOWN_SCHEMA));
}

#[test]
fn an_answer_to_a_docking_request_names_the_station() {
	for (schema, rest) in [
		("dockinggranted/1", json!({"LandingPad": 4})),
		("dockingdenied/1", json!({"Reason": "TooLarge"})),
	] {
		let answer = |station_type: &str| {
			let mut fields = json!({"MarketID": 128_000_000, "StationName": "Example Port",
				"StationType": station_type});
			let rest = rest.as_object().unwrap().clone();
			fields.as_object_mut().unwrap().extend(rest);
			match message(schema, fields).unwrap() {
				Message::Station {
					system: None,
					station,
					..
				} => station,
				other => panic!("{other:?}"),
			}
		};
		let station = answer("Coriolis");
		assert_eq!(station.name.as_deref(), Some("Example Port"));
		assert_eq!(station.kind, STATION_TYPE.read("coriolis"));
		// The ship was too large, or got one of the pads. Neither counts them.
		assert_eq!((station.pads, station.is_complete()), (None, false));
		assert_eq!(answer("Unknown").kind, None);
		assert_eq!(answer("").kind, None);
	}
}

#[test]
fn a_port_on_the_ground_stands_on_the_body_that_the_sender_names() {
	let station = |event: &str, kind: &str, docked: bool, body: Value| {
		let mut fields = json!({"event": event, "Docked": docked, "MarketID": 5,
			"StationName": "Example", "StationType": kind});
		let body = body.as_object().unwrap().clone();
		fields.as_object_mut().unwrap().extend(body);
		system("journal/1", fields).stations.pop()
	};
	let body = |kind: &str| json!({"Body": "Example 1", "BodyID": 7, "BodyType": kind});
	let body_of = |event, kind, body| station(event, kind, true, body).unwrap().body_id;
	for kind in ["CraterPort", "CraterOutpost", "OnFootSettlement"] {
		assert_eq!(body_of("Location", kind, body("Planet")), Some(7), "{kind}");
	}
	for (event, kind, body, reason) in [
		(
			"Location",
			"Coriolis",
			body("Station"),
			"it is its own body",
		),
		("Location", "MegaShip", body("Planet"), "it is in space"),
		("Location", "FleetCarrier", body("Planet"), "it moves"),
		("CarrierJump", "FleetCarrier", body("Planet"), "it moves"),
		(
			"Location",
			"SurfaceStation",
			body("Planet"),
			"ships have that type too",
		),
		("Location", "Unknown", body("Planet"), "it can be anything"),
		(
			"Location",
			"CraterPort",
			body("Star"),
			"nothing lands there",
		),
		("Location", "CraterPort", json!({"BodyID": 7}), "no kind"),
		(
			"Location",
			"CraterPort",
			json!({"BodyID": 70_000, "BodyType": "Planet"}),
			"no body has that ID",
		),
		(
			"Docked",
			"CraterPort",
			json!({}),
			"this event names no body",
		),
	] {
		assert_eq!(body_of(event, kind, body), None, "{event} {kind}: {reason}");
	}
	assert_eq!(
		station("Location", "CraterPort", false, body("Planet")),
		None
	);
}

#[test]
fn a_codex_entry_names_its_region() {
	let entry = json!({
		"event": "CodexEntry", "System": "Col 359 Sector IL-V c3-9", "EntryID": 1_400_102, "BodyID": 2,
		"Name": "$Codex_Ent_Example_Name;", "Category": "$Codex_Category_Biology;",
		"Region": "$Codex_RegionName_18;", "VoucherAmount": 2_500, "Latitude": 1.5,
	});
	let report = system("codexentry/1", entry);
	let [sighting] = &report.codex[..] else {
		panic!("one entry");
	};
	assert_eq!((sighting.entry_id, sighting.body_id), (1_400_102, Some(2)));
	assert_eq!(sighting.name.as_deref(), Some("$Codex_Ent_Example_Name;"));
	assert_eq!(sighting.subcategory, None);
	assert_eq!(sighting.region, CODEX_REGION.read("Inner Orion Spur"));
	assert_eq!(sighting.region, Some(Code::Known(18)));
	message(
		"codexentry/1",
		json!({"System": "Col 359 Sector IL-V c3-9"}),
	)
	.unwrap_err();
}

#[test]
fn a_message_can_do_without_its_sender() {
	let message = json!({
		"$schemaRef": "https://eddn.edcd.io/schemas/dockinggranted/1",
		"header": {"uploaderID": "example", "gameversion": "4.5.0.0", "softwareName": "a \"program\""},
		"message": {"event": "DockingGranted", "timestamp": "2026-01-02T03:04:05Z", "MarketID": 5},
	});
	let text = message.to_string();
	let reduced = without_sender(text.as_bytes()).unwrap();
	assert!(!reduced.contains("example") && !reduced.contains("program"));
	assert_eq!(
		read(reduced.as_bytes()).unwrap(),
		read(text.as_bytes()).unwrap()
	);
	assert_eq!(without_sender(reduced.as_bytes()).unwrap(), reduced);
	without_sender(b"{}").unwrap_err();
}

#[test]
fn only_samples_report_an_organism() {
	for (step, counts) in [("Log", true), ("Sample", true), ("Analyse", false)] {
		let found = message(
			"scanorganic/1",
			json!({"BodyID": 2, "ScanType": step, "Species": "$Codex_Ent_Bacterial_01_Name;"}),
		);
		assert_eq!(matches!(found, Ok(Message::Systems(_))), counts, "{step}");
	}
}

#[test]
fn the_address_must_fit_the_place() {
	let jump = json!({"event": "FSDJump"});
	message("journal/1", jump).unwrap();
	let elsewhere = json!({"event": "FSDJump", "StarPos": [0.0, 0.0, 0.0]});
	message("journal/1", elsewhere).unwrap_err();
	let future = json!({"event": "FSDJump", "timestamp": "2198-09-24T02:41:44Z"});
	message("journal/1", future).unwrap_err();
	let other_name = json!({"event": "FSDJump", "StarSystem": "Col 359 Sector IL-V c3-7"});
	message("journal/1", other_name).unwrap_err();
}

#[test]
fn misplaced_signal_lists_have_no_facts() {
	for (schema, fields) in [
		(
			"fsssignaldiscovered/1",
			json!({"signals": [{"SignalName": "Relay"}]}),
		),
		("fssbodysignals/1", json!({"BodyID": 2, "Signals": []})),
		(
			"journal/1",
			json!({"event": "SAASignalsFound", "BodyID": 2, "Signals": []}),
		),
	] {
		assert!(matches!(
			message(schema, fields.clone()),
			Ok(Message::Systems(_))
		));
		for (key, value) in [
			("StarPos", json!([0, 0, 0])),
			("StarSystem", json!("Col 359 Sector IL-V c3-7")),
		] {
			let mut misplaced = fields.clone();
			misplaced[key] = value;
			assert_eq!(
				message(schema, misplaced.clone()).unwrap(),
				Message::Nothing(MISPLACED)
			);
			for (field, invalid) in [
				("timestamp", json!("invalid")),
				("SystemAddress", Value::Null),
				("StarSystem", json!(" ")),
				("StarPos", json!([1, 2])),
			] {
				let mut broken = misplaced.clone();
				broken[field] = invalid;
				assert!(message(schema, broken).is_err(), "{schema} {field}");
			}
		}
	}
	let elsewhere = json!({"StarPos": [0, 0, 0], "Signals": []});
	message("fssbodysignals/1", elsewhere.clone()).unwrap_err();
	message("fssdiscoveryscan/1", elsewhere).unwrap_err();
}

#[test]
fn a_jump_says_what_is_not_there() {
	let report = system(
		"journal/1",
		json!({
			"event": "FSDJump", "Population": 0, "SystemAllegiance": "",
			"SystemGovernment": "$government_None;", "SystemEconomy": "$economy_None;",
			"SystemSecondEconomy": "$economy_None;", "SystemSecurity": "$GAlAXY_MAP_INFO_state_anarchy;",
		}),
	);
	let society = report.society.unwrap();
	assert!(society.complete);
	assert_eq!(society.population, Some(0));
	assert_eq!(society.allegiance, Some(Code::Known(0)));
	assert_eq!(society.government, Some(Code::Known(0)));
	let factions = report.factions.unwrap();
	assert_eq!(factions.present, []);
	assert_eq!(factions.conflicts, Some(Vec::new()));
	assert_eq!(report.power.unwrap().controlling, None);
}

#[test]
fn scans_are_in_the_units_of_the_model() {
	let report = system(
		"journal/1",
		json!({
			"event": "Scan", "BodyID": 2, "BodyName": "Col 359 Sector IL-V c3-9 1",
			"Parents": [{"Star": 0}], "PlanetClass": "Rocky body", "MassEM": 0.5,
			"Radius": 1_000_000.0, "SurfaceGravity": 9.807, "SurfacePressure": 101_325.0,
			"OrbitalPeriod": 86_400.0, "SemiMajorAxis": 149_597_870_700.0,
			"Atmosphere": "hot thick carbon dioxide atmosphere", "AtmosphereType": "CarbonDioxide",
			"AtmosphereComposition": [{"Name": "CarbonDioxide", "Percent": 99.0}],
			"Composition": {"Rock": 0.5, "Metal": 0.25, "Ice": 0.25}, "Volcanism": "",
			"WasDiscovered": true, "WasMapped": false, "Sparkle": 1,
		}),
	);
	let body = &report.bodies[&2];
	let scan = body.scan.as_ref().unwrap();
	assert!(scan.complete);
	assert_eq!(scan.radius_km, Some(1_000.0));
	assert_eq!(scan.gravity_g, Some(1.0));
	assert_eq!(scan.pressure_atm, Some(1.0));
	assert_eq!(scan.orbit.period_days, Some(1.0));
	assert_eq!(scan.orbit.semi_major_axis_au, Some(1.0));
	assert_eq!(scan.composition.unwrap().rock, 50.0);
	assert_eq!(scan.gases[2], Some(99.0));
	assert_eq!(scan.volcanism, Some(Code::Known(0)));
	assert_eq!(scan.atmosphere, ATMOSPHERE.read("Hot thick Carbon dioxide"));
	let claims = body.claims.unwrap();
	assert_eq!(
		(claims.discovered, claims.mapped, claims.footfall),
		(Some(true), Some(false), None)
	);
	assert_eq!(&*report.unmapped[0].path, "Sparkle");
}

#[test]
fn only_ids_that_fit_an_address_name_a_body() {
	let about = |id: i16| {
		[
			(
				"journal/1",
				json!({"event": "Scan", "BodyID": id, "StarType": "K"}),
			),
			("scanbarycentre/1", json!({"BodyID": id})),
			("fssbodysignals/1", json!({"BodyID": id, "Signals": []})),
			(
				"journal/1",
				json!({"event": "SAASignalsFound", "BodyID": id, "Signals": [],
					"BodyName": "Col 359 Sector IL-V c3-9 1 B Ring"}),
			),
			(
				"scanorganic/1",
				json!({"BodyID": id, "ScanType": "Log", "Species": "Example"}),
			),
		]
	};
	// These say something without their body too.
	let site = |id: i16| {
		let report = system("approachsettlement/1", json!({"BodyID": id, "MarketID": 5}));
		report.stations[0].body_id
	};
	let sighting = |id: i16| {
		let report = system(
			"codexentry/1",
			json!({"System": "Col 359 Sector IL-V c3-9", "BodyID": id, "EntryID": 5}),
		);
		report.codex[0].body_id
	};
	let parent = |id: i16| {
		let mut report = system(
			"journal/1",
			json!({"event": "Scan", "BodyID": 2, "PlanetClass": "Rocky body",
				"Parents": [{"Planet": 1}, {"Null": id}]}),
		);
		let body = report.bodies.remove(&2).unwrap();
		(body.parent, report.bodies.into_keys().collect::<Vec<_>>())
	};
	for id in [0, 511] {
		for (schema, fields) in about(id) {
			system(schema, fields);
		}
		assert_eq!((site(id), sighting(id)), (Some(id), Some(id)));
		assert_eq!(parent(id).0, Some(1));
	}
	for id in [-5, 512, 1500] {
		for (schema, fields) in about(id) {
			let error = message(schema, fields).unwrap_err();
			assert!(
				format!("{error:#}").contains("no body can have the ID"),
				"{schema}"
			);
		}
		assert_eq!((site(id), sighting(id)), (None, None));
		assert_eq!(parent(id), (None, vec![]));
	}
}

#[test]
fn signals_of_a_ring_belong_to_the_body_around() {
	let report = system(
		"journal/1",
		json!({
			"event": "SAASignalsFound", "BodyID": 9, "BodyName": "Col 359 Sector IL-V c3-9 1 B Ring",
			"Signals": [{"Type": "Alexandrite", "Count": 2}],
		}),
	);
	assert!(report.bodies.is_empty());
	let [ring] = &report.ring_signals[..] else {
		panic!("one ring");
	};
	assert_eq!(ring.body, BodyName::Designation("1".into()));
	assert_eq!((ring.ordinal, ring.ring_body_id), (2, 9));
	assert_eq!(ring.signals.counts[0].1, 2);
}

#[test]
fn sources_in_space_are_counted_by_kind() {
	let report = system(
		"fsssignaldiscovered/1",
		json!({"signals": [
			{"SignalName": "$MULTIPLAYER_SCENARIO79_TITLE;", "SignalType": "ResourceExtraction"},
			{"SignalName": "$MULTIPLAYER_SCENARIO79_TITLE;", "SignalType": "ResourceExtraction"},
			{"SignalName": "$Warzone_PointRace_High:#index=3;", "SignalType": "Combat"},
			{"SignalName": "Old Relay", "SignalType": "Installation"},
			{"SignalName": "Example Port", "SignalType": "StationCoriolis", "IsStation": true},
			{"SignalName": "$USS;", "SignalType": "USS", "USSType": "$USS_Type_Salvage;"},
			{"SignalName": "EXAMPLE SHIP A1B-C2D", "SignalType": "FleetCarrier", "IsStation": true},
		]}),
	);
	assert!(report.place_is_hearsay);
	let mut signals: Vec<_> = report
		.signals
		.iter()
		.map(|signal| {
			let name = match &signal.kind {
				Code::Known(code) => SYSTEM_SIGNAL.name_of(*code).unwrap(),
				Code::New(name) => name,
			};
			(name, signal.name.as_deref(), signal.count)
		})
		.collect();
	signals.sort_unstable();
	assert_eq!(
		signals,
		[
			("conflict_zone_high", None, 1),
			("installation", Some("Old Relay"), 1),
			("resource_site_hazardous", None, 2),
		]
	);
	let [carrier] = &report.carriers[..] else {
		panic!("one carrier");
	};
	assert_eq!(&*carrier.call_sign, "A1B-C2D");
	assert_eq!(carrier.name.as_deref(), Some("EXAMPLE SHIP"));
}

#[test]
fn both_shapes_of_modules_are_read() {
	let trade = json!({"systemName": "Sol", "stationName": "Example", "marketId": 128_000_000});
	for (schema, modules) in [
		("outfitting/2", json!(["Hpt_Cannon_Fixed_Small"])),
		(
			"outfitting/3",
			json!([{"Name": "hpt_cannon_fixed_small", "id": 1, "BuyPrice": 5}]),
		),
	] {
		let mut trade = trade.clone();
		trade["modules"] = modules;
		let Ok(Message::Station {
			system, station, ..
		}) = message(schema, trade)
		else {
			panic!("a station");
		};
		assert_eq!(system.as_deref(), Some("Sol"));
		let modules = station.modules.unwrap();
		assert!(matches!(modules.items[..], [Code::Known(_)]));
		assert_eq!(station.ships, None);
	}
}

/// Each side as symbols with price and quantity, or `None` if it is unknown.
type Side = Option<Vec<(String, i32, i32)>>;

fn offers(schema: &str, items: &Value) -> Result<(Side, Side)> {
	let fields = json!({"event": "FCMaterials", "MarketID": 3_700_000_000_i64,
		"CarrierID": "A1B-C2D", "Items": items});
	let Message::Station {
		system: None,
		station,
		unmapped,
	} = message(schema, fields)?
	else {
		panic!("a station without a place");
	};
	assert_eq!(
		(station.id, station.name.as_deref()),
		(3_700_000_000, Some("A1B-C2D"))
	);
	assert!(
		unmapped
			.iter()
			.all(|fact| matches!(&*fact.path, "StarSystem" | "SystemAddress" | "StarPos"))
	);
	let side = |offers: Option<MaterialOffers>| -> Side {
		let items = offers?.items.into_iter();
		Some(
			items
				.map(|offer| {
					let name = match &offer.material {
						Code::Known(code) => ONFOOT_MATERIAL.name_of(*code).unwrap(),
						Code::New(name) => name,
					};
					(name.to_owned(), offer.price, offer.quantity)
				})
				.collect(),
		)
	};
	Ok((
		side(station.material_sales),
		side(station.material_purchases),
	))
}

#[test]
fn both_forms_of_carrier_materials_give_the_same_lists() {
	let order = |name: &str, price: i32, stock: i32, demand: i32| json!({"id": 1, "Name": name, "Price": price, "Stock": stock, "Demand": demand});
	// An order with nothing left is on neither side.
	let journal = json!([
		order("$Aerogel_Name;", 10, 2, 0),
		order("$Aerogel_Name;", 5, 0, 0),
		order("$Future_Thing_Name;", 20, 3, 0),
		order("$WeaponSchematic_Name;", 30, 0, 4),
	]);
	let capi = json!({
		"sales": {
			"1": {"id": 1, "name": "future_thing", "price": 20, "stock": 3},
			"2": {"id": 2, "name": "aerogel", "price": 10, "stock": 2},
			"3": {"id": 3, "name": "graphene", "price": 5, "stock": 0},
		},
		"purchases": [{"name": "weaponschematic", "price": 30, "outstanding": 4, "total": 9}],
	});
	let expected = (
		Some(vec![
			("aerogel".into(), 10, 2),
			("future_thing".into(), 20, 3),
		]),
		Some(vec![("weaponschematic".into(), 30, 4)]),
	);
	assert_eq!(offers("fcmaterials_journal/1", &journal).unwrap(), expected);
	assert_eq!(offers("fcmaterials_capi/1", &capi).unwrap(), expected);
}

#[test]
fn a_missing_list_of_materials_is_not_an_empty_one() {
	let empty = || Some(Vec::new());
	for (items, expected) in [
		(json!([]), (empty(), empty())),
		(json!({"sales": [], "purchases": []}), (empty(), empty())),
		(json!({"sales": {}}), (empty(), None)),
		(json!({"sales": null, "purchases": []}), (None, empty())),
		(json!({}), (None, None)),
		(Value::Null, (None, None)),
	] {
		assert_eq!(
			offers("fcmaterials_capi/1", &items).unwrap(),
			expected,
			"{items}"
		);
	}
}

#[test]
fn impossible_lists_of_materials_are_rejected() {
	let sale = |name: Value, price: Value, stock: Value| json!({"sales": {"1": {"name": name, "price": price, "stock": stock}}});
	for items in [
		json!("a"),
		json!({"sales": 5}),
		json!([{"Price": 1, "Stock": 1, "Demand": 0}]),
		sale(json!("$;"), json!(1), json!(1)),
		sale(json!("a".repeat(129)), json!(1), json!(1)),
		sale(json!("a"), json!(-1), json!(1)),
		sale(json!("a"), json!(1), json!(-1)),
		sale(json!("a"), json!(1.5), json!(1)),
		sale(json!("a"), Value::Null, json!(1)),
		json!({"purchases": [{"name": "a", "price": 1, "outstanding": 1},
			{"name": "$A_name;", "price": 2, "outstanding": 1}]}),
	] {
		assert!(offers("fcmaterials_capi/1", &items).is_err(), "{items}");
	}
}

#[test]
fn a_route_reports_every_system_on_it() {
	let hop = json!({
		"StarSystem": "Col 359 Sector IL-V c3-9", "SystemAddress": ADDRESS,
		"StarPos": [-251.25, 130.75, 294.6875], "StarClass": "K",
	});
	let route = json!({"event": "NavRoute", "Route": [hop, hop]});
	let Ok(Message::Systems(reports)) = message("navroute/1", route) else {
		panic!("systems");
	};
	assert_eq!(reports.len(), 2);
	assert!(reports.iter().all(|report| report.star_class.is_some()));
	assert!(reports.iter().all(|report| report.seen_at().is_none()));
}

#[test]
fn both_sources_agree_about_a_planet() {
	let eddn = system(
		"journal/1",
		json!({
			"event": "Scan", "BodyID": 2, "BodyName": "Col 359 Sector IL-V c3-9 1",
			"Parents": [{"Star": 0}], "PlanetClass": "High metal content body", "MassEM": 0.25,
			"Radius": 4_000_000.0, "SurfaceGravity": 19.614, "SurfaceTemperature": 300.5,
			"SurfacePressure": 202_650.0, "OrbitalPeriod": 172_800.0, "RotationPeriod": -43_200.0,
			"SemiMajorAxis": 299_195_741_400.0, "AxialTilt": 0.5, "TidalLock": false,
			"Landable": true, "TerraformState": "Terraformable",
			"Volcanism": "minor silicate vapour geysers volcanism",
			"Atmosphere": "thin sulfur dioxide atmosphere", "AtmosphereType": "SulphurDioxide",
			"AtmosphereComposition": [{"Name": "SulphurDioxide", "Percent": 100.0}],
			"Composition": {"Rock": 0.75, "Metal": 0.25, "Ice": 0.0},
			"Materials": [{"Name": "iron", "Percent": 20.5}],
			"Rings": [{
				"Name": "Col 359 Sector IL-V c3-9 1 A Ring", "RingClass": "eRingClass_MetalRich",
				"MassMT": 5.0, "InnerRad": 2_000.0, "OuterRad": 3_000.0,
			}],
		}),
	);
	let spansh = json!({
		"id64": ADDRESS, "name": "Col 359 Sector IL-V c3-9", "date": "2026-01-02T03:04:05Z",
		"coords": {"x": -251.25, "y": 130.75, "z": 294.6875},
		"bodies": [{
			"id64": ADDRESS + (2_u64 << 55), "bodyId": 2, "name": "Col 359 Sector IL-V c3-9 1",
			"type": "Planet", "subType": "High metal content world", "parents": [{"Star": 0}],
			"updateTime": "2026-01-02T03:04:05Z", "earthMasses": 0.25, "radius": 4_000.0,
			"gravity": 2.0, "surfaceTemperature": 300.5, "surfacePressure": 2.0,
			"orbitalPeriod": 2.0, "rotationalPeriod": -0.5, "semiMajorAxis": 2.0, "axialTilt": 0.5,
			"rotationalPeriodTidallyLocked": false, "isLandable": true,
			"terraformingState": "Terraformable", "volcanismType": "Minor Silicate Vapour Geysers",
			"atmosphereType": "Thin Sulphur dioxide",
			"atmosphereComposition": {"Sulphur dioxide": 100.0},
			"solidComposition": {"Rock": 75.0, "Metal": 25.0, "Ice": 0.0},
			"materials": {"Iron": 20.5},
			"rings": [{
				"name": "Col 359 Sector IL-V c3-9 1 A Ring", "type": "Metal Rich", "mass": 5.0,
				"innerRadius": 2_000.0, "outerRadius": 3_000.0,
			}],
		}],
	});
	let spansh = crate::spansh::read(spansh.to_string().as_bytes()).unwrap();
	assert_eq!(
		(&eddn.unmapped[..], &spansh.unmapped[..]),
		(&[][..], &[][..])
	);
	assert_eq!(eddn.name, spansh.name);
	assert_eq!(eddn.position, spansh.position);
	let mut body = eddn.bodies[&2].clone();
	assert!(body.claims.take().is_some());
	assert_eq!(body, spansh.bodies[&2]);
}
