//! Shared normalization and retained station projection.
use crate::{Patch, backfill, chunks, id, patch};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::BTreeMap;

const BACKFILL_PREFIX: &str = "backfill:stations:";

const SPANSH_FIELDS: [&str; 4] = ["type", "landingPads", "services", "distanceToArrival"];

pub(crate) fn capability(field: &str, value: &Value) -> Option<Value> {
	match field {
		"landingPads" => {
			let count = |key: &str, journal_key: &str| {
				value
					.get(key)
					.or_else(|| value.get(journal_key))
					.and_then(Value::as_u64)
			};
			Some(json!({
				"small": count("small", "Small")?,
				"medium": count("medium", "Medium")?,
				"large": count("large", "Large")?,
			}))
		}
		"services" => {
			let mut values = value
				.as_array()?
				.iter()
				.map(|v| v.as_str().map(service))
				.collect::<Option<Vec<_>>>()?;
			values.sort_unstable();
			values.dedup();
			Some(json!(values))
		}
		"distanceToArrival" => value
			.as_f64()
			.filter(|distance| distance.is_finite() && *distance >= 0.0)
			.map(|_| value.clone()),
		"type" => value.as_str().map(|_| value.clone()),
		_ => None,
	}
}

fn service(value: &str) -> &str {
	match symbol(value).as_str() {
		"apexinterstellar" | "apexinterstellartransport" => "Apex Interstellar",
		"autodock" => "Auto Dock",
		"bartender" | "bar" => "Bartender",
		"blackmarket" => "Black Market",
		"carrierfuel" | "fleetcarrierfuel" => "Fleet Carrier Fuel",
		"carriermanagement" | "fleetcarriermanagement" => "Fleet Carrier Management",
		"carriervendor" | "fleetcarriervendor" => "Fleet Carrier Vendor",
		"commodities" | "commoditymarket" | "market" => "Commodities",
		"contacts" => "Contacts",
		"crewlounge" => "Crew Lounge",
		"dock" | "docking" => "Docking",
		"engineer" | "engineering" => "Engineering",
		"flightcontroller" | "flightcontrol" => "Flight Control",
		"frontline" | "frontlinesolutions" => "Frontline Solutions",
		"facilitator" | "interstellarfactors" | "interstellarfactorscontact" => {
			"Interstellar Factors"
		}
		"materialtrader" => "Material Trader",
		"missions" | "missionboard" => "Mission Board",
		"outfitting" => "Outfitting",
		"pioneersupplies" => "Pioneer Supplies",
		"powerplay" => "Powerplay",
		"refuel" | "refuelservice" => "Refuel",
		"repair" => "Repair",
		"rearm" | "restock" => "Restock",
		"redemptionoffice" | "voucherredemption" => "Redemption Office",
		"searchandrescue" | "searchrescue" => "Search and Rescue",
		"shipyard" => "Shipyard",
		"socialspace" => "Social Space",
		"stationmenu" => "Station Menu",
		"squadronbank" => "Squadron Bank",
		"stationoperations" => "Station Operations",
		"technologybroker" | "techbroker" => "Technology Broker",
		"exploration" | "universalcartographics" => "Universal Cartographics",
		"vistagenomics" => "Vista Genomics",
		_ => value,
	}
}

fn symbol(value: &str) -> String {
	value
		.trim()
		.trim_start_matches('$')
		.trim_end_matches(';')
		.chars()
		.filter(|c| !c.is_ascii_whitespace() && !matches!(c, '-' | '_'))
		.map(|c| c.to_ascii_lowercase())
		.collect()
}

/// Size implied by a journal or dump station type. Settlements, megaships,
/// planetary outposts and construction depots stay unknown.
fn pad_from_type(kind: &str) -> Option<&'static str> {
	match symbol(kind).as_str() {
		"coriolis" | "coriolisstarport" | "orbis" | "orbisstarport" | "ocellus"
		| "ocellusstarport" | "bernal" | "asteroidbase" | "planetaryport" | "craterport"
		| "fleetcarrier" | "drakeclasscarrier" | "squadroncarrier" => Some("large"),
		"outpost" => Some("medium"),
		_ => None,
	}
}

