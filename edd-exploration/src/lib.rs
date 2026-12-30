//! Suggests bodies that are worth a visit, from what a commander's journal says about
//! them.
//!
//! Elite Dangerous writes a journal: one JSON event for each thing that happens to a
//! commander. [`ExplorationState`] reads these events in order and answers two questions.
//!
//! - **Which bodies should be mapped for their life?** An [`Opportunity`] is a landable
//!   body with biological signals that the commander is not known to have mapped. Mapping
//!   shows where the life is, so that it can be sampled.
//! - **Where could the commander be the first to walk?** A [`FootfallReport`] lists the
//!   bodies where the game said that nobody has walked. This is about the current stay in
//!   a system, a *visit*.
//!
//! The answers show where a commander is, so they are only for people who may see the
//! commanders of the server. They come from the journal alone: nothing is looked up in the
//! public database, and nothing is written there. This crate opens no connection and speaks
//! no message. Its caller gives it the events, and shows or reads aloud what it suggests.
//!
//! # Three crates that read the same journal
//!
//! Each keeps its own state, and none of them needs another.
//!
//! | | `edd-body-context` | `edd-exploration` | `edd-exploration-scoring` |
//! | --- | --- | --- | --- |
//! | Answers | What is known about the current body | What to map for its life, where to walk first | How good a reason a body is, from 0 to 100 |
//! | Keeps | The current system, 128 bodies | Every system, without a limit | The current system, 128 bodies |
//! | Another system begins with | An arrival with a position | An arrival | Any event it reads that names one |
//! | Can be saved | Yes | Yes, but not the visit | No |
//! | A scan says that nobody has walked there | Passes it on | Doubts it if the system is inhabited or that is unknown | Passes it on as unconfirmed |
//!
//! The server keeps the first two for each commander, as a part of the state that
//! `edd-commander-state` works out. `edd-announcements` has its own state of the third. There
//! is also a fourth reader of the same events: the module `body_scans` of
//! `edd-commander-state` says how much of the current system is surveyed.
//!
//! The rules overlap: this crate suggests a landable body even if it has only one
//! biological signal, and the scoring crate gives an alert only for a good reason. The
//! crate `edd-announcements` uses both. So that the commander does not hear of a body
//! twice, it leaves out an opportunity if the scoring crate knows the number of its
//! signals.
//!
//! ```
//! use edd_exploration::{ExplorationState, FootfallStatus};
//! use serde_json::json;
//!
//! let mut state = ExplorationState::default();
//! let events = [
//!     json!({"event": "FSDJump", "SystemAddress": 42, "Population": 0}),
//!     json!({"event": "Scan", "SystemAddress": 42, "BodyID": 7, "BodyName": "Synthetic 1",
//!         "timestamp": "2026-01-01T00:00:00Z", "Landable": true, "WasFootfalled": false}),
//!     json!({"event": "FSSBodySignals", "SystemAddress": 42, "BodyID": 7,
//!         "Signals": [{"Type": "$SAA_SignalType_Biological;", "Count": 3}]}),
//! ];
//! for (sequence, event) in (1..).zip(&events) {
//!     state.apply(event, sequence);
//! }
//!
//! let suggestions = state.opportunities_for("42");
//! assert_eq!(suggestions[0].biological_signals, 3);
//! assert_eq!(suggestions[0].footfall_status, FootfallStatus::ReportedAbsent);
//!
//! // The arrival was event 1, and the body was scanned after it.
//! let report = state.footfalls("42", 1, None);
//! assert!(report.uninhabited);
//! assert_eq!(report.candidates[0].body_id, 7);
//!
//! // Once the body is mapped, the suggestion ends. Nobody has walked there yet.
//! let mapped = json!({"event": "SAAScanComplete", "SystemAddress": 42, "BodyID": 7});
//! state.apply(&mapped, 4);
//! assert!(state.opportunities_for("42").is_empty());
//! assert_eq!(state.footfalls("42", 1, None).candidates.len(), 1);
//! ```
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The version of the rule that makes an [`Opportunity`].
///
/// It is part of [`Opportunity::id`] and [`Opportunity::evidence_key`], so a new version
/// makes all suggestions count as new.
pub const RULE_VERSION: u32 = 1;

