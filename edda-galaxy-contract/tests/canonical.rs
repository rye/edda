use std::collections::{BTreeMap, BTreeSet};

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
			artifact_sha256: Some("a".repeat(64)),
			record_sha256: "b".repeat(64),
			record_digest_scope: RecordDigestScope::CanonicalSourceJson,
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
			primary_star_class_ambiguous: false,
			population: Some(fact(0)),
			allegiance: None,
			government: None,
			extensions: [(
				"spansh".into(),
				[(
					"futureSystemField".into(),
					fact(json!({"accepted":true})).into(),
				)]
				.into(),
			)]
			.into(),
		},
		bodies: vec![BodyDetail {
			identity: body.clone(),
			identity_support: fact(()).support,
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
				[("radius".into(), fact(json!(1234.5)).into())].into(),
			)]
			.into(),
		}],
		stations: vec![StationDetail {
			market_id: SystemAddress::new(4_374_738_435),
			identity_support: fact(()).support,
			parent_body: Some(fact(body)),
			name: Some(fact("Synthetic Port".into())),
			station_type: None,
			carrier_docking_access: None,
			services: Some(fact(vec![])),
			extensions: BTreeMap::default(),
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
fn packed_envelope_excludes_external_metadata_and_requires_exact_membership() -> Result<()> {
	let aggregate = details();
	let (metadata, tree) = aggregate.clone().into_parts();
	let members = [tree.key].into();
	let mut packed = PackedDetails {
		contract: VERSION.into(),
		systems: vec![tree],
	};
	packed.normalize();
	packed.validate(World::Live, &members)?;
	let wire = serde_json::to_value(&packed)?;
	assert!(wire["systems"][0].get("metadata").is_none());
	let decoded: PackedDetails = serde_json::from_value(wire)?;
	assert_eq!(
		SystemDetails::from_parts(metadata, decoded.systems[0].clone())?,
		aggregate
	);
	assert!(packed.validate(World::Legacy, &members).is_err());
	assert!(packed.validate(World::Live, &BTreeSet::default()).is_err());
	packed.systems.push(packed.systems[0].clone());
	assert!(packed.validate(World::Live, &members).is_err());
	assert_eq!(encoded_bytes(&"abc", 5)?, 5);
	assert!(encoded_bytes(&"abc", 4).is_err());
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
				[("unknown".into(), fact(payload.clone()).into())].into(),
			);
			assert!(d.validate().is_err(), "{scope}: {payload}");
		}
	}
}

#[test]
fn encoded_inspection_errors_defer_instead_of_bypassing_guard() {
	let encoded = format!(
		"{}{{\"market\":{{\"commodities\":[]}}}}{}",
		"[".repeat(140),
		"]".repeat(140)
	);
	for text in [encoded, "{not valid JSON".into()] {
		let mut d = details();
		d.metadata.extensions.insert(
			"future".into(),
			[("encoded".into(), fact(json!(text)).into())].into(),
		);
		assert!(d.validate().is_err());
	}
}

