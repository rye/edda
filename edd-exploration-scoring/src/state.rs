use crate::{Action, Alert, Assessment, BodyEvidence, Category, assess_with_target};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
struct Body {
	evidence: BodyEvidence,
	scan_time: Option<String>,
	biology_time: Option<String>,
	species_time: Option<String>,
	announced: Vec<(Category, u8, Action)>,
}

/// Bounded, current-system evidence join. Callers own freshness and delivery.
#[derive(Debug, Default)]
pub struct ScoringState {
	system: Option<String>,
	bodies: BTreeMap<u64, Body>,
	material_target: Option<String>,
}

#[derive(Debug)]
pub struct Observation {
	pub body_id: u64,
	pub assessment: Assessment,
	pub alerts: Vec<Alert>,
	/// Every component must be fresh before speaking the associated alerts.
	pub required_times: Vec<Option<String>>,
	pub eligibility_key: String,
}

fn update_scan(e: &mut BodyEvidence, event: &Value) {
	macro_rules! update {
		($field:ident, $key:literal, $value:expr) => {
			e.$field = $value;
		};
	}
	update!(planet_class, "PlanetClass", label(event, "PlanetClass"));
	update!(star_type, "StarType", label(event, "StarType"));
	update!(
		terraform_state,
		"TerraformState",
		label(event, "TerraformState")
	);
	update!(landable, "Landable", event["Landable"].as_bool());
	update!(was_mapped, "WasMapped", event["WasMapped"].as_bool());
	update!(
		was_discovered,
		"WasDiscovered",
		event["WasDiscovered"].as_bool()
	);
	update!(
		was_footfalled,
		"WasFootfalled",
		event["WasFootfalled"].as_bool()
	);
	update!(mass_earth, "MassEM", number(event, "MassEM"));
	update!(
		atmosphere_type,
		"AtmosphereType",
		label(event, "AtmosphereType")
	);
	update!(
		temperature_k,
		"SurfaceTemperature",
		number(event, "SurfaceTemperature")
	);
	update!(
		gravity_ms2,
		"SurfaceGravity",
		number(event, "SurfaceGravity")
	);
	update!(materials, "Materials", percentages(event, "Materials"));
	if let Some(composition) = event.get("Composition") {
		e.composition = ["Ice", "Rock", "Metal"]
			.into_iter()
			.map(|key| {
				Some((
					key.to_owned(),
					number(composition, key).filter(|n| *n <= 1.0)?,
				))
			})
			.collect();
	} else {
		e.composition = None;
	}
}

fn update_body(body: &mut Body, kind: &str, event: &Value) {
	let e = &mut body.evidence;
	let time = label(event, "timestamp");
	if let Some(name) = label(event, "BodyName") {
		e.name = Some(name);
	}
	match kind {
		"Scan" => {
			update_scan(e, event);
			body.scan_time = time;
		}
		"FSSBodySignals" | "SAASignalsFound" => {
			if let Some(rows) = event
				.get("Signals")
				.and_then(Value::as_array)
				.filter(|rows| rows.len() <= 128)
			{
				for (token, target) in [
					("$SAA_SignalType_Biological;", &mut e.biological_signals),
					("$PlanetaryMiningLocation_Name;", &mut e.mining_locations),
				] {
					let matches: Vec<_> = rows
						.iter()
						.filter(|row| row["Type"].as_str() == Some(token))
						.collect();
					if !matches.is_empty() {
						if token == "$SAA_SignalType_Biological;" {
							body.biology_time = time.clone();
						}
						*target = if matches.len() == 1 {
							matches[0]["Count"].as_u64()
						} else {
							None
						};
					}
				}
			}
			if let Some(rows) = event
				.get("Genuses")
				.and_then(Value::as_array)
				.filter(|rows| rows.len() <= 128)
			{
				e.genera = rows.iter().filter_map(|row| label(row, "Genus")).collect();
				e.genera.sort();
				e.genera.dedup();
			}
		}
		"SAAScanComplete" => e.mapped_by_commander = true,
		"ScanOrganic" => {
			if let Some(species) = label(event, "Species")
				&& (e.species.len() < 128 || e.species.contains_key(&species))
			{
				let complete = e.species.entry(species).or_default();
				*complete |= event["ScanType"].as_str() == Some("Analyse");
				body.species_time = time;
			}
		}
		_ => (),
	}
}

