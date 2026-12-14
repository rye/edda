//! Compact Live body and ring signal snapshots.
use crate::{Patch, backfill, chunks, coords, id};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use std::collections::BTreeMap;

const SPANSH_BACKFILL: i16 = 1;
const SPANSH: i16 = 2;
const EDDN: i16 = 3;

#[derive(Clone, Serialize)]
struct Snapshot {
	at: String,
	source: i16,
	value: Value,
}

impl Snapshot {
	fn new(at: &str, source: i16, value: Value) -> Self {
		Self {
			at: at.into(),
			source,
			value,
		}
	}
}

#[derive(Clone, Serialize)]
pub(crate) struct Observation {
	system_address: String,
	body_id: String,
	ring_name: Option<String>,
	position: Value,
	facts: Value,
	counts: Option<Snapshot>,
	genuses: Option<Snapshot>,
}

pub(crate) fn genus_list(values: &[Value]) -> Value {
	let mut symbols: Vec<_> = values
		.iter()
		.filter_map(|entry| entry.as_str().or_else(|| entry["Genus"].as_str()))
		.filter(|symbol| !symbol.is_empty())
		.collect();
	symbols.sort_unstable();
	symbols.dedup();
	json!(symbols)
}

pub(crate) fn has_biology(counts: &Value) -> bool {
	counts.as_object().is_some_and(|counts| {
		counts.iter().any(|(kind, count)| {
			matches!(
				kind.as_str(),
				"Biological" | "biological" | "$SAA_SignalType_Biological;"
			) && count.as_u64().is_some_and(|value| value > 0)
		})
	})
}

fn count_map<'a>(entries: impl Iterator<Item = (&'a str, u64)>, ring: bool) -> Value {
	let counts: Map<String, Value> = entries
		.filter_map(|(name, count)| {
			if count == 0 || name.is_empty() || (ring && name.starts_with("$SAA_")) {
				return None;
			}
			Some((signal_key(name), json!(count)))
		})
		.collect();
	Value::Object(counts)
}

/// Reduce journal symbols to plain lowercase keys, so `$SAA_SignalType_Biological;`
/// becomes `biological` and `$PlanetaryMiningLocation_Name;` becomes
/// `planetarymininglocation`. Ring commodity names such as `tritium` keep their name.
fn signal_key(name: &str) -> String {
	let symbol = name
		.strip_prefix('$')
		.and_then(|name| name.strip_suffix(';'))
		.unwrap_or(name);
	let symbol = symbol.strip_suffix("_Name").unwrap_or(symbol);
	symbol
		.strip_prefix("SAA_SignalType_")
		.unwrap_or(symbol)
		.to_ascii_lowercase()
}

fn set_genuses(counts: Option<&Snapshot>, candidate: Option<Snapshot>) -> Option<Snapshot> {
	if let Some(counts) = counts
		&& counts.value["biological"].is_null()
		&& candidate
			.as_ref()
			.is_none_or(|genera| genera.at <= counts.at)
	{
		return Some(Snapshot::new(&counts.at, counts.source, json!([])));
	}
	candidate
}

/// Lowercase both sources' wording: the dump's `Thin Ammonia` and the journal's
/// `thin ammonia atmosphere` both become `thin ammonia`.
fn atmosphere(body: &Value, eddn: bool) -> Option<String> {
	let text = if eddn {
		let text = body["atmosphere"].as_str()?;
		text.strip_suffix(" atmosphere").unwrap_or(text)
	} else {
		body["atmosphereType"].as_str()?
	};
	let text = text.trim().to_lowercase();
	(!text.is_empty() && text != "no atmosphere").then_some(text)
}

fn facts(body: &Value, eddn: bool) -> Value {
	let gravity = body["gravity"].as_f64().or_else(|| {
		eddn.then(|| {
			body["surfaceGravity"]
				.as_f64()
				.map(|gravity| gravity / 9.80665)
		})
		.flatten()
	});
	let Value::Object(mut facts) = json!({
		"body_type":body["type"].as_str().or_else(|| {
			if body["subType"].is_string() { Some("Planet") }
			else if body["starType"].is_string() { Some("Star") }
			else { None }
		}),
		"surface_temperature_k":body["surfaceTemperature"].as_f64(),
		"landable":body["isLandable"].as_bool(),
		"gravity_g":gravity,
		"atmosphere_type":atmosphere(body, eddn),
		"sub_type":body["subType"].as_str(),
		"distance_to_arrival_ls":body["distanceToArrivalLs"].as_f64().or_else(|| body["distanceToArrival"].as_f64()),
		"reserve_level":body["reserveLevel"].as_str()
	}) else {
		unreachable!()
	};
	facts.retain(|_, value| !value.is_null());
	Value::Object(facts)
}