/// Where the commander could be the first to walk, among the bodies scanned during this
/// visit.
///
/// It is a hint and no promise. The game decides who was first, and others can be faster.
/// A walk of this commander, or a scan that says that somebody has walked there, rules a
/// body out. Mapping it or landing on it does not.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct FootfallReport {
	/// The number of the journal event of the arrival, as the caller gave it to
	/// [`ExplorationState::footfalls`].
	pub visit: u64,
	/// The name of the system, as the caller gave it.
	pub system_name: Option<String>,
	/// Whether the lists can be used. False does not mean that the system is inhabited.
	///
	/// It is true only if the last arrival was in this system and the game gave it a
	/// population of zero. In an inhabited system the game's answer about walks is not
	/// reliable. It is also false if more than 1024 bodies of the system are known. The two
	/// lists are then empty, which says nothing about the bodies.
	pub uninhabited: bool,
	/// Bodies that are out of the question, by their number in the system.
	///
	/// On each, somebody walked, or a ship can't land. The list is not sorted.
	pub excluded: Vec<u64>,
	/// Bodies where nobody has walked yet, as the game said in a scan after the arrival.
	///
	/// They are ordered by [`body_id`](FootfallCandidate::body_id). A ship can land on
	/// each. A body is missing here if it has no name, or one of more than 128 bytes, or if
	/// the scan had no time.
	pub candidates: Vec<FootfallCandidate>,
}

/// A body where the commander could be the first to walk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FootfallCandidate {
	/// The number of the body within its system.
	pub body_id: u64,
	/// The name of the body, of at most 128 bytes.
	pub name: String,
	/// The number of the scan in the journal. It is greater than
	/// [`FootfallReport::visit`].
	pub sequence: u64,
	/// When the scan happened, by the `timestamp` of the event. The text is not checked.
	pub observed_at: String,
}

/// Collects the facts from a commander's journal that make a body worth a visit.
///
/// Give it the events in the order of the journal with [`apply`](Self::apply). It starts
/// empty and keeps every system that it learns about. There is no way to forget a single
/// one.
///
/// It can be saved with serde and read back. That *checkpoint* has everything that
/// [`opportunities_for`](Self::opportunities_for) needs, but not what belongs to the
/// current visit. So [`footfalls`](Self::footfalls) has nothing to report after reading
/// one, until the next arrival and new scans.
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

/// Whether somebody has already walked on a body, and how far that is known.
///
/// The game says it in a scan, in `WasFootfalled`. In an inhabited system a "no" can't be
/// trusted.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FootfallStatus {
	/// The scan said that somebody has walked there.
	///
	/// A walk of this commander does not count until a later scan reports it.
	ReportedPresent,
	/// The scan said that nobody has, and the system is known to have no inhabitants.
	ReportedAbsent,
	/// The scan said that nobody has, but the system is inhabited.
	UnreliablePopulatedSystem,
	/// The scan said that nobody has, but it is not known whether the system is
	/// inhabited.
	UnknownPopulation,
	/// The scan did not say. A status that this version does not know is read as this one
	/// too.
	#[serde(other)]
	Unknown,
}

