//! Sparse estimates from retained Spansh bodies and public EDDN scans.
use crate::{Patch, backfill, chunks, id};
use anyhow::{Context, Result, ensure};
use edda_exploration_scoring::body_value::{BodyValueInput, FORMULA_REVISION, estimate_body_value};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::BTreeMap;

const DEFAULT_FLOOR: u32 = 300_000;
const FLOOR_RADIX: i32 = 16_777_216;
const SPANSH_BACKFILL: i16 = 1;
const SPANSH: i16 = 2;
const EDDN: i16 = 3;
pub(crate) const SCAN_FIELD: &str = "valueScan";

fn revision(formula: i32, floor: u32) -> i32 {
	formula * FLOOR_RADIX + i32::try_from(floor).expect("validated floor")
}

/// Project estimated body values from retained chunks.
pub struct BodyValues {
	floor: u32,
}

impl BodyValues {
	/// Load the shared writer/backfill floor from `EDDA_BODY_VALUE_FLOOR`.
	///
	/// # Errors
	/// Returns an error if the floor is out of range or malformed.
	pub fn configured() -> Result<Self> {
		let floor = match std::env::var("EDDA_BODY_VALUE_FLOOR") {
			Ok(value) => value.parse().context("invalid EDDA_BODY_VALUE_FLOOR")?,
			Err(std::env::VarError::NotPresent) => DEFAULT_FLOOR,
			Err(error) => return Err(error.into()),
		};
		ensure!(
			i32::try_from(floor).is_ok_and(|floor| (0..FLOOR_RADIX).contains(&floor)),
			"EDDA_BODY_VALUE_FLOOR must be in 0..{FLOOR_RADIX}"
		);
		Ok(Self { floor })
	}
}

#[derive(Clone, Serialize)]
pub(crate) struct Observation {
	system_address: String,
	body_id: String,
	observed_at: String,
	source: i16,
	#[serde(flatten)]
	facts: Option<Facts>,
}

#[derive(Clone, Serialize)]
struct Facts {
	x: f64,
	y: f64,
	z: f64,
	earth_masses: f64,
	distance_to_arrival_ls: Option<f64>,
	est_value_unmapped: i64,
	est_value_mapped: i64,
	sub_type: String,
	terraform_state: Option<String>,
}

fn facts(body: &Value, position: &Value, floor: u32) -> Option<Facts> {
	let estimate = estimate_body_value(BodyValueInput::from_spansh(body)?)?;
	let mapped = estimate.mapped_credits?;
	if mapped <= u64::from(floor) {
		return None;
	}
	Some(Facts {
		x: position[0].as_f64()?,
		y: position[1].as_f64()?,
		z: position[2].as_f64()?,
		earth_masses: body["earthMasses"].as_f64()?,
		distance_to_arrival_ls: body["distanceToArrivalLs"]
			.as_f64()
			.or_else(|| body["distanceToArrival"].as_f64()),
		est_value_unmapped: i64::try_from(estimate.scan_credits).ok()?,
		est_value_mapped: i64::try_from(mapped).ok()?,
		sub_type: body["subType"].as_str()?.into(),
		terraform_state: body["terraformingState"].as_str().map(str::to_owned),
	})
}

impl Observation {
	fn retained(
		address: &str,
		body_id: String,
		body: &Value,
		position: &Value,
		stamps: &BTreeMap<String, Value>,
		source: i16,
		floor: u32,
	) -> Self {
		let prefix = chunks::path("/bodies", &format!("body:{body_id}"));
		let observed_at = [
			"type",
			"subType",
			"terraformingState",
			"earthMasses",
			"distanceToArrival",
			"distanceToArrivalLs",
		]
		.into_iter()
		.filter_map(|field| stamps.get(&chunks::path(&prefix, field))?[0].as_str())
		.max()
		.unwrap_or(crate::UNKNOWN_SPANSH_TIME);
		Self {
			system_address: address.into(),
			body_id,
			observed_at: observed_at.into(),
			source,
			facts: facts(body, position, floor),
		}
	}

	fn scan(address: &str, body_id: String, scan: &Value, floor: u32) -> Result<Self> {
		Ok(Self {
			system_address: address.into(),
			body_id,
			observed_at: scan["at"]
				.as_str()
				.context("missing Scan observation time")?
				.into(),
			source: EDDN,
			facts: facts(&scan["body"], &scan["position"], floor),
		})
	}

	fn clock(&self) -> (&str, i16) {
		(&self.observed_at, self.source)
	}
}

#[derive(Clone, Default)]
pub(crate) struct Retained {
	observations: Vec<Observation>,
	missing_mass: u64,
}

impl Retained {
	pub(crate) fn add(
		&mut self,
		record: &Value,
		stamps: &BTreeMap<String, Value>,
		forward: bool,
		config: &BodyValues,
	) -> Result<()> {
		let Some(bodies) = record["bodies"]
			.as_array()
			.filter(|bodies| !bodies.is_empty())
		else {
			return Ok(());
		};
		let address = id(&record["id64"])?;
		let position = crate::coords(&record["coords"])?;
		let source = if forward { SPANSH } else { SPANSH_BACKFILL };
		for body in bodies {
			let Ok(body_id) = id(&body["bodyId"]) else {
				continue;
			};
			self.missing_mass +=
				u64::from(body["type"] == "Planet" && body["earthMasses"].is_null());
			self.observations.push(Observation::retained(
				&address,
				body_id,
				body,
				&position,
				stamps,
				source,
				config.floor,
			));
		}
		Ok(())
	}

