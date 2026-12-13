use super::*;

fn overlay_updates(dump: &SystemDetails) -> Result<[PendingSystemUpdate; 3]> {
	let f = fixture();
	let row = &f["legacy_overlay"];
	let body_data = &row["data"];
	let provenance = crate::expand_provenance(&row["provenance"], body_data)?;
	let body = PendingSystemUpdate::from_body_overlay(
		dump.key,
		SystemAddress::new(1),
		10,
		body_data,
		&provenance,
	)?;
	let metadata = json!({"population": 120});
	let provenance = crate::expand_provenance(&row["provenance"], &metadata)?;
	let system = PendingSystemUpdate::from_system_overlay(dump.key, 11, &metadata, &provenance)?;
	let station_data = json!({
		"name": "Synthetic Renamed Port",
		"position": {"systemAddress": dump.key.address},
	});
	let provenance = crate::expand_provenance(&row["provenance"], &station_data)?;
	let station = PendingSystemUpdate::from_station_overlay(
		dump.key,
		dump.stations[0].market_id,
		12,
		&station_data,
		&provenance,
	)?
	.context("station should belong to the fixture system")?;
	Ok([body, system, station])
}

#[test]
fn packed_and_unpacked_details_match_in_every_replay_order() -> Result<()> {
	let f = fixture();
	let older_dump = spansh_record(&f["inputs"][0], World::Live, None)?.details;
	let second_dump = spansh_record(&f["inputs"][1], World::Live, None)?.details;
	let dump = reconcile_details(&older_dump, &second_dump)?;
	let [body, system, station] = overlay_updates(&dump)?;
	let other = system.coalesce(&station)?;
	let (metadata, tree) = dump.into_parts();
	let unpacked = SystemDetails::from_parts(metadata.clone(), tree.clone())?;
	let mut envelope = PackedDetails {
		contract: VERSION.into(),
		systems: vec![tree],
	};
	envelope.normalize();
	envelope.validate(unpacked.key.world, &[unpacked.key].into())?;
	let mut decoded = codec::decode_packed(codec::packed(&envelope)?)?;
	assert_eq!(decoded, envelope);
	let packed = SystemDetails::from_parts(metadata, decoded.systems.remove(0))?;
	let expected = other.apply(&body.apply(&unpacked)?)?;
	for order in PERMUTATIONS {
		for initial in [&packed, &unpacked] {
			let mut details = initial.clone();
			for input in order {
				details = match input {
					0 => body.apply(&details)?,
					1 => other.apply(&details)?,
					2 => reconcile_details(&details, &older_dump)?,
					_ => unreachable!("fixture has three inputs"),
				};
			}
			assert_eq!(details, expected, "delivery order {order:?}");
			assert_eq!(details, body.apply(&details)?);
			assert_eq!(details, other.apply(&details)?);
		}
	}

	let temperature = expected.bodies[1].temperature_k.as_ref().unwrap();
	assert_eq!(temperature.value.get(), 170.);
	assert_live_overlay_witness(temperature, "/surfaceTemperature");
	assert_eq!(expected.bodies[1].landable, unpacked.bodies[1].landable);
	let population = expected.metadata.population.as_ref().unwrap();
	assert_eq!(population.value, 120);
	assert_live_overlay_witness(population, "/population");
	let station = &expected.stations[0];
	assert_eq!(station.parent_body, unpacked.stations[0].parent_body);
	assert_eq!(station.station_type, unpacked.stations[0].station_type);
	let name = station.name.as_ref().unwrap();
	assert_eq!(name.value, "Synthetic Renamed Port");
	assert_live_overlay_witness(name, "/name");
	assert!(station.identity_support.iter().any(|witness| {
		witness.source_path == "/key" && witness.record_sha256 == "a".repeat(64)
	}));
	Ok(())
}

#[test]
fn coalesced_updates_match_sequential_application_below_caps() -> Result<()> {
	let dump = spansh_record(&fixture()["inputs"][0], World::Live, None)?.details;
	let [body, system, station] = overlay_updates(&dump)?;
	let data = json!({"population": 120});
	let provenance = crate::expand_provenance(
		&json!({"v":[["2026-11-02T00:00:00Z", "b".repeat(64), "synthetic-eddn"]], "x":{}}),
		&data,
	)?;
	let other_system = PendingSystemUpdate::from_system_overlay(dump.key, 12, &data, &provenance)?;
	let updates = [body, system, station.coalesce(&other_system)?];
	let expected = updates[0].coalesce(&updates[1])?.coalesce(&updates[2])?;
	let applied = expected.apply(&dump)?;
	assert_eq!(
		applied.metadata.population.as_ref().unwrap().support.len(),
		2
	);
	for [a, b, c] in PERMUTATIONS {
		let (a, b, c) = (&updates[a], &updates[b], &updates[c]);
		assert_eq!(a.coalesce(b)?.coalesce(c)?, expected);
		assert_eq!(a.coalesce(&b.coalesce(c)?)?, expected);
		assert_eq!(c.apply(&b.apply(&a.apply(&dump)?)?)?, applied);
		assert_eq!(a.coalesce(a)?, *a);
	}
	assert_eq!(expected.key(), dump.key);
	assert_eq!(expected.source_position(), 12);
	assert_eq!(expected.coalesce(&updates[0])?, expected);
	assert_eq!(expected.coalesce(&updates[2])?, expected);
	let bytes = serde_json::to_vec(&expected)?;
	assert_eq!(bytes.len(), expected.encoded_len()?);
	assert_eq!(
		serde_json::from_slice::<PendingSystemUpdate>(&bytes)?,
		expected
	);
	Ok(())
}