/// A suggestion to map a body, because it has life that could be sampled.
///
/// A body is suggested if a scan said that a ship can land, an event counted at least one
/// biological signal, and this commander is not known to have mapped it. Which species
/// there are, and what they pay, is not known.
///
/// The fields hold several times. A program that speaks only of news needs three of them
/// to be recent: [`evidence_change_observed_at`](Self::evidence_change_observed_at),
/// [`landable_observed_at`](Self::landable_observed_at) and
/// [`biology_observed_at`](Self::biology_observed_at).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opportunity {
	/// Identifies the suggestion: the rule with its version, the system and the body.
	///
	/// It stays the same as long as the rule does. What is known about the body may
	/// change.
	pub id: String,
	/// A digest of the facts behind the suggestion.
	///
	/// It changes if the number of signals, [`was_mapped`](Self::was_mapped) or
	/// [`footfall_status`](Self::footfall_status) does, and not if a scan only repeats
	/// them. Together with [`id`](Self::id) it tells whether somebody has heard this
	/// before.
	pub evidence_key: String,
	/// The [`RULE_VERSION`] that made the suggestion.
	pub rule_version: u32,
	/// The game's address of the system, in decimal.
	pub system_address: String,
	/// The number of the body within its system.
	pub body_id: u64,
	/// The name of the body, or `Body` with its number if no event named it.
	pub body_name: String,
	/// How many biological signals the latest count had. It is at least 1.
	pub biological_signals: u64,
	/// Whether somebody had already mapped the body, when it was scanned.
	///
	/// `None` means that the scan did not say. If this commander maps it, the suggestion
	/// ends.
	pub was_mapped: Option<bool>,
	/// Whether somebody has already walked on the body.
	pub footfall_status: FootfallStatus,
	/// Why the body is suggested, as codes for a program.
	///
	/// There are always `LANDABLE` and `BIOLOGICAL_SIGNALS_REPORTED`.
	/// `NOT_MAPPED_AT_OBSERVATION` and `FOOTFALL_REPORTED_ABSENT` follow if the scan said
	/// so. The last one is missing if [`footfall_status`](Self::footfall_status) doubts
	/// it.
	pub reason_codes: Vec<String>,
	/// When the body was last scanned or its signals reported, by the `timestamp` of the
	/// event.
	///
	/// `None` means that the event had no time. An event that only repeats what is known
	/// changes this too, so it does not show whether the suggestion is news.
	pub observed_at: Option<String>,
	/// The number of the event that [`observed_at`](Self::observed_at) belongs to.
	pub source_sequence: u64,
	/// The number of the event that last changed the suggestion or brought it back.
	///
	/// A suggestion comes back, for example, if a scan again says that a ship can land. An
	/// arrival can change it too, by a new population.
	///
	/// A program that reads along with the journal reports a suggestion when this is the
	/// number of the event that it has just read.
	pub evidence_change_sequence: u64,
	/// When that event happened, by its `timestamp`, or `None` if it had none.
	pub evidence_change_observed_at: Option<String>,
	/// When the scan happened that said that a ship can land, if it had a time.
	pub landable_observed_at: Option<String>,
	/// When the biological signals were last counted, if the event had a time.
	pub biology_observed_at: Option<String>,
	/// When the latest scan happened, if it had a time.
	///
	/// It is there even if that scan did not say whether somebody has walked on the body.
	pub footfall_observed_at: Option<String>,
	/// Why the body is suggested and what is not known, as an English sentence for a
	/// reader.
	pub explanation: String,
	/// The suggestion in English, to be read aloud.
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
	/// Reports where the commander could be the first to walk.
	///
	/// `address` is the system in decimal, and must be the one where the commander
	/// arrived last. `visit` is the number of the journal event of that arrival, which this
	/// state does not remember or check. Only scans after it count. `name` is copied into
	/// the report.
	///
	/// The server passes the latest `Location`, `FSDJump` or `CarrierJump`. The game writes
	/// a `Location` at each start too, so older scans then no longer count. Bodies that
	/// were ruled out stay so until the commander arrives in another system.
	///
	/// It is always a report. [`FootfallReport::uninhabited`] tells whether it says
	/// anything.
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

	/// Whether a state that was read back is small enough.
	///
	/// The state itself has no limit and grows with every new system. A caller that
	/// stores it uses this to refuse one that is too large. The crate
	/// `edd-commander-state` allows at most 4096 systems with 1024 bodies each.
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
	/// Reads the next event of the journal.
	///
	/// `event` is the event as JSON, and `sequence` its number in the journal. The order
	/// of the numbers is not checked. Any event may be passed. It is ignored if this
	/// crate has no use for it, or if it lacks the address of a system or the number of a
	/// body where one is needed.
	///
	/// - `Location`, `FSDJump` and `CarrierJump` say where the commander is, and how many
	///   people live there.
	/// - `Scan` says whether a ship can land, and who was there before. It replaces what
	///   an earlier scan of the body said.
	/// - `FSSBodySignals` and `SAASignalsFound` count the biological signals. An event
	///   without them does not mean that there are none, so the old count stays.
	/// - `SAAScanComplete` shows that the commander has mapped the body.
	/// - `Disembark` on a planet and `ScanOrganic` show that the commander has walked
	///   there. They count only in the current system, and only for
	///   [`footfalls`](Self::footfalls).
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

	/// The bodies of a system that are worth mapping for their life, the most signals
	/// first.
	///
	/// `system_address` is the address in decimal. Bodies with the same number of signals
	/// are in the order of their numbers. The list is empty if nothing is known about the
	/// system.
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
