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

/// Collects what the journal says about the bodies of the current system, and finds
/// alerts.
///
/// It keeps one system at a time, and up to 128 bodies of it. An event that it reads
/// about another system forgets everything about the old one, except the material that
/// was asked for.
///
/// It can't be saved. After a restart, give it the events since the last arrival again. It
/// then has the same facts, but acknowledged alerts come again, which step 2 catches.
///
/// 1. Give it each event of the journal, in order, with [`observe`](Self::observe).
/// 2. If the [`Observation`] has alerts, check with [`Observation::required_times`] that
///    they are not old news. This matters when a program reads a journal from an earlier
///    day.
/// 3. Tell the commander, and then call [`acknowledge`](Self::acknowledge). Until then,
///    each new event about the body returns the same alerts again.
///
/// ```
/// use edd_exploration_scoring::{Category, ScoringState};
/// use serde_json::json;
///
/// let mut state = ScoringState::default();
/// let scan = json!({
///     "event": "Scan", "timestamp": "2026-01-01T00:00:00Z",
///     "SystemAddress": 42, "BodyID": 7, "BodyName": "Synthetic 1",
///     "PlanetClass": "Earthlike body", "TerraformState": "", "Landable": false,
/// });
/// let seen = state.observe(&scan).expect("a scan is about a body");
/// assert_eq!(seen.alerts[0].category, Category::Cartography);
/// assert_eq!(seen.required_times, [Some("2026-01-01T00:00:00Z".to_owned())]);
///
/// state.acknowledge(seen.body_id, &seen.alerts);
/// let again = state.observe(&scan).expect("a scan is about a body");
/// assert!(again.alerts.is_empty());
/// ```
#[derive(Debug, Default)]
pub struct ScoringState {
	system: Option<String>,
	bodies: BTreeMap<u64, Body>,
	material_target: Option<String>,
}

/// What is known about a body after an event, and what to tell the commander.
#[derive(Debug)]
pub struct Observation {
	/// The number of the body within its system.
	pub body_id: u64,
	/// The judgment of the body, with everything that is known about it by now.
	pub assessment: Assessment,
	/// What to tell the commander, the highest score first.
	///
	/// An alert that was [acknowledged](ScoringState::acknowledge) is missing here,
	/// unless its score has risen by 20 or more.
	pub alerts: Vec<Alert>,
	/// When the facts behind the alerts were seen, as the `timestamp` texts of their
	/// events.
	///
	/// Tell the commander only if every one of them is recent enough. The caller decides
	/// what that means. `None` means that a time is not known, which counts as not
	/// recent. The first is the time of the scan. A second one follows if there is an
	/// alert about life. The list is empty if there are no alerts.
	pub required_times: Vec<Option<String>>,
	/// Identifies what there is to tell about the body, including alerts that were
	/// acknowledged.
	///
	/// It is made from the system, the body and its alerts, so a new scan with the same
	/// facts does not change it. A body without alerts has a key too, but it is never among
	/// the [`ScoringState::eligible_keys`].
	///
	/// A program that queues an announcement can keep this key. The announcement is out
	/// of date once [`ScoringState::eligible_keys`] no longer has it.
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
	/// Sets the material that the commander is looking for, or `None` for no material.
	///
	/// [`assess_with_target`](crate::assess_with_target) says what a name may look like.
	/// If the material changes, all acknowledged alerts may be given again. A name that can't
	/// be used is no error: it replaces the old one, and then nothing is looked for.
	pub fn set_material_target(&mut self, target: Option<&str>) {
		let target = target.map(|target| target.trim().to_ascii_lowercase());
		if self.material_target != target {
			self.material_target = target;
			for body in self.bodies.values_mut() {
				body.announced.clear();
			}
		}
	}

	/// The keys of all bodies that there is something to tell about now.
	///
	/// They are the [`Observation::eligibility_key`]s of the bodies with at least one
	/// alert, acknowledged or not.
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
	/// Forgets the system with all of its bodies and acknowledged alerts.
	///
	/// The material that the commander is looking for stays.
	pub fn clear(&mut self) {
		self.system = None;
		self.bodies.clear();
	}

	/// Whether the number of biological signals of a body is known. True does not mean that
	/// there is life, because the number may be zero: [`evidence`](Self::evidence) has it.
	///
	/// `system` is the address of the system in decimal. The answer is false for another
	/// system than the current one.
	#[must_use]
	pub fn has_biology(&self, system: &str, body_id: u64) -> bool {
		self.system.as_deref() == Some(system)
			&& self
				.bodies
				.get(&body_id)
				.is_some_and(|b| b.evidence.biological_signals.is_some())
	}

	/// What is known about a body of the current system, or `None` if there is nothing.
	#[must_use]
	pub fn evidence(&self, body_id: u64) -> Option<&BodyEvidence> {
		self.bodies.get(&body_id).map(|b| &b.evidence)
	}

	/// Reads the next event of the journal.
	///
	/// `event` is the event as JSON. The result is `None` if there is nothing to say
	/// about a body: for an event of another kind, for an arrival in a system, for an
	/// event without the address of the system or the number of the body, and for a new
	/// body if there are already 128.
	///
	/// - `Scan` replaces the facts of an earlier scan of the body.
	/// - `FSSBodySignals` and `SAASignalsFound` give the number of signals and the
	///   genera.
	/// - `SAAScanComplete` shows that the commander has mapped the body.
	/// - `ScanOrganic` shows which species the commander is sampling.
	///
	/// This does not mark the alerts as told. Call [`acknowledge`](Self::acknowledge) for
	/// that.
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
		let eligibility_key = self.key(body_id, &assessment.alerts(self.evidence(body_id)?));
		Some(Observation {
			body_id,
			assessment,
			alerts,
			required_times,
			eligibility_key,
		})
	}

	/// Remembers that the commander was told these alerts about a body.
	///
	/// Call it after they were delivered. An alert with the same category and action is
	/// given again only if its score has risen by 20 or more. A body that is not known is
	/// ignored.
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