pub(crate) fn refresh_inference(data: &mut Value, provenance: &mut Value) -> u64 {
	let inferred = if data.get("landingPads").is_some() {
		None
	} else {
		data["type"].as_str().and_then(pad_from_type)
	};
	let field = "padInferredFromType";
	if let Some(size) = inferred {
		if data[field] == size && provenance[field] == provenance["type"] {
			return 0;
		}
		data[field] = json!(size);
		provenance[field] = provenance["type"].clone();
		1
	} else {
		provenance
			.as_object_mut()
			.expect("provenance object")
			.remove(field);
		u64::from(
			data.as_object_mut()
				.expect("entity object")
				.remove(field)
				.is_some(),
		)
	}
}

pub(crate) fn retained_patches(
	record: &Value,
	stamps: &BTreeMap<String, Value>,
	backfill: bool,
) -> Result<Vec<Patch>> {
	let mut patches = Vec::new();
	for (scope, station) in chunks::stations(record)? {
		let key = id(&station["id"])?;
		for field in SPANSH_FIELDS {
			let Some(value) = capability(field, &station[field]) else {
				continue;
			};
			let stamp = stamps
				.get(&chunks::path(&scope, field))
				.context("missing station field stamp")?;
			let time = stamp[0].as_str().context("missing station field time")?;
			let source = stamp[1].as_str().context("missing station field source")?;
			let mut p = patch("station", key.clone(), time, json!({(field):value}));
			p.source = Some(if backfill {
				format!("{BACKFILL_PREFIX}{source}")
			} else {
				source.to_owned()
			});
			patches.push(p);
		}
	}
	Ok(patches)
}

pub(crate) fn normalize_services(data: &mut Value) -> u64 {
	if let Some(services) =
		capability("services", &data["services"]).filter(|v| *v != data["services"])
	{
		data["services"] = services;
		return 1;
	}
	0
}

/// Project retained station fields using their original observation clocks.
pub struct Stations;

impl backfill::Extractor for Stations {
	const NAME: &'static str = "stations";
	const REVISION: i32 = 1;