	pub(crate) async fn write(mut self, db: &mut PgConnection, config: &BodyValues) -> Result<u64> {
		if self.observations.is_empty() {
			return Ok(self.missing_mass);
		}
		let all_keys: Vec<_> = self
			.observations
			.iter()
			.map(|obs| format!("{}:{}", obs.system_address, obs.body_id))
			.collect();
		let scans: BTreeMap<String, Value> = sqlx::query_as(
			"SELECT requested.key, scan.snapshot FROM unnest($1::text[]) requested(key)
			 CROSS JOIN LATERAL (
				SELECT data->'valueScan' AS snapshot FROM edda_galaxy.entity
				WHERE world='live' AND kind='body' AND key=requested.key AND data ? 'valueScan'
				OFFSET 0
			 ) scan",
		)
		.bind(&all_keys)
		.fetch_all(&mut *db)
		.await?
		.into_iter()
		.collect();
		for (observation, key) in self.observations.iter_mut().zip(all_keys) {
			if let Some(scan) = scans.get(&key) {
				let eddn = Observation::scan(
					&observation.system_address,
					observation.body_id.clone(),
					scan,
					config.floor,
				)?;
				if eddn.clock() > observation.clock() {
					*observation = eddn;
				}
			}
		}
		write(db, self.observations).await?;
		Ok(self.missing_mass)
	}
}

/// Store one atomic Scan observation in the existing entity evidence. Keeping
/// low-valued Scan facts here prevents an older retained estimate from
/// resurrecting a deleted row without adding a tombstone for every body.
pub(crate) fn scan_snapshot(message: &Value, position: &Value, at: &str) -> Option<Value> {
	if !message["PlanetClass"].is_string() && !message["StarType"].is_string() {
		return None;
	}
	Some(json!({
		"at":at,
		"position":position,
		"body":{
			"type":if message["StarType"].is_string() { "Star" } else { "Planet" },
			"subType":message["PlanetClass"],
			"earthMasses":message["MassEM"],
			"terraformingState":message["TerraformState"],
			"distanceToArrivalLs":message["DistanceFromArrivalLS"],
		}
	}))
}

pub(crate) async fn project_eddn(
	db: &mut PgConnection,
	patches: &[Patch],
	latest: &str,
) -> Result<()> {
	let [system, body, ..] = patches else {
		return Ok(());
	};
	if body.kind != "body"
		|| body.data[SCAN_FIELD].is_null()
		|| crate::beyond_tolerance(&body.time, latest)
	{
		return Ok(());
	}
	// Lock the entity even on a duplicate receipt. Baseline writes take the
	// exclusive baseline lock before touching entities, so membership and the
	// competing Scan stay stable until the sparse write commits.
	let scan: Option<Value> = sqlx::query_scalar(
		"SELECT data->'valueScan' FROM edda_galaxy.entity
		 WHERE world='live' AND kind='body' AND key=$1 FOR UPDATE",
	)
	.bind(&body.key)
	.fetch_one(&mut *db)
	.await?;
	let Some(scan) = scan else {
		return Ok(());
	};
	let config = BodyValues::configured()?;
	let body_id = id(&body.data["bodyId"])?;
	let mut observation = Observation::scan(&system.key, body_id.clone(), &scan, config.floor)?;
	let current: Option<bool> = sqlx::query_scalar(
		"SELECT observed_at <= $3::text::timestamptz FROM edda_galaxy.body_value
		 WHERE system_address=$1 AND body_id=$2::text::numeric",
	)
	.bind(&system.key)
	.bind(&body_id)
	.bind(&observation.observed_at)
	.fetch_optional(&mut *db)
	.await?;
	if current == Some(false) || (current.is_none() && observation.facts.is_none()) {
		return Ok(());
	}
	// An existing sparse row already records the winner. When no row
	// exists, a high Scan still has to beat any retained low observation.
	if current.is_none()
		&& let Some(record) = chunks::record(db, &system.key).await?
		&& let Some(retained) = record.system["bodies"]
			.as_array()
			.into_iter()
			.flatten()
			.find(|item| id(&item["bodyId"]).is_ok_and(|value| value == body_id))
	{
		let retained = Observation::retained(
			&system.key,
			body_id,
			retained,
			&crate::coords(&record.system["coords"])?,
			&record.stamps,
			SPANSH,
			config.floor,
		);
		if retained.clock() > observation.clock() {
			observation = retained;
		}
	}
	write(db, vec![observation]).await
}

async fn write(db: &mut PgConnection, observations: Vec<Observation>) -> Result<()> {
	if !observations.is_empty() {
		sqlx::query(include_str!("body_values.sql"))
			.bind(serde_json::to_value(observations)?)
			.execute(db)
			.await?;
	}
	Ok(())
}

impl backfill::Extractor for BodyValues {
	const NAME: &'static str = "body-values";
	const REVISION: i32 = FORMULA_REVISION * FLOOR_RADIX + DEFAULT_FLOOR.cast_signed();
	const CONFIGURABLE_REVISION: bool = true;
	const STABLE_MEMBERSHIP: bool = true;

	fn revision(&self) -> i32 {
		revision(FORMULA_REVISION, self.floor)
	}

	async fn write(&self, db: &mut PgConnection, systems: &[backfill::System<'_>]) -> Result<()> {
		self.write_with_missing_mass_count(db, systems).await?;
		Ok(())
	}

	async fn write_with_missing_mass_count(
		&self,
		db: &mut PgConnection,
		systems: &[backfill::System<'_>],
	) -> Result<u64> {
		let mut collected = Retained::default();
		for system in systems {
			collected.add(system.record, system.stamps, false, self)?;
		}
		collected.write(db, self).await
	}
}

#[cfg(test)]
mod tests;
