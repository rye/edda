//! Private journal-derived exploration facts and deterministic suggestions.
//! No transport, database, public-catalog writes, or notification side effects.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const RULE_VERSION: u32 = 1;

/// A visit's private evidence. A walk or a positive report survives later
/// negative scans. Mapping and touchdown alone do not establish a walk.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct FootfallReport {
	pub visit: u64,
	pub system_name: Option<String>,
	pub uninhabited: bool,
	pub excluded: Vec<u64>,
	pub candidates: Vec<FootfallCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FootfallCandidate {
	pub body_id: u64,
	pub name: String,
	pub sequence: u64,
	pub observed_at: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ExplorationState {
	systems: BTreeMap<String, SystemFacts>,
	// Speech evidence is visit-local. Released parsers must reproduce their
	// original checkpoint bytes, including after a walk or contradictory scan.
	#[serde(skip)]
	visit: Visit,
}

#[derive(Debug, Default, Clone)]
struct Visit {
	address: String,
	uninhabited: bool,
	excluded: std::collections::BTreeSet<u64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct SystemFacts {
	population: Option<u64>,
	bodies: BTreeMap<u64, BodyFacts>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct BodyFacts {
	name: Option<String>,
	landable: Option<bool>,
	was_mapped: Option<bool>,
	was_discovered: Option<bool>,
	was_footfalled: Option<bool>,
	#[serde(skip)]
	scan_sequence: Option<u64>,
	biological_signals: Option<u64>,
	mapped_by_commander: bool,
	observed_at: Option<String>,
	source_sequence: u64,
	landable_observed_at: Option<String>,
	biology_observed_at: Option<String>,
	footfall_observed_at: Option<String>,
	opportunity_evidence_key: Option<String>,
	evidence_change_sequence: u64,
	evidence_change_observed_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FootfallStatus {
	ReportedPresent,
	ReportedAbsent,
	UnreliablePopulatedSystem,
	UnknownPopulation,
	/// Also a status that a newer server adds.
	#[serde(other)]
	Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opportunity {
	pub id: String,
	/// Changes only when relevant facts change, not on repeated identical scans.
	pub evidence_key: String,
	pub rule_version: u32,
	pub system_address: String,
	pub body_id: u64,
	pub body_name: String,
	pub biological_signals: u64,
	pub was_mapped: Option<bool>,
	pub footfall_status: FootfallStatus,
	pub reason_codes: Vec<String>,
	/// Latest relevant evidence event; missing time cannot qualify for live speech.
	pub observed_at: Option<String>,
	pub source_sequence: u64,
	/// Advances only on a qualifying opportunity or meaningful fact change.
	pub evidence_change_sequence: u64,
	pub evidence_change_observed_at: Option<String>,
	pub landable_observed_at: Option<String>,
	pub biology_observed_at: Option<String>,
	pub footfall_observed_at: Option<String>,
	pub explanation: String,
	pub speech_text: String,
}

fn address(v: Option<&Value>) -> Option<String> {
	match v? {
		Value::Number(n) => n.as_u64().map(|v| v.to_string()),
		Value::String(s) => s.parse::<u64>().ok().map(|v| v.to_string()),
		_ => None,
	}
}

/// What a journal event about one body tells.
enum BodyEvent {
	Scan,
	Signals,
	/// The commander mapped the body.
	Mapped,
}

impl ExplorationState {
	#[must_use]
	pub fn footfalls(&self, address: &str, visit: u64, name: Option<String>) -> FootfallReport {
		let mut report = FootfallReport {
			visit,
			system_name: name,
			..Default::default()
		};
		let Some(system) = self.systems.get(address) else {
			return report;
		};
		if !self.visit.uninhabited
			|| self.visit.address != address
			|| system.bodies.len() > 1024
			|| self.visit.excluded.len() > 1024
		{
			return report;
		}
		report.uninhabited = true;
		report.excluded.extend(&self.visit.excluded);
		for (&body_id, body) in &system.bodies {
			if self.visit.excluded.contains(&body_id) {
				continue;
			}
			if body.was_footfalled == Some(true) || body.landable == Some(false) {
				report.excluded.push(body_id);
			} else if body.landable == Some(true)
				&& body.was_footfalled == Some(false)
				&& let Some(sequence) = body.scan_sequence.filter(|seq| *seq > visit)
				&& let Some(observed_at) = &body.footfall_observed_at
				&& let Some(name) = body
					.name
					.as_ref()
					.filter(|s| !s.is_empty() && s.len() <= 128)
			{
				report.candidates.push(FootfallCandidate {
					body_id,
					name: name.clone(),
					sequence,
					observed_at: observed_at.clone(),
				});
			}
		}
		report
	}

	/// Overflow refuses checkpoint activation while raw evidence stays retained.
	#[must_use]
	pub fn checkpoint_within_bounds(
		&self,
		max_systems: usize,
		max_bodies_per_system: usize,
	) -> bool {
		self.systems.len() <= max_systems
			&& self
				.systems
				.values()
				.all(|system| system.bodies.len() <= max_bodies_per_system)
	}
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(system_address) = address(event.get("SystemAddress")) else {
			return;
		};
		let kind = event.get("event").and_then(Value::as_str);
		if matches!(kind, Some("Location" | "FSDJump" | "CarrierJump")) {
			if self.visit.address != system_address {
				self.visit = Visit {
					address: system_address.clone(),
					..Visit::default()
				};
			}
			self.visit.uninhabited = event["Population"].as_u64() == Some(0);
		}
		if self.visit.address == system_address && self.visit.excluded.len() <= 1024 {
			let excluded = match kind {
				Some("ScanOrganic") => event["Body"].as_u64(),
				Some("Disembark") if event["OnPlanet"] == true && event["OnStation"] != true => {
					event["BodyID"].as_u64()
				}
				Some("Scan") if event["WasFootfalled"] == true => event["BodyID"].as_u64(),
				_ => None,
			};
			if let Some(id) = excluded {
				self.visit.excluded.insert(id);
			}
		}
		if !matches!(
			kind,
			Some(
				"Location"
					| "FSDJump"
					| "CarrierJump"
					| "Scan"
					| "FSSBodySignals"
					| "SAASignalsFound"
					| "SAAScanComplete"
			)
		) {
			return;
		}
		self.apply_facts(event, sequence);
		let current = self
			.opportunities_for(&system_address)
			.into_iter()
			.map(|o| (o.body_id, o.evidence_key))
			.collect::<BTreeMap<_, _>>();
		let Some(system) = self.systems.get_mut(&system_address) else {
			return;
		};
		for (&body_id, body) in &mut system.bodies {
			let evidence = current.get(&body_id).cloned();
			if body.opportunity_evidence_key != evidence {
				body.opportunity_evidence_key = evidence;
				body.evidence_change_sequence = sequence;
				body.evidence_change_observed_at = event
					.get("timestamp")
					.and_then(Value::as_str)
					.map(str::to_owned);
			}
		}
	}

	fn apply_facts(&mut self, event: &Value, sequence: u64) {
		let Some(system_address) = address(event.get("SystemAddress")) else {
			return;
		};
		let Some(kind) = event.get("event").and_then(Value::as_str) else {
			return;
		};
		if matches!(kind, "Location" | "FSDJump" | "CarrierJump") {
			if let Some(population) = event.get("Population").and_then(Value::as_u64) {
				self.systems.entry(system_address).or_default().population = Some(population);
			}
			return;
		}
		let kind = match kind {
			"Scan" => BodyEvent::Scan,
			"FSSBodySignals" | "SAASignalsFound" => BodyEvent::Signals,
			"SAAScanComplete" => BodyEvent::Mapped,
			_ => return,
		};
		let Some(body_id) = event.get("BodyID").and_then(Value::as_u64) else {
			return;
		};
		let body = self
			.systems
			.entry(system_address)
			.or_default()
			.bodies
			.entry(body_id)
			.or_default();
		if let Some(name) = event.get("BodyName").and_then(Value::as_str) {
			body.name = Some(name.to_owned());
		}
		let observed_at = event
			.get("timestamp")
			.and_then(Value::as_str)
			.map(str::to_owned);
		match kind {
			BodyEvent::Scan => {
				body.landable = event.get("Landable").and_then(Value::as_bool);
				body.was_mapped = event.get("WasMapped").and_then(Value::as_bool);
				body.was_discovered = event.get("WasDiscovered").and_then(Value::as_bool);
				body.scan_sequence = Some(sequence);
				body.was_footfalled = event.get("WasFootfalled").and_then(Value::as_bool);
				body.landable_observed_at.clone_from(&observed_at);
				body.footfall_observed_at.clone_from(&observed_at);
			}
			BodyEvent::Signals => {
				// Missing/empty signal rows are not an explicit assertion of zero.
				if let Some(signals) = event.get("Signals").and_then(Value::as_array) {
					let biology = signals.iter().find(|s| {
						s.get("Type").and_then(Value::as_str) == Some("$SAA_SignalType_Biological;")
					});
					if let Some(count) =
						biology.and_then(|v| v.get("Count")).and_then(Value::as_u64)
					{
						body.biological_signals = Some(count);
						body.biology_observed_at.clone_from(&observed_at);
					}
				}
			}
			BodyEvent::Mapped => body.mapped_by_commander = true,
		}
		body.observed_at = observed_at;
		body.source_sequence = sequence;
	}

	/// Suggestions are about DSS, not a guaranteed species/first-discovery payout.
	#[must_use]
	pub fn opportunities_for(&self, system_address: &str) -> Vec<Opportunity> {
		let Some(system) = self.systems.get(system_address) else {
			return Vec::new();
		};
		let mut output = Vec::new();
		for (&body_id, body) in &system.bodies {
			let count = body.biological_signals.unwrap_or(0);
			if body.landable != Some(true) || count == 0 || body.mapped_by_commander {
				continue;
			}
			let footfall_status = match (body.was_footfalled, system.population) {
				(Some(true), _) => FootfallStatus::ReportedPresent,
				(Some(false), Some(0)) => FootfallStatus::ReportedAbsent,
				(Some(false), Some(_)) => FootfallStatus::UnreliablePopulatedSystem,
				(Some(false), None) => FootfallStatus::UnknownPopulation,
				(None, _) => FootfallStatus::Unknown,
			};
			let name = body
				.name
				.clone()
				.unwrap_or_else(|| format!("Body {body_id}"));
			let mut reasons = vec!["LANDABLE".into(), "BIOLOGICAL_SIGNALS_REPORTED".into()];
			if body.was_mapped == Some(false) {
				reasons.push("NOT_MAPPED_AT_OBSERVATION".into());
			}
			if footfall_status == FootfallStatus::ReportedAbsent {
				reasons.push("FOOTFALL_REPORTED_ABSENT".into());
			}
			let mut speech = format!(
				"Exploration opportunity. {name} has {count} biological signals. Consider a detailed surface scan."
			);
			if footfall_status == FootfallStatus::ReportedAbsent {
				speech.push_str(" A prior scan reported no footfall.");
			}
			let evidence = format!(
				"{RULE_VERSION}:{count}:{:?}:{footfall_status:?}",
				body.was_mapped
			);
			output.push(Opportunity {
                id: format!("bio-dss:v{RULE_VERSION}:{system_address}:{body_id}"),
                evidence_key: format!("{:x}",Sha256::digest(evidence.as_bytes())),
                rule_version: RULE_VERSION, system_address: system_address.into(), body_id,
                body_name: name, biological_signals: count, was_mapped: body.was_mapped,
                footfall_status, reason_codes: reasons, observed_at: body.observed_at.clone(),
                source_sequence: body.source_sequence, landable_observed_at: body.landable_observed_at.clone(),
                evidence_change_sequence: body.evidence_change_sequence,
                evidence_change_observed_at: body.evidence_change_observed_at.clone(),
                biology_observed_at: body.biology_observed_at.clone(),footfall_observed_at: body.footfall_observed_at.clone(),
                explanation: "Journal reports a landable body with biological signals, and no recorded DSS completion by this commander. Species, yield and bonuses are not established.".into(),
                speech_text: speech,
            });
		}
		output.sort_by(|a, b| {
			b.biological_signals
				.cmp(&a.biological_signals)
				.then(a.body_id.cmp(&b.body_id))
		});
		output
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	fn scan() -> Value {
		json!({"event":"Scan","timestamp":"2026-10-25T01:00:00Z","SystemAddress":42,"BodyID":7,"BodyName":"Example 7","Landable":true,"WasMapped":false,"WasFootfalled":false})
	}
	fn signals() -> Value {
		json!({"event":"FSSBodySignals","timestamp":"2026-10-25T01:00:01Z","SystemAddress":42,"BodyID":7,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]})
	}
	#[test]
	fn a_status_of_a_newer_server_is_unknown() {
		let status: FootfallStatus = serde_json::from_value("reported_twice".into()).unwrap();
		assert_eq!(serde_json::to_value(status).unwrap(), "unknown");
	}

	#[test]
	fn footfalls_need_explicit_scan_evidence_and_a_walk_survives_a_rescan() {
		let mut s = ExplorationState::default();
		let candidates = |s: &ExplorationState| s.footfalls("42", 1, None).candidates.len();
		let mut body = scan();
		body["WasMapped"] = json!(true);
		s.apply(&body, 2);
		assert_eq!(candidates(&s), 0);
		s.apply(
			&json!({"event":"FSDJump","SystemAddress":42,"Population":0}),
			3,
		);
		s.apply(
			&json!({"event":"SAAScanComplete","SystemAddress":42,"BodyID":7}),
			4,
		);
		assert_eq!(candidates(&s), 1);
		let mut unknown = body.clone();
		unknown.as_object_mut().unwrap().remove("WasFootfalled");
		s.apply(&unknown, 5);
		assert_eq!(candidates(&s), 0);
		s.apply(&body, 6);
		s.apply(
			&json!({"event":"Disembark","SystemAddress":42,"BodyID":7,"OnStation":true}),
			7,
		);
		assert_eq!(candidates(&s), 1);
		let checkpoint = serde_json::to_value(&s).unwrap();
		for contradiction in [
			json!({"event":"Disembark","SystemAddress":42,"BodyID":7,"OnPlanet":true,"SRV":true}),
			json!({"event":"ScanOrganic","SystemAddress":42,"Body":7}),
			json!({"event":"Scan","SystemAddress":42,"BodyID":7,"WasFootfalled":true}),
		] {
			let mut after = s.clone();
			after.apply(&contradiction, 8);
			if contradiction["event"] != "Scan" {
				assert_eq!(serde_json::to_value(&after).unwrap(), checkpoint);
			}
			after.apply(&body, 9);
			assert_eq!(candidates(&after), 0);
			assert_eq!(after.footfalls("42", 1, None).excluded, vec![7]);
		}
	}

	#[test]
	fn scan_and_signals_join_in_either_order_and_dss_suppresses() {
		for reverse in [false, true] {
			let mut s = ExplorationState::default();
			let events = if reverse {
				[signals(), scan()]
			} else {
				[scan(), signals()]
			};
			s.apply(&events[0], 1);
			assert!(s.opportunities_for("42").is_empty());
			s.apply(&events[1], 2);
			assert_eq!(s.opportunities_for("42").len(), 1);
			assert!(s.opportunities_for("43").is_empty());
			s.apply(
				&json!({"event":"SAAScanComplete","SystemAddress":42,"BodyID":7}),
				3,
			);
			assert!(s.opportunities_for("42").is_empty());
		}
	}
	#[test]
	fn footfall_requires_population_context_and_missing_flag_stays_unknown() {
		let mut s = ExplorationState::default();
		s.apply(&scan(), 1);
		s.apply(&signals(), 2);
		assert_eq!(
			s.opportunities_for("42")[0].footfall_status,
			FootfallStatus::UnknownPopulation
		);
		s.apply(
			&json!({"event":"FSDJump","SystemAddress":42,"Population":0}),
			3,
		);
		assert_eq!(
			s.opportunities_for("42")[0].footfall_status,
			FootfallStatus::ReportedAbsent
		);
		s.apply(
			&json!({"event":"FSDJump","SystemAddress":42,"Population":1000}),
			4,
		);
		let suggestion = s.opportunities_for("42").remove(0);
		assert_eq!(
			suggestion.footfall_status,
			FootfallStatus::UnreliablePopulatedSystem
		);
		assert!(!suggestion.speech_text.contains("footfall"));
		let mut v = scan();
		v.as_object_mut().unwrap().remove("WasFootfalled");
		s.apply(&v, 5);
		assert_eq!(
			s.opportunities_for("42")[0].footfall_status,
			FootfallStatus::Unknown
		);
	}
	#[test]
	fn same_evidence_deduplicates_and_nonlandable_or_zero_biology_does_not_qualify() {
		let mut s = ExplorationState::default();
		s.apply(&scan(), 1);
		s.apply(&signals(), 2);
		let first = s.opportunities_for("42").remove(0);
		let mut repeated = scan();
		repeated["timestamp"] = json!("2026-10-25T01:00:05Z");
		s.apply(&repeated, 3);
		assert_eq!(
			s.opportunities_for("42")[0].evidence_key,
			first.evidence_key
		);
		assert_eq!(
			s.opportunities_for("42")[0].evidence_change_sequence,
			first.evidence_change_sequence
		);
		assert_eq!(
			s.opportunities_for("42")[0].evidence_change_observed_at,
			first.evidence_change_observed_at
		);
		repeated["Landable"] = json!(false);
		s.apply(&repeated, 4);
		assert!(s.opportunities_for("42").is_empty());
		repeated["Landable"] = json!(true);
		s.apply(&repeated, 5);
		let mut zero = signals();
		zero["Signals"][0]["Count"] = json!(0);
		s.apply(&zero, 6);
		assert!(s.opportunities_for("42").is_empty());
	}
}
