use anyhow::Result;
use edda_galaxy_contract::*;
use serde_json::json;

fn fact<T>(value: T) -> Fact<T> {
	Fact {
		value,
		observed_at: Some("2026-11-01T19:13:24Z".into()),
		support: [Support {
			source: "synthetic-spansh".into(),
			source_schema: "synthetic-fixture-v1".into(),
			transformation: VERSION.into(),
			artifact_sha256: "a".repeat(64),
			record_sha256: "b".repeat(64),
			source_path: "/synthetic/value".into(),
			original_timestamp: Some("2026-11-01 19:13:24".into()),
		}]
		.into(),
	}
}
fn details() -> SystemDetails {
	let body = BodyIdentity::GameBodyId(SystemAddress::new(1));
	SystemDetails {
		key: SystemKey {
			world: World::Live,
			address: SystemAddress::new(u64::MAX),
		},
		metadata: SystemMetadata {
			primary_star_class: None,
			population: Some(fact(0)),
			allegiance: None,
			government: None,
			extensions: [(
				"spansh".into(),
				[("futureSystemField".into(), fact(json!({"accepted":true})))].into(),
			)]
			.into(),
		},
		bodies: vec![BodyDetail {
			identity: body.clone(),
			body_address: Some(SystemAddress::new(u64::MAX - 1)),
			name: Some(fact("Synthetic 1".into())),
			body_type: Some(fact("Planet".into())),
			sub_type: None,
			main_star: None,
			spectral_class: None,
			landable: Some(fact(false)),
			temperature_k: None,
			materials_percent: None,
			parents: Some(fact(vec![ParentRef {
				source_kind: "Star".into(),
				game_body_id: SystemAddress::new(0),
			}])),
			extensions: [(
				"spansh".into(),
				[("radius".into(), fact(json!(1234.5)))].into(),
			)]
			.into(),
		}],
		stations: vec![StationDetail {
			market_id: SystemAddress::new(4374738435),
			parent_body: Some(body),
			name: Some(fact("Synthetic Port".into())),
			station_type: None,
			carrier_docking_access: None,
			services: Some(fact(vec![])),
			extensions: Default::default(),
		}],
	}
}

#[test]
fn canonical_wire_preserves_extensions_times_zero_and_relationships() -> Result<()> {
	let d = details();
	d.validate()?;
	let wire = serde_json::to_value(&d)?;
	assert_eq!(wire["key"]["address"], "18446744073709551615");
	assert_eq!(wire["bodies"][0]["body_address"], "18446744073709551614");
	assert_eq!(wire["metadata"]["population"]["value"], 0);
	assert_eq!(wire["bodies"][0]["landable"]["value"], false);
	assert_eq!(wire["stations"][0]["services"]["value"], json!([]));
	let roundtrip: SystemDetails = serde_json::from_value(wire)?;
	roundtrip.validate()?;
	assert_eq!(roundtrip, d);
	Ok(())
}

#[test]
fn market_payloads_are_rejected_at_every_extension_scope() {
	for payload in [
		json!("{\"market\":{\"commodities\":[]}}"),
		json!({"market":{"commodities":[]}}),
		json!([{"future":{"stock":0}}]),
		json!({"outfitting":{"modules":[]}}),
		json!({"Market.json":{"Items":[]}}),
	] {
		for scope in 0..3 {
			let mut d = details();
			let extensions = match scope {
				0 => &mut d.metadata.extensions,
				1 => &mut d.bodies[0].extensions,
				_ => &mut d.stations[0].extensions,
			};
			extensions.insert(
				"future-source".into(),
				[("unknown".into(), fact(payload.clone()))].into(),
			);
			assert!(d.validate().is_err(), "{scope}: {payload}");
		}
	}
}

#[test]
fn invalid_provenance_and_aggregate_relationships_fail() {
	let mut d = details();
	d.stations[0].parent_body = Some(BodyIdentity::GameBodyId(SystemAddress::new(999)));
	assert!(d.validate().is_err());
	d = details();
	d.bodies.push(d.bodies[0].clone());
	assert!(d.validate().is_err());
	d = details();
	d.metadata.population.as_mut().unwrap().support.clear();
	assert!(d.validate().is_err());
	d = details();
	d.metadata.population.as_mut().unwrap().observed_at = Some("not-a-time".into());
	assert!(d.validate().is_err());
}