	async fn write(&self, db: &mut PgConnection, systems: &[backfill::System<'_>]) -> Result<()> {
		let mut patches = Vec::new();
		for system in systems {
			patches.extend(retained_patches(system.record, system.stamps, true)?);
		}
		let latest = crate::latest_observation_time(std::time::SystemTime::now().into());
		let source = format!("{BACKFILL_PREFIX}v{}", Self::REVISION);
		crate::apply(
			db,
			"live",
			&patches,
			&source,
			&latest,
			crate::ApplyMode::Backfill,
		)
		.await?;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{eddn_station_patch, merge, spansh_patches, timestamp};

	#[test]
	fn spansh_and_docked_capabilities_share_a_shape() -> Result<()> {
		let time = "2026-01-01T00:00:00Z";
		let spansh = json!({
			"id64":1,"name":"Synthetic","date":time,
			"bodies":[{"bodyId":1,"stations":[{
				"id":42,"type":"Outpost","updateTime":time,
				"landingPads":{"small":2,"medium":1,"large":0},
				"services":["Universal Cartographics","Material Trader","Future Service"],
				"distanceToArrival":0.0
			}]}],
		});
		let docked = json!({
			"MarketID":42,"StationType":"Outpost",
			"LandingPads":{"Small":2,"Medium":1,"Large":0},
			"StationServices":["materialtrader","exploration","Future Service","Material Trader"],
			"DistFromStarLS":0.0,
		});
		let docked_patches = eddn_station_patch(
			&docked,
			"Docked",
			"Synthetic",
			"1",
			&timestamp(&json!(time))?,
		)?
		.unwrap();
		assert_eq!(spansh_patches(&spansh)?[1].data, docked_patches.data);
		assert_eq!(docked_patches.data["landingPads"]["large"], 0);
		assert_eq!(
			docked_patches.data["services"],
			json!([
				"Future Service",
				"Material Trader",
				"Universal Cartographics"
			])
		);
		assert_eq!(docked_patches.data["distanceToArrival"], 0.0);
		let missing = eddn_station_patch(
			&json!({"MarketID":42,"StationServices":[]}),
			"Docked",
			"Synthetic",
			"1",
			time,
		)?
		.unwrap();
		assert!(missing.data.get("landingPads").is_none());
		assert!(missing.data.get("distanceToArrival").is_none());
		assert_eq!(missing.data["services"], json!([]));
		Ok(())
	}

	#[test]
	fn station_fields_keep_independent_clocks_and_inference_yields_to_observed_pads() {
		let early = "2026-01-01T00:00:00.000000000Z";
		let late = "2026-01-02T00:00:00.000000000Z";
		let small = json!({"landingPads":{"small":2,"medium":1,"large":0}});
		let large = json!({"landingPads":{"small":2,"medium":1,"large":4}});
		for (first, second) in [("eddn", "spansh"), ("spansh", "eddn")] {
			for reversed in [false, true] {
				let mut data = json!({"type":"Outpost"});
				let mut stamps = json!({"type":[early,"type",first]});
				refresh_inference(&mut data, &mut stamps);
				assert_eq!(data["padInferredFromType"], "medium");
				assert!(data.get("landingPads").is_none());
				let mut observations = [
					(&small, early, first),
					(&large, late, second),
					(&json!({"services":[],"distanceToArrival":0}), early, first),
				];
				if reversed {
					observations.reverse();
				}
				for (patch, time, source) in observations {
					merge(&mut data, &mut stamps, patch, time, source, source);
				}
				refresh_inference(&mut data, &mut stamps);
				assert!(data.get("padInferredFromType").is_none());
				assert_eq!(data["landingPads"]["large"], 4);
				assert_eq!(stamps["landingPads"][0], late);
				assert_eq!(stamps["services"][0], early);
				assert_eq!(stamps["distanceToArrival"][0], early);
			}
		}
	}

	#[test]
	fn journal_and_dump_type_spellings_imply_the_same_pad_size() {
		for kind in [
			"Coriolis",
			"Coriolis Starport",
			"Orbis Starport",
			"Bernal",
			"Ocellus Starport",
			"AsteroidBase",
			"Asteroid base",
			"CraterPort",
			"Planetary Port",
			"FleetCarrier",
			"Drake-Class Carrier",
		] {
			assert_eq!(pad_from_type(kind), Some("large"), "{kind}");
		}
		assert_eq!(pad_from_type("Outpost"), Some("medium"));
		for kind in [
			"CraterOutpost",
			"Planetary Outpost",
			"OnFootSettlement",
			"Settlement",
			"MegaShip",
			"",
		] {
			assert_eq!(pad_from_type(kind), None, "{kind}");
		}
	}

	#[test]
	fn journal_symbols_and_dump_names_share_service_spellings() {
		for (journal, dump) in [
			("facilitator", "Interstellar Factors Contact"),
			("exploration", "Universal Cartographics"),
			("techBroker", "Technology Broker"),
			("materialtrader", "Material Trader"),
			("voucherredemption", "Redemption Office"),
			("rearm", "Restock"),
			("commodities", "Market"),
		] {
			assert_eq!(service(journal), service(dump), "{journal}");
		}
		assert_eq!(service("Future Service"), "Future Service");
		assert_eq!(service("futureservice"), "futureservice");
	}

	#[test]
	fn equal_time_forward_fields_win_in_either_order() {
		let time = "2026-01-01T00:00:00.000000000Z";
		for reversed in [false, true] {
			let mut observations = [
				(
					json!({"distanceToArrival":999}),
					"backfill:stations:fixture",
				),
				(json!({"distanceToArrival":1}), "eddn"),
			];
			if reversed {
				observations.reverse();
			}
			let mut data = json!({});
			let mut stamps = json!({});
			for (patch, source) in observations {
				merge(&mut data, &mut stamps, &patch, time, source, source);
			}
			assert_eq!(data["distanceToArrival"], 1);
			assert_eq!(stamps["distanceToArrival"][2], "eddn");
		}
	}
}