#[test]
fn older_source_time_loses_even_at_a_higher_source_position() -> Result<()> {
	let f = fixture();
	let dump = spansh_record(&f["inputs"][0], World::Live, None)?.details;
	let [newer, _, _] = overlay_updates(&dump)?;
	let data = json!({"surfaceTemperature": 160, "isLandable": null});
	let provenance = crate::expand_provenance(
		&json!({"v":[["2026-10-25T00:00:00Z", "b".repeat(64), "synthetic-eddn"]], "x":{}}),
		&data,
	)?;
	let older = PendingSystemUpdate::from_body_overlay(
		dump.key,
		SystemAddress::new(1),
		20,
		&data,
		&provenance,
	)?;
	let combined = newer.coalesce(&older)?;
	assert_eq!(combined, older.coalesce(&newer)?);
	assert_eq!(combined.source_position(), 20);
	let details = combined.apply(&dump)?;
	let body = &details.bodies[1];
	assert_eq!(body.landable, dump.bodies[1].landable);
	assert_eq!(
		body.temperature_k,
		newer.apply(&dump)?.bodies[1].temperature_k
	);
	assert_eq!(body.temperature_k.as_ref().unwrap().value.get(), 170.);
	Ok(())
}

#[test]
fn pending_updates_reject_cross_system_and_cross_world_application() -> Result<()> {
	let f = fixture();
	let dump = spansh_record(&f["inputs"][0], World::Live, None)?.details;
	let [update, _, _] = overlay_updates(&dump)?;
	for (address, world) in [
		(SystemAddress::new(42), World::Live),
		(dump.key.address, World::Legacy),
	] {
		let mut other = dump.clone();
		other.key = SystemKey { address, world };
		let different = PendingSystemUpdate::new(13, other.clone())?;
		assert!(update.coalesce(&different).is_err());
		assert!(update.apply(&other).is_err());
	}
	Ok(())
}

#[test]
fn pending_provenance_cap_preserves_both_inputs() -> Result<()> {
	let f = fixture();
	let dump = spansh_record(&f["inputs"][0], World::Live, None)?.details;
	let mut a = dump.clone();
	let mut b = dump.clone();
	let fact = a.metadata.population.as_mut().unwrap();
	let witness = fact.support.first().unwrap().clone();
	fact.support.extend((0..255).map(|n| Support {
		record_sha256: format!("{n:064x}"),
		..witness.clone()
	}));
	b.metadata.population.as_mut().unwrap().support = [Support {
		record_sha256: "f".repeat(64),
		..witness
	}]
	.into();
	let a = PendingSystemUpdate::new(1, a)?;
	let b = PendingSystemUpdate::new(2, b)?;
	let unchanged = (a.clone(), b.clone());
	let err = a.coalesce(&b).unwrap_err();
	assert!(format!("{err:#}").contains("fact provenance cap exceeded"));
	assert_eq!(
		b.apply(&a.apply(&dump)?).unwrap_err().to_string(),
		"fact provenance cap exceeded; defer observation"
	);
	assert_eq!((a, b), unchanged);
	Ok(())
}

#[test]
fn encoded_pending_cap_includes_progress_and_preserves_both_inputs() -> Result<()> {
	let dump = spansh_record(&fixture()["inputs"][0], World::Live, None)?.details;
	let stamp = dump.metadata.population.as_ref().unwrap();
	let known = Fact {
		value: String::new(),
		observed_at: stamp.observed_at.clone(),
		support: stamp.support.clone(),
	};
	let mut a = dump.clone();
	let mut b = dump;
	a.metadata.allegiance = Some(known.clone());
	b.metadata.government = Some(known);
	let overhead = encoded_bytes(&reconcile_details(&a, &b)?, MAX_SYSTEM_BYTES)?;
	let available = MAX_SYSTEM_BYTES - overhead;
	a.metadata.allegiance.as_mut().unwrap().value = "a".repeat(available / 2);
	b.metadata.government.as_mut().unwrap().value = "b".repeat(available - available / 2);
	let a = PendingSystemUpdate::new(1, a)?;
	let b = PendingSystemUpdate::new(2, b)?;
	let unchanged = (a.clone(), b.clone());
	let err = a.coalesce(&b).unwrap_err();
	assert_eq!(err.to_string(), "encoding pending system update");
	assert!(format!("{err:#}").contains("encoded replacement exceeds byte cap"));
	assert_eq!((a, b), unchanged);
	Ok(())
}

#[test]
fn equal_rank_extension_witnesses_coalesce_in_either_direction() -> Result<()> {
	let mut a = spansh_record(&fixture()["inputs"][0], World::Live, None)?.details;
	a.bodies.clear();
	a.stations.clear();
	a.refresh_primary_star_class();
	let mut b = a.clone();
	let history = b
		.metadata
		.extensions
		.get_mut("spansh")
		.unwrap()
		.get_mut("futureSystemField")
		.unwrap();
	let mut second = history.observations[0].clone();
	second.support = second
		.support
		.into_iter()
		.map(|witness| Support {
			record_sha256: "a".repeat(64),
			..witness
		})
		.collect();
	history.observations.push(second);
	let a = PendingSystemUpdate::new(1, a)?;
	let b = PendingSystemUpdate::new(2, b)?;
	let forward = a.coalesce(&b)?;
	assert_eq!(forward, b.coalesce(&a)?);
	let wire = serde_json::to_value(&forward)?;
	let history =
		&wire["delta"]["metadata"]["extensions"]["spansh"]["futureSystemField"]["observations"];
	assert_eq!(history.as_array().unwrap().len(), 1);
	assert_eq!(history[0]["support"].as_array().unwrap().len(), 2);
	Ok(())
}