pub(crate) fn retained(
	record: &Value,
	stamps: &BTreeMap<String, Value>,
	forward: bool,
	observations: &mut Vec<Observation>,
) -> Result<()> {
	let mut bodies = record["bodies"]
		.as_array()
		.into_iter()
		.flatten()
		.filter(|body| !body["signals"].is_null() || !body["rings"].is_null())
		.peekable();
	if bodies.peek().is_none() {
		return Ok(());
	}
	let position = coords(&record["coords"])?;
	let system_address = record["id64"]
		.as_u64()
		.context("invalid retained system address")?;
	let address = system_address.to_string();
	let latest = crate::latest_observation_time(std::time::SystemTime::now().into());
	let source = if forward { SPANSH } else { SPANSH_BACKFILL };
	for body in bodies {
		let Ok(body_id) = id(&body["bodyId"]) else {
			continue;
		};
		let prefix = chunks::path("/bodies", &format!("body:{body_id}"));
		let signal_path = chunks::path(&prefix, "signals");
		let clock = |path: &str| stamps.get(path).and_then(|stamp| stamp[0].as_str());
		let signals = &body["signals"];
		let counts = signals["signals"].as_object().map(|counts| {
			let time = clock(&chunks::path(&signal_path, "signals"))
				.or_else(|| clock(&chunks::path(&signal_path, "updateTime")))
				.unwrap_or(crate::UNKNOWN_SPANSH_TIME);
			Snapshot::new(
				time,
				source,
				count_map(
					counts
						.iter()
						.filter_map(|(kind, count)| Some((kind.as_str(), count.as_u64()?))),
					false,
				),
			)
		});
		let genuses = signals["genuses"]
			.as_array()
			.filter(|genera| !genera.is_empty())
			.and_then(|genera| {
				Some(Snapshot::new(
					clock(&chunks::path(&signal_path, "genuses"))?,
					source,
					genus_list(genera),
				))
			});
		let genuses = set_genuses(counts.as_ref(), genuses);
		if counts.is_some() || genuses.is_some() {
			observations.push(Observation {
				system_address: address.clone(),
				body_id,
				ring_name: None,
				position: position.clone(),
				facts: facts(body, false),
				counts,
				genuses,
			});
		}
		retained_rings(
			body,
			system_address,
			&position,
			clock(&chunks::path(&prefix, "rings")),
			&latest,
			source,
			observations,
		);
	}
	Ok(())
}

fn retained_rings(
	body: &Value,
	system_address: u64,
	position: &Value,
	rings_time: Option<&str>,
	latest: &str,
	source: i16,
	observations: &mut Vec<Observation>,
) {
	for ring in body["rings"].as_array().into_iter().flatten() {
		let (Some(name), Some(counts), Some(ring_address)) = (
			ring["name"].as_str(),
			ring["signals"]["signals"].as_object(),
			ring["id64"].as_u64(),
		) else {
			continue;
		};
		// The bottom 55 bits identify the system, and the top nine are
		// the journal's system-local BodyID, including for rings.
		let system_mask = (1_u64 << 55) - 1;
		if system_address & system_mask != ring_address & system_mask {
			continue;
		}
		let time = crate::timestamp(&ring["signals"]["updateTime"]).ok();
		let Some(time) = time.as_deref().or(rings_time) else {
			continue;
		};
		if crate::beyond_tolerance(time, latest) {
			continue;
		}
		observations.push(Observation {
			system_address: system_address.to_string(),
			body_id: (ring_address >> 55).to_string(),
			ring_name: Some(name.into()),
			position: position.clone(),
			facts: facts(ring, false),
			counts: Some(Snapshot::new(
				time,
				source,
				count_map(
					counts
						.iter()
						.filter_map(|(kind, count)| Some((kind.as_str(), count.as_u64()?))),
					true,
				),
			)),
			genuses: None,
		});
	}
}

fn eddn_observation(body: &Patch, system: &Patch, merged: &Value) -> Result<Option<Observation>> {
	let name = body.data["name"]
		.as_str()
		.or_else(|| merged["name"].as_str());
	let ring_name = name
		.filter(|name| name.ends_with(" Ring"))
		.map(str::to_owned);
	let counts = body.data["signals"].as_array().map(|entries| {
		Snapshot::new(
			&body.time,
			EDDN,
			count_map(
				entries
					.iter()
					.filter_map(|entry| Some((entry["Type"].as_str()?, entry["Count"].as_u64()?))),
				ring_name.is_some(),
			),
		)
	});
	let genuses = if ring_name.is_some() {
		None
	} else {
		let genera = body.data["genuses"]
			.as_array()
			.filter(|values| !values.is_empty())
			.map(|values| Snapshot::new(&body.time, EDDN, genus_list(values)));
		set_genuses(counts.as_ref(), genera)
	};
	Ok(if counts.is_some() || genuses.is_some() {
		Some(Observation {
			system_address: system.key.clone(),
			body_id: id(&body.data["bodyId"])?,
			ring_name,
			position: system.data["coords"].clone(),
			facts: facts(merged, true),
			counts,
			genuses,
		})
	} else {
		None
	})
}

