//! Bounded, private journal observations; never a selected-target or POI catalogue.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const MAX_BODIES: usize = 128;
const MAX_SIGNALS: usize = 32;

/// The journal event that a fact comes from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evidence {
	pub source: String,
	pub event_kind: String,
	pub sequence: u64,
	pub observed_at: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	receipt: Option<ReceiptEvidence>,
}
/// Optional checkpoint extension. Absence means no original receipt observation;
/// reads must not synthesize one from another event or the current clock.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptEvidence {
	version: u32,
	received_at_unix: u64,
}
impl ReceiptEvidence {
	fn is_known(&self) -> bool {
		self.version == 1 && self.received_at_unix > 0
	}
}
impl Evidence {
	fn receipt_within_bounds(&self) -> bool {
		self.receipt.as_ref().is_none_or(ReceiptEvidence::is_known)
	}
	/// When the event arrived, or `None` if that was not kept.
	#[must_use]
	pub fn received_at_unix(&self) -> Option<u64> {
		self.receipt
			.as_ref()
			.filter(|receipt| receipt.is_known())
			.map(|receipt| receipt.received_at_unix)
	}
}

// Checkpoints keep these types with their evidence. A read turns the evidence into what it
// shows of it, with `map_evidence`.

/// The system that the commander is in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct System<E = Evidence> {
	/// Decimal, because it can be greater than what a JSON reader keeps exactly.
	pub system_address: String,
	pub system_name: Option<String>,
	pub evidence: E,
}
/// Why a body is the current or the last scanned one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reference<E = Evidence> {
	pub body_id: u64,
	pub body_name: Option<String>,
	pub basis: String,
	pub evidence: E,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scan<E = Evidence> {
	pub evidence: E,
	pub planet_class: Option<String>,
	pub star_type: Option<String>,
	pub landable: Option<bool>,
	pub atmosphere_type: Option<String>,
	pub temperature_k: Option<f64>,
	pub distance_from_arrival_ls: Option<f64>,
	pub was_discovered: Option<bool>,
	pub was_mapped: Option<bool>,
	pub was_footfalled: Option<bool>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Signal {
	pub canonical_type: Option<String>,
	pub display_name: Option<String>,
	pub category: String,
	pub count: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalReport<E = Evidence> {
	pub evidence: E,
	/// `None` if the event has no list of signals.
	pub signals: Option<Vec<Signal>>,
	pub truncated: bool,
}
/// What the journal says about one body.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dossier<E = Evidence> {
	pub body_id: u64,
	pub body_name: Option<String>,
	pub name_evidence: Option<E>,
	pub scan: Option<Scan<E>>,
	pub signal_reports: Vec<SignalReport<E>>,
}
/// A body that the commander is or was at, with what is known about it.
#[derive(Debug, Serialize)]
pub struct Body<E = Evidence> {
	#[serde(flatten)]
	pub reference: Reference<E>,
	pub dossier: Option<Dossier<E>>,
}
/// How much of the current system the journal events cover.
#[derive(Debug, Serialize)]
pub struct JournalCoverage {
	pub scope: &'static str,
	pub bodies_retained: usize,
	pub max_bodies: usize,
	pub truncated: bool,
	pub complete: bool,
}
/// What is known around the commander at one position in the journal.
#[derive(Debug, Serialize)]
pub struct BodyContext<E = Evidence> {
	pub system: Option<System<E>>,
	pub current_body: Option<Body<E>>,
	pub last_scanned_body: Option<Body<E>>,
	pub journal_coverage: JournalCoverage,
}

impl<E> System<E> {
	fn map_evidence<F>(self, change: impl Fn(E) -> F) -> System<F> {
		System {
			system_address: self.system_address,
			system_name: self.system_name,
			evidence: change(self.evidence),
		}
	}
}
impl<E> Scan<E> {
	fn map_evidence<F>(self, change: impl Fn(E) -> F) -> Scan<F> {
		Scan {
			evidence: change(self.evidence),
			planet_class: self.planet_class,
			star_type: self.star_type,
			landable: self.landable,
			atmosphere_type: self.atmosphere_type,
			temperature_k: self.temperature_k,
			distance_from_arrival_ls: self.distance_from_arrival_ls,
			was_discovered: self.was_discovered,
			was_mapped: self.was_mapped,
			was_footfalled: self.was_footfalled,
		}
	}
}
impl<E> Body<E> {
	fn map_evidence<F>(self, change: impl Fn(E) -> F) -> Body<F> {
		Body {
			reference: Reference {
				body_id: self.reference.body_id,
				body_name: self.reference.body_name,
				basis: self.reference.basis,
				evidence: change(self.reference.evidence),
			},
			dossier: self.dossier.map(|dossier| Dossier {
				body_id: dossier.body_id,
				body_name: dossier.body_name,
				name_evidence: dossier.name_evidence.map(&change),
				scan: dossier.scan.map(|scan| scan.map_evidence(&change)),
				signal_reports: dossier
					.signal_reports
					.into_iter()
					.map(|report| SignalReport {
						evidence: change(report.evidence),
						signals: report.signals,
						truncated: report.truncated,
					})
					.collect(),
			}),
		}
	}
}
impl<E> BodyContext<E> {
	/// Replaces every piece of evidence, for a read that shows it in another form.
	#[must_use]
	pub fn map_evidence<F>(self, change: impl Fn(E) -> F) -> BodyContext<F> {
		BodyContext {
			system: self.system.map(|system| system.map_evidence(&change)),
			current_body: self.current_body.map(|body| body.map_evidence(&change)),
			last_scanned_body: self
				.last_scanned_body
				.map(|body| body.map_evidence(&change)),
			journal_coverage: self.journal_coverage,
		}
	}
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct BodyContextState {
	system: Option<System>,
	bodies: BTreeMap<u64, Dossier>,
	current_body: Option<Reference>,
	last_scanned_body: Option<Reference>,
	truncated: bool,
}

fn text(v: &Value, key: &str) -> Option<String> {
	v.get(key)?
		.as_str()
		.map(|s| s.chars().filter(|c| !c.is_control()).take(128).collect())
}
fn address(v: &Value) -> Option<String> {
	v.get("SystemAddress")?.as_u64().map(|n| n.to_string())
}
fn evidence(v: &Value, sequence: u64, received_at_unix: Option<u64>) -> Evidence {
	Evidence {
		source: "private_journal".into(),
		event_kind: text(v, "event").unwrap_or_default(),
		sequence,
		observed_at: text(v, "timestamp"),
		receipt: received_at_unix
			.filter(|time| *time > 0)
			.map(|received_at_unix| ReceiptEvidence {
				version: 1,
				received_at_unix,
			}),
	}
}
fn finite(v: &Value, key: &str) -> Option<f64> {
	v.get(key)?.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

fn current_body_basis(kind: &str, v: &Value) -> Option<&'static str> {
	Some(match kind {
		"ApproachBody" => "approach",
		"SupercruiseExit" => "arrived",
		"Location" => "reported_location",
		"Touchdown"
			if v.get("OnPlanet").and_then(Value::as_bool) != Some(false)
				&& v.get("OnStation").and_then(Value::as_bool) != Some(true) =>
		{
			"landed"
		}
		_ => return None,
	})
}

fn scan(v: &Value, ev: Evidence) -> Scan {
	Scan {
		evidence: ev,
		planet_class: text(v, "PlanetClass"),
		star_type: text(v, "StarType"),
		landable: v.get("Landable").and_then(Value::as_bool),
		atmosphere_type: text(v, "AtmosphereType"),
		temperature_k: finite(v, "SurfaceTemperature"),
		distance_from_arrival_ls: finite(v, "DistanceFromArrivalLS"),
		was_discovered: v.get("WasDiscovered").and_then(Value::as_bool),
		was_mapped: v.get("WasMapped").and_then(Value::as_bool),
		was_footfalled: v.get("WasFootfalled").and_then(Value::as_bool),
	}
}

fn apply_signals(body: &mut Dossier, v: &Value, kind: &str, ev: Evidence) {
	let items = v.get("Signals").and_then(Value::as_array);
	let signals = items.map(|items| {
		items
			.iter()
			.take(MAX_SIGNALS)
			.map(|s| {
				let canonical_type = text(s, "Type");
				let category = match canonical_type.as_deref() {
					Some("$SAA_SignalType_Biological;") => "biological",
					Some("$SAA_SignalType_Geological;") => "geological",
					Some("$PlanetaryMiningLocation_Name;") => "planetary_mining",
					Some("$SAA_SignalType_Human;") => "human",
					Some(_) => "other",
					None => "unknown",
				};
				Signal {
					canonical_type,
					display_name: text(s, "Type_Localised"),
					category: category.into(),
					count: s.get("Count").and_then(Value::as_u64),
				}
			})
			.collect()
	});
	body.signal_reports
		.retain(|r| r.evidence.event_kind != kind);
	body.signal_reports.push(SignalReport {
		evidence: ev,
		signals,
		truncated: items.is_some_and(|a| a.len() > MAX_SIGNALS),
	});
}

impl BodyContextState {
	#[must_use]
	pub fn checkpoint_within_bounds(&self) -> bool {
		self.bodies.len() <= MAX_BODIES
			&& self
				.system
				.as_ref()
				.is_none_or(|system| system.evidence.receipt_within_bounds())
			&& self
				.current_body
				.iter()
				.chain(self.last_scanned_body.iter())
				.all(|reference| reference.evidence.receipt_within_bounds())
			&& self.bodies.values().all(|body| {
				body.name_evidence
					.as_ref()
					.is_none_or(Evidence::receipt_within_bounds)
					&& body
						.scan
						.as_ref()
						.is_none_or(|scan| scan.evidence.receipt_within_bounds())
					&& body.signal_reports.len() <= 2
					&& body.signal_reports.iter().all(|report| {
						report.evidence.receipt_within_bounds()
							&& report
								.signals
								.as_ref()
								.is_none_or(|signals| signals.len() <= MAX_SIGNALS)
					})
			})
	}
	pub fn apply(&mut self, v: &Value, sequence: u64) {
		self.apply_with_receipt(v, sequence, None);
	}
	/// Original durable receipt belongs to this event only. Existing callers
	/// without receipt metadata retain the legacy unknown-receipt encoding.
	///
	/// # Panics
	///
	/// Panics if the body inserted for the incoming event is missing from the context map.
	pub fn apply_with_receipt(&mut self, v: &Value, sequence: u64, received_at_unix: Option<u64>) {
		let kind = v.get("event").and_then(Value::as_str).unwrap_or_default();
		if matches!(kind, "Location" | "FSDJump" | "CarrierJump")
			&& !self.update_system(v, sequence, received_at_unix, kind)
		{
			return;
		}
		// A departure is evidence that the previous body's context is no longer current.
		if matches!(kind, "StartJump" | "Liftoff") {
			self.current_body = None;
			return;
		}
		let Some(system) = self.system.as_ref() else {
			return;
		};
		if v.get("SystemAddress").is_some()
			&& address(v).as_deref() != Some(system.system_address.as_str())
		{
			return;
		}
		if kind == "LeaveBody" {
			// LeaveBody may omit BodyID. Never leave stale current-body context behind.
			self.current_body = None;
			return;
		}
		if !matches!(
			kind,
			"Scan"
				| "SAASignalsFound"
				| "FSSBodySignals"
				| "ApproachBody"
				| "SupercruiseExit"
				| "Touchdown"
				| "Location"
		) {
			return;
		}
		if matches!(kind, "Location" | "SupercruiseExit")
			&& v.get("BodyType").and_then(Value::as_str) == Some("Station")
		{
			self.current_body = None;
			return;
		}
		let Some(id) = v.get("BodyID").and_then(Value::as_u64) else {
			return;
		};
		let name = text(v, "BodyName").or_else(|| text(v, "Body"));
		let ev = evidence(v, sequence, received_at_unix);
		if !self.bodies.contains_key(&id) && self.bodies.len() >= MAX_BODIES {
			self.truncated = true;
			if kind == "Scan" {
				self.last_scanned_body = None;
			} else if !matches!(kind, "SAASignalsFound" | "FSSBodySignals") {
				self.current_body = None;
			}
			return;
		}
		let body = self.bodies.entry(id).or_insert_with(|| Dossier {
			body_id: id,
			body_name: name.clone(),
			name_evidence: None,
			scan: None,
			signal_reports: vec![],
		});
		if name.is_some() {
			body.body_name.clone_from(&name);
			body.name_evidence = Some(ev.clone());
		}
		if kind == "Scan" {
			body.scan = Some(scan(v, ev.clone()));
			self.last_scanned_body = Some(Reference {
				body_id: id,
				body_name: body.body_name.clone(),
				basis: "scanned".into(),
				evidence: ev,
			});
		} else if matches!(kind, "SAASignalsFound" | "FSSBodySignals") {
			apply_signals(body, v, kind, ev);
		} else {
			let Some(basis) = current_body_basis(kind, v) else {
				return;
			};
			self.current_body = Some(Reference {
				body_id: id,
				body_name: body.body_name.clone(),
				basis: basis.into(),
				evidence: ev,
			});
		}
	}
	fn update_system(
		&mut self,
		v: &Value,
		sequence: u64,
		received_at_unix: Option<u64>,
		kind: &str,
	) -> bool {
		let valid_pos = v.get("StarPos").and_then(Value::as_array).is_some_and(|p| {
			p.len() == 3 && p.iter().all(|n| n.as_f64().is_some_and(f64::is_finite))
		});
		if !valid_pos {
			return false;
		}
		let Some(system_address) = address(v) else {
			return false;
		};
		if self
			.system
			.as_ref()
			.is_none_or(|s| s.system_address != system_address)
		{
			*self = Self::default();
		}
		self.system = Some(System {
			system_address,
			system_name: text(v, "StarSystem"),
			evidence: evidence(v, sequence, received_at_unix),
		});
		if kind == "Location" {
			self.current_body = None;
		}
		true
	}

	fn body(&self, reference: &Reference) -> Body {
		Body {
			reference: reference.clone(),
			dossier: self.bodies.get(&reference.body_id).cloned(),
		}
	}
	#[must_use]
	pub fn snapshot(&self) -> BodyContext {
		BodyContext {
			system: self.system.clone(),
			current_body: self
				.current_body
				.as_ref()
				.map(|reference| self.body(reference)),
			last_scanned_body: self
				.last_scanned_body
				.as_ref()
				.map(|reference| self.body(reference)),
			journal_coverage: JournalCoverage {
				scope: "current_confirmed_system",
				bodies_retained: self.bodies.len(),
				max_bodies: MAX_BODIES,
				truncated: self.truncated,
				complete: false,
			},
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	fn state() -> BodyContextState {
		let mut s = BodyContextState::default();
		s.apply(
			&json!({"event":"Location","SystemAddress":10,"StarSystem":"Synthetic","StarPos":[0,0,0]}),
			1,
		);
		s
	}
	#[test]
	fn facts_keep_unknowns_and_canonical_signals_separate() {
		let mut s = state();
		s.apply(&json!({"event":"Scan","SystemAddress":10,"BodyID":15,"BodyName":"Synthetic c","PlanetClass":"Rocky body","WasFootfalled":false}),2);
		s.apply(&json!({"event":"SAASignalsFound","SystemAddress":10,"BodyID":15,"Signals":[{"Type":"$PlanetaryMiningLocation_Name;","Count":12},{"Type":"$SAA_SignalType_Human;","Count":1},{"Type":"new-type","Type_Localised":"Biological","Count":-1}]}),3);
		let v = json!(s.snapshot());
		let d = &v["last_scanned_body"]["dossier"];
		assert!(v["current_body"].is_null());
		assert!(d["scan"]["landable"].is_null());
		assert_eq!(d["scan"]["was_footfalled"], false);
		assert_eq!(
			d["signal_reports"][0]["signals"][0]["category"],
			"planetary_mining"
		);
		assert_eq!(d["signal_reports"][0]["signals"][1]["category"], "human");
		assert_eq!(d["signal_reports"][0]["signals"][2]["category"], "other");
		assert!(d["signal_reports"][0]["signals"][2]["count"].is_null());
	}
	#[test]
	fn movement_clears_current_and_changes_reset_system_facts() {
		let mut s = state();
		for (kind, basis) in [
			("ApproachBody", "approach"),
			("SupercruiseExit", "arrived"),
			("Touchdown", "landed"),
		] {
			s.apply(&json!({"event":kind,"BodyID":15,"SystemAddress":10}), 2);
			assert_eq!(json!(s.snapshot())["current_body"]["basis"], basis);
		}
		s.apply(&json!({"event":"LeaveBody"}), 3);
		assert!(json!(s.snapshot())["current_body"].is_null());
		s.apply(
			&json!({"event":"FSDJump","SystemAddress":11,"StarPos":[1,2,3]}),
			4,
		);
		assert_eq!(
			json!(s.snapshot())["journal_coverage"]["bodies_retained"],
			0
		);
	}
	#[test]
	fn bounds_and_foreign_systems_and_false_surface_landing() {
		let mut s = state();
		s.apply(&json!({"event":"Touchdown","BodyID":1,"OnStation":true}), 2);
		assert!(json!(s.snapshot())["current_body"].is_null());
		s.apply(&json!({"event":"Scan","SystemAddress":99,"BodyID":99}), 2);
		assert!(json!(s.snapshot())["last_scanned_body"].is_null());
		for id in 0..200 {
			s.apply(&json!({"event":"Scan","BodyID":id}), id + 3);
		}
		assert_eq!(
			json!(s.snapshot())["journal_coverage"]["bodies_retained"],
			128
		);
		assert_eq!(json!(s.snapshot())["journal_coverage"]["truncated"], true);
	}

	#[test]
	fn reports_preserve_missing_vs_empty_and_do_not_sum_scans() {
		let mut s = state();
		s.apply(&json!({"event":"Scan","BodyID":1,"Landable":false}), 2);
		s.apply(&json!({"event":"FSSBodySignals","BodyID":1}), 3);
		s.apply(
			&json!({"event":"SAASignalsFound","BodyID":1,"Signals":[]}),
			4,
		);
		s.apply(&json!({"event":"SAASignalsFound","BodyID":1,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}]}),5);
		let v = json!(s.snapshot());
		let d = &v["last_scanned_body"]["dossier"];
		assert_eq!(d["scan"]["landable"], false);
		assert_eq!(d["signal_reports"].as_array().unwrap().len(), 2);
		assert!(d["signal_reports"][0]["signals"].is_null());
		assert_eq!(d["signal_reports"][1]["signals"][0]["count"], 2);
		assert_eq!(d["signal_reports"][1]["evidence"]["sequence"], 5);
	}

	#[test]
	fn invalid_identity_and_station_are_not_planetary_context() {
		let mut s = state();
		for v in [
			json!({"event":"Scan","BodyID":-1}),
			json!({"event":"Scan","BodyID":1,"SystemAddress":-1}),
		] {
			s.apply(&v, 2);
		}
		assert_eq!(
			json!(s.snapshot())["journal_coverage"]["bodies_retained"],
			0
		);
		s.apply(&json!({"event":"ApproachBody","BodyID":1}), 3);
		s.apply(
			&json!({"event":"SupercruiseExit","BodyID":7,"BodyType":"Station"}),
			4,
		);
		assert!(json!(s.snapshot())["current_body"].is_null());
		s.apply(&json!({"event":"ApproachBody","BodyID":1}), 5);
		s.apply(&json!({"event":"StartJump","JumpType":"Hyperspace"}), 6);
		assert!(json!(s.snapshot())["current_body"].is_null());
	}

	#[test]
	fn original_receipts_remain_per_event_through_names_signals_and_checkpoint_roundtrip() {
		let mut s = BodyContextState::default();
		s.apply_with_receipt(
			&json!({"event":"Location","SystemAddress":10,"StarPos":[0,0,0]}),
			1,
			Some(10),
		);
		s.apply_with_receipt(
			&json!({"event":"Scan","BodyID":1,"BodyName":"old","Landable":false}),
			2,
			Some(20),
		);
		s.apply_with_receipt(
			&json!({"event":"FSSBodySignals","BodyID":1,"Signals":[]}),
			3,
			Some(30),
		);
		s.apply_with_receipt(
			&json!({"event":"ApproachBody","BodyID":1,"BodyName":"new"}),
			4,
			Some(40),
		);
		let before = serde_json::to_vec(&s).unwrap();
		let restored: BodyContextState = serde_json::from_slice(&before).unwrap();
		assert_eq!(serde_json::to_vec(&restored).unwrap(), before);
		assert!(restored.checkpoint_within_bounds());
		let v = json!(restored.snapshot());
		assert_eq!(v["system"]["evidence"]["receipt"]["received_at_unix"], 10);
		assert_eq!(
			v["current_body"]["evidence"]["receipt"]["received_at_unix"],
			40
		);
		assert_eq!(
			v["last_scanned_body"]["evidence"]["receipt"]["received_at_unix"],
			20
		);
		let d = &v["current_body"]["dossier"];
		assert_eq!(d["name_evidence"]["receipt"]["received_at_unix"], 40);
		assert_eq!(d["scan"]["evidence"]["receipt"]["received_at_unix"], 20);
		assert_eq!(
			d["signal_reports"][0]["evidence"]["receipt"]["received_at_unix"],
			30
		);
		assert!(d["scan"]["evidence"]["observed_at"].is_null());
		for pointer in [
			"/system/evidence",
			"/current_body/evidence",
			"/last_scanned_body/evidence",
			"/bodies/1/name_evidence",
			"/bodies/1/scan/evidence",
			"/bodies/1/signal_reports/0/evidence",
		] {
			let mut invalid = serde_json::to_value(&s).unwrap();
			invalid.pointer_mut(pointer).unwrap()["receipt"]["version"] = json!(2);
			let invalid: BodyContextState = serde_json::from_value(invalid).unwrap();
			assert!(
				!invalid.checkpoint_within_bounds(),
				"unsupported receipt version at {pointer}"
			);
			if pointer == "/system/evidence" {
				let system = invalid.snapshot().system.unwrap();
				assert_eq!(system.evidence.received_at_unix(), None);
			}
		}
	}

	#[test]
	fn legacy_body_evidence_keeps_exact_encoding_without_inventing_receipts() {
		let mut s = state();
		s.apply(&json!({"event":"Scan","BodyID":1}), 2);
		let legacy = serde_json::to_vec(&s).unwrap();
		assert!(!String::from_utf8_lossy(&legacy).contains("receipt"));
		let restored: BodyContextState = serde_json::from_slice(&legacy).unwrap();
		assert_eq!(serde_json::to_vec(&restored).unwrap(), legacy);
		s.apply_with_receipt(&json!({"event":"ApproachBody","BodyID":1}), 3, Some(0));
		assert!(
			json!(s.snapshot())["current_body"]["evidence"]
				.get("receipt")
				.is_none()
		);
	}
}