fn label(event: &Value, key: &str) -> Option<String> {
	event
		.get(key)?
		.as_str()
		.filter(|s| s.len() <= 256)
		.map(str::to_owned)
}
fn number(event: &Value, key: &str) -> Option<f64> {
	event
		.get(key)?
		.as_f64()
		.filter(|n| n.is_finite() && *n >= 0.0)
}
fn percentages(event: &Value, key: &str) -> Option<BTreeMap<String, f64>> {
	let rows = event.get(key)?.as_array()?;
	if rows.len() > 128 {
		return None;
	}
	let mut values = BTreeMap::new();
	for row in rows {
		let name = label(row, "Name")?.to_ascii_lowercase();
		let value = number(row, "Percent").filter(|v| *v <= 100.0)?;
		if values.insert(name, value).is_some() {
			return None;
		}
	}
	Some(values)
}

impl ScoringState {
	pub fn set_material_target(&mut self, target: Option<&str>) {
		let target = target.map(|target| target.trim().to_ascii_lowercase());
		if self.material_target != target {
			self.material_target = target;
			for body in self.bodies.values_mut() {
				body.announced.clear();
			}
		}
	}

	#[must_use]
	pub fn eligible_keys(&self) -> Vec<String> {
		self.bodies
			.iter()
			.filter_map(|(&id, body)| {
				let alerts = assess_with_target(&body.evidence, self.material_target.as_deref())
					.alerts(&body.evidence);
				(!alerts.is_empty()).then(|| self.key(id, &alerts))
			})
			.collect()
	}

	fn key(&self, id: u64, alerts: &[Alert]) -> String {
		format!(
			"score:{}:{id}:{:?}",
			self.system.as_deref().unwrap_or("unknown"),
			alerts
				.iter()
				.map(|alert| (alert.category, alert.score, alert.action, &alert.text))
				.collect::<Vec<_>>()
		)
	}
	pub fn clear(&mut self) {
		self.system = None;
		self.bodies.clear();
	}

	#[must_use]
	pub fn has_biology(&self, system: &str, body_id: u64) -> bool {
		self.system.as_deref() == Some(system)
			&& self
				.bodies
				.get(&body_id)
				.is_some_and(|b| b.evidence.biological_signals.is_some())
	}

	#[must_use]
	pub fn evidence(&self, body_id: u64) -> Option<&BodyEvidence> {
		self.bodies.get(&body_id).map(|b| &b.evidence)
	}

	/// Observing does not acknowledge alerts. Only acknowledge after delivery.
	///
	/// # Panics
	///
	/// Panics if the body evidence inserted for the observation is missing before assessment.
	pub fn observe(&mut self, event: &Value) -> Option<Observation> {
		let kind = event.get("event")?.as_str()?;
		if !matches!(
			kind,
			"Location"
				| "FSDJump"
				| "CarrierJump"
				| "Scan"
				| "FSSBodySignals"
				| "SAASignalsFound"
				| "SAAScanComplete"
				| "ScanOrganic"
		) {
			return None;
		}
		let system = event.get("SystemAddress").and_then(|v| {
			v.as_u64()
				.map(|n| n.to_string())
				.or_else(|| v.as_str()?.parse::<u64>().ok().map(|n| n.to_string()))
		})?;
		if self.system.as_ref() != Some(&system) {
			self.clear();
			self.system = Some(system);
		}
		if matches!(kind, "Location" | "FSDJump" | "CarrierJump") {
			return None;
		}
		let body_id = event
			.get("BodyID")
			.or_else(|| event.get("Body"))?
			.as_u64()?;
		if !self.bodies.contains_key(&body_id) && self.bodies.len() >= 128 {
			return None;
		}
		let body = self.bodies.entry(body_id).or_default();
		update_body(body, kind, event);
		let e = &body.evidence;
		let assessment = assess_with_target(e, self.material_target.as_deref());
		let alerts: Vec<_> = assessment
			.alerts(e)
			.into_iter()
			.filter(|alert| {
				!body.announced.iter().any(|(category, score, action)| {
					*category == alert.category
						&& *action == alert.action
						&& alert.score < score.saturating_add(20)
				})
			})
			.collect();
		let mut required_times = Vec::new();
		if !alerts.is_empty() {
			required_times.push(body.scan_time.clone());
		}
		if alerts
			.iter()
			.any(|alert| alert.category == Category::Biology)
		{
			required_times.push(if assessment.biology.known_species_base_credits.is_some() {
				body.species_time.clone()
			} else {
				body.biology_time.clone()
			});
		}
		let eligibility_key =
			self.key(body_id, &assessment.alerts(self.evidence(body_id).unwrap()));
		Some(Observation {
			body_id,
			assessment,
			alerts,
			required_times,
			eligibility_key,
		})
	}

	pub fn acknowledge(&mut self, body_id: u64, alerts: &[Alert]) {
		if let Some(body) = self.bodies.get_mut(&body_id) {
			for alert in alerts {
				body.announced.retain(|(category, _, action)| {
					*category != alert.category || *action != alert.action
				});
				body.announced
					.push((alert.category, alert.score, alert.action));
			}
		}
	}
}