#[test]
fn invalid_provenance_and_aggregate_relationships_fail() {
	let mut d = details();
	d.stations[0].parent_body = Some(fact(BodyIdentity::GameBodyId(SystemAddress::new(999))));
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

#[test]
fn field_winners_and_unknown_partial_extensions_survive_replay() -> Result<()> {
	let mut retained = fact(json!(9));
	let mut dump = fact(json!(2));
	dump.observed_at = Some("2026-10-18T20:55:18Z".into());
	retained.reconcile(&dump)?;
	assert_eq!(retained.value, 9);
	let mut reversed = dump;
	reversed.reconcile(&fact(json!(9)))?;
	assert_eq!(reversed, retained);
	let mut same_instant = fact(json!(9));
	same_instant.observed_at = Some("2026-11-01T20:13:24+01:00".into());
	retained.reconcile(&same_instant)?;
	assert_eq!(
		retained.observed_at.as_deref(),
		Some("2026-11-01T19:13:24.000000000Z")
	);
	let first = fact(json!({"kept":1}));
	let mut second = fact(json!({"added":2}));
	second.observed_at = Some("2026-11-02T00:00:00Z".into());
	let mut a: Extension = first.clone().into();
	a.observe(second.clone())?;
	let mut b: Extension = second.into();
	b.observe(first)?;
	assert_eq!(a, b);
	assert_eq!(a.observations.len(), 2);
	assert_eq!(a.observations[0].value["kept"], 1);
	assert_eq!(a.observations[1].value["added"], 2);
	assert_eq!(a.reported_value()?, json!({"kept":1,"added":2}));
	// An original artifact can be unavailable in retained evidence. Never invent
	// a raw-artifact digest or mislabel a legacy semantic observation hash.
	let mut legacy = fact(json!(1));
	let mut support = legacy.support.pop_first().unwrap();
	support.artifact_sha256 = None;
	support.record_digest_scope = RecordDigestScope::LegacyObservation;
	legacy.support.insert(support);
	legacy.validate()?;
	Ok(())
}

#[test]
fn primary_classification_never_guesses_between_conflicting_claims() -> Result<()> {
	let mut d = details();
	d.bodies[0].body_type = Some(fact("Star".into()));
	d.bodies[0].main_star = Some(fact(true));
	d.bodies[0].spectral_class = Some(fact("G".into()));
	d.refresh_primary_star_class();
	assert_eq!(d.metadata.primary_star_class.as_ref().unwrap().value, "G");
	let mut other = d.bodies[0].clone();
	other.identity = BodyIdentity::GameBodyId(SystemAddress::new(2));
	other.body_address = Some(SystemAddress::new(42));
	d.bodies.push(other);
	d.refresh_primary_star_class();
	assert!(d.metadata.primary_star_class.is_none());
	assert!(d.metadata.primary_star_class_ambiguous);
	assert_eq!(d.bodies[0].spectral_class.as_ref().unwrap().value, "G");
	d.validate()?;
	Ok(())
}

fn witnessed(value: i32, at: &str, witness: &str) -> Fact<i32> {
	let mut value = fact(value);
	value.observed_at = Some(at.into());
	let mut support = value.support.pop_first().unwrap();
	support.source = witness.into();
	support.original_timestamp = Some(at.into());
	value.support.insert(support);
	value
}

#[test]
fn winning_observation_support_is_permutation_and_replay_invariant() -> Result<()> {
	let input = [
		witnessed(1, "2026-10-18T00:00:00Z", "A"),
		witnessed(2, "2026-10-19T00:00:00Z", "B"),
		witnessed(1, "2026-11-01T00:00:00Z", "C"),
		witnessed(1, "2026-11-01T01:00:00+01:00", "D"),
	];
	// Independently specified support policy: only C+D support the winning
	// observation. Earlier A is not retained through a later equal-valued fact.
	for a in 0..4 {
		for b in 0..4 {
			for c in 0..4 {
				for d in 0..4 {
					let order = [a, b, c, d];
					if order
						.into_iter()
						.collect::<std::collections::BTreeSet<_>>()
						.len()
						!= 4
					{
						continue;
					}
					let mut retained = input[a].clone();
					for index in [b, c, d] {
						retained.reconcile(&input[index])?;
					}
					assert_eq!(retained.value, 1);
					assert_eq!(
						retained.observed_at.as_deref(),
						Some("2026-11-01T00:00:00.000000000Z")
					);
					assert_eq!(
						retained
							.support
							.iter()
							.map(|s| s.source.as_str())
							.collect::<Vec<_>>(),
						["C", "D"]
					);
					let expected = retained.clone();
					for index in order {
						retained.reconcile(&input[index])?;
					}
					assert_eq!(retained, expected, "replay {order:?}");
				}
			}
		}
	}
	Ok(())
}

#[test]
fn equal_observation_support_overflow_defers_atomically_in_either_order() -> Result<()> {
	let instant = "2026-11-01T00:00:00Z";
	let mut full = witnessed(1, instant, "witness-000");
	for i in 1..256 {
		full.reconcile(&witnessed(1, instant, &format!("witness-{i:03}")))?;
	}
	assert_eq!(full.support.len(), 256);
	let extra = witnessed(1, instant, "witness-256");
	let before = full.clone();
	assert!(full.reconcile(&extra).is_err());
	assert_eq!(full, before);
	let mut reversed = extra;
	let before_reversed = reversed.clone();
	assert!(reversed.reconcile(&before).is_err());
	assert_eq!(reversed, before_reversed);
	// A strictly newer equal-valued observation has its own support set. It
	// replaces rather than unions the earlier instant, so no overflow is invented.
	let newer = witnessed(1, "2026-11-02T00:00:00Z", "newer");
	full.reconcile(&newer)?;
	assert_eq!(full.support, newer.support);
	full.reconcile(&before)?;
	assert_eq!(full.support, newer.support);
	Ok(())
}