pub(crate) async fn project_eddn(
	db: &mut PgConnection,
	patches: &[Patch],
	latest: &str,
) -> Result<()> {
	let [system, body, ..] = patches else {
		return Ok(());
	};
	if body.kind != "body" || crate::beyond_tolerance(&body.time, latest) {
		return Ok(());
	}
	let observed = body.data.get("signals").is_some() || body.data.get("genuses").is_some();
	let body_id = id(&body.data["bodyId"])?;
	// Most scanned bodies have no signal row, and a scan creates none.
	if !observed
		&& !sqlx::query_scalar::<_, bool>(
			"SELECT EXISTS (SELECT 1 FROM edda_galaxy.body_signal
			WHERE system_address=$1 AND body_id=$2::numeric)",
		)
		.bind(&system.key)
		.bind(&body_id)
		.fetch_one(&mut *db)
		.await?
	{
		return Ok(());
	}
	let merged: Value = sqlx::query_scalar(
		"SELECT data FROM edda_galaxy.entity WHERE world='live' AND kind='body' AND key=$1",
	)
	.bind(&body.key)
	.fetch_optional(&mut *db)
	.await?
	.unwrap_or_else(|| body.data.clone());
	if !observed {
		return refresh_facts(db, &system.key, &body_id, &facts(&merged, true)).await;
	}
	write(
		db,
		eddn_observation(body, system, &merged)?
			.into_iter()
			.collect(),
	)
	.await
}

/// Fill or correct the facts of an existing row from a scan that arrived after
/// its signals. Counts, genera and their clocks are left unchanged.
async fn refresh_facts(
	db: &mut PgConnection,
	system_address: &str,
	body_id: &str,
	facts: &Value,
) -> Result<()> {
	sqlx::query(
		"UPDATE edda_galaxy.body_signal AS b SET
			body_type=coalesce(f.body_type,b.body_type),
			sub_type=coalesce(f.sub_type,b.sub_type),
			landable=coalesce(f.landable,b.landable),
			gravity_g=coalesce(f.gravity_g,b.gravity_g),
			atmosphere_type=coalesce(f.atmosphere_type,b.atmosphere_type),
			surface_temperature_k=coalesce(f.surface_temperature_k,b.surface_temperature_k),
			distance_to_arrival_ls=coalesce(f.distance_to_arrival_ls,b.distance_to_arrival_ls),
			reserve_level=coalesce(f.reserve_level,b.reserve_level)
		FROM jsonb_to_record($3) AS f(
			body_type text, sub_type text, landable boolean, gravity_g float8,
			atmosphere_type text, surface_temperature_k float8,
			distance_to_arrival_ls float8, reserve_level text
		)
		WHERE b.system_address=$1 AND b.body_id=$2::numeric
			AND (coalesce(f.body_type,b.body_type), coalesce(f.sub_type,b.sub_type),
				coalesce(f.landable,b.landable), coalesce(f.gravity_g,b.gravity_g),
				coalesce(f.atmosphere_type,b.atmosphere_type),
				coalesce(f.surface_temperature_k,b.surface_temperature_k),
				coalesce(f.distance_to_arrival_ls,b.distance_to_arrival_ls),
				coalesce(f.reserve_level,b.reserve_level))
			IS DISTINCT FROM (b.body_type, b.sub_type, b.landable, b.gravity_g,
				b.atmosphere_type, b.surface_temperature_k, b.distance_to_arrival_ls,
				b.reserve_level)",
	)
	.bind(system_address)
	.bind(body_id)
	.bind(facts)
	.execute(db)
	.await?;
	Ok(())
}

pub(crate) async fn write(db: &mut PgConnection, observations: Vec<Observation>) -> Result<()> {
	if observations.is_empty() {
		return Ok(());
	}
	sqlx::query(include_str!("signals.sql"))
		.bind(serde_json::to_value(observations)?)
		.execute(db)
		.await?;
	Ok(())
}

/// Project sparse body and ring signals from retained Spansh chunks.
pub struct BodySignals;

impl backfill::Extractor for BodySignals {
	const NAME: &'static str = "body-signals";
	const REVISION: i32 = 2;

	async fn write(&self, db: &mut PgConnection, systems: &[backfill::System<'_>]) -> Result<()> {
		let mut observations = Vec::new();
		for system in systems {
			retained(system.record, system.stamps, false, &mut observations)?;
		}
		write(db, observations).await
	}
}

#[cfg(test)]
mod tests;
