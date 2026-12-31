//! Footfall is independent of biology, mapping and the scoring thresholds.
//! A scan must be live when admitted. A long FSS session can outlast the
//! normal speech TTL, so the batch gets a new playback deadline on release.
use super::{Freshness, Observation, Update, Utterance, safe_text, timestamp};
use edd_events::{JournalEvent, StateSnapshot};
use edd_exploration::FootfallReport;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Default)]
pub(super) struct Footfalls {
	system: String,
	visit: u64,
	eligible: BTreeMap<u64, String>,
	excluded: BTreeSet<u64>,
	pending: BTreeSet<u64>,
	announced: BTreeSet<u64>,
	reminded: BTreeSet<(u64, bool)>,
	active: BTreeMap<String, BTreeSet<u64>>,
	arrival: Option<(u64, u64)>,
}

impl Footfalls {
	pub(crate) fn keys(&self) -> impl Iterator<Item = String> + '_ {
		self.active.keys().cloned()
	}

	fn remove(&mut self, id: u64) {
		self.eligible.remove(&id);
		self.pending.remove(&id);
		self.active.retain(|_, members| !members.contains(&id));
	}

	pub(crate) fn snapshot(
		&mut self,
		snapshot: &StateSnapshot,
		cutoff: u64,
		freshness: Freshness,
	) -> Option<Observation> {
		let now = freshness.now;
		let system = snapshot.system_address.as_deref().unwrap_or_default();
		if snapshot.topic == "exploration" {
			let Ok(report) =
				serde_json::from_value::<FootfallReport>(snapshot.payload["footfall"].clone())
			else {
				*self = Self::default();
				return None;
			};
			if !report.uninhabited || system.is_empty() || report.visit > snapshot.sequence {
				*self = Self::default();
				return None;
			}
			if self.visit != report.visit || self.system != system {
				*self = Self {
					system: system.into(),
					visit: report.visit,
					arrival: self.arrival.filter(|(seq, _)| *seq == report.visit),
					..Self::default()
				};
			}
			self.excluded.extend(report.excluded);
			let mut current = BTreeMap::new();
			for body in report.candidates {
				let Some(at) = timestamp(Some(&body.observed_at)) else {
					continue;
				};
				if self.excluded.contains(&body.body_id)
					|| body.sequence <= self.visit
					|| body.sequence > snapshot.sequence
					|| at > now.saturating_add(5)
					|| now.saturating_sub(at) > 86_400
				{
					continue;
				}
				let label = report
					.system_name
					.as_deref()
					.and_then(|name| body.name.strip_prefix(name)?.strip_prefix(' '))
					.unwrap_or(&body.name);
				current.insert(body.body_id, safe_text(label));
				if body.sequence <= cutoff {
					self.announced.insert(body.body_id);
				}
				if body.sequence > cutoff
					&& freshness.is_news(at)
					&& !self.announced.contains(&body.body_id)
				{
					self.pending.insert(body.body_id);
				}
			}
			self.eligible = current;
			self.pending.retain(|id| self.eligible.contains_key(id));
			self.active.retain(|key, members| {
				members.iter().all(|id| {
					!self.excluded.contains(id)
						&& (key.ends_with(":arrival") || self.eligible.contains_key(id))
				})
			});
			return None;
		}
		if system != self.system || snapshot.sequence != self.visit {
			return None;
		}
		match snapshot.topic.as_str() {
			"footfall_public" => self.public(snapshot, freshness),
			"footfall_flush" if !self.pending.is_empty() => {
				let ids = std::mem::take(&mut self.pending);
				let mut names = ids
					.iter()
					.filter_map(|id| self.eligible.get(id).cloned())
					.collect::<Vec<_>>();
				names.sort();
				let key = format!("footfall:{}:{}:{}", self.system, self.visit, ids.first()?);
				self.announced.extend(&ids);
				self.active.insert(key.clone(), ids);
				Some(alert(
					key,
					summary(&names, false),
					summary(&names, true),
					now,
					freshness.max_age,
				))
			}
			_ => None,
		}
	}

	fn public(&mut self, snapshot: &StateSnapshot, freshness: Freshness) -> Option<Observation> {
		let rows = serde_json::from_value::<Vec<(u64, bool)>>(snapshot.payload.clone()).ok()?;
		let mut leads = BTreeSet::new();
		for (id, available) in rows {
			if !available {
				self.excluded.insert(id);
				self.remove(id);
			} else if !self.excluded.contains(&id) {
				leads.insert(id);
			}
		}
		let (seq, at) = self.arrival.take()?;
		if seq != self.visit || !freshness.is_recent(at) || leads.is_empty() {
			return None;
		}
		let text = format!(
			"Public scans suggest {} in this system.",
			count(leads.len())
		);
		let key = format!("footfall:{}:{}:arrival", self.system, self.visit);
		self.active.insert(key.clone(), leads);
		Some(alert(key, text.clone(), text, at, freshness.max_age))
	}

	pub(crate) fn event(&mut self, event: &JournalEvent, update: &mut Update, fresh: Option<u64>) {
		if matches!(event.kind.as_str(), "Location" | "FSDJump" | "CarrierJump") {
			if self.visit > event.sequence {
				return;
			}
			if self.visit != event.sequence {
				*self = Self::default();
			}
			if event.kind != "Location" && event.payload["Population"] == 0 {
				self.arrival = fresh.map(|at| (event.sequence, at));
			}
			return;
		}
		if event.system_address.as_deref() != Some(&self.system) || event.sequence <= self.visit {
			return;
		}
		let payload = &event.payload;
		let Some(id) = payload["BodyID"]
			.as_u64()
			.or_else(|| payload["Body"].as_u64())
		else {
			return;
		};
		let landing = event.kind == "Touchdown";
		match event.kind.as_str() {
			"Disembark" | "ScanOrganic"
				if event.kind == "ScanOrganic"
					|| (payload["OnPlanet"] == true && payload["OnStation"] != true) =>
			{
				self.excluded.insert(id);
				self.remove(id);
				return;
			}
			"Touchdown"
				if payload["OnStation"] != true
					&& payload["OnPlanet"] != false
					&& payload["PlayerControlled"] != false => {}
			"SAAScanComplete" => {}
			_ => return,
		}
		if !self.eligible.contains_key(&id) || fresh.is_none() {
			return;
		}
		let Some(item) = update.observations.first_mut() else {
			return;
		};
		let Some(speech) = &mut item.speech else {
			return;
		};
		if !self.reminded.insert((id, landing)) {
			return;
		}
		self.pending.remove(&id);
		self.announced.insert(id);
		let suffix = if landing {
			" First-footfall opportunity. Disembark to try for it."
		} else {
			" First-footfall opportunity."
		};
		item.display.push_str(suffix);
		speech.text.push_str(suffix);
		for body in [&mut item.body, &mut speech.body].into_iter().flatten() {
			body.followup.push_str(suffix);
		}
		let key = format!("footfall:{}", event.id);
		self.active.insert(key.clone(), BTreeSet::from([id]));
		speech.eligibility_key = Some(key);
		speech.priority = true;
	}
}

fn count(n: usize) -> String {
	if n == 1 {
		"one first-footfall opportunity".into()
	} else {
		format!("{n} first-footfall opportunities")
	}
}

fn summary(names: &[String], spoken: bool) -> String {
	let names_to_read = names
		.iter()
		.take(6)
		.map(|name| {
			if spoken {
				edd_event_narration::spoken_label(name)
			} else {
				name.clone()
			}
		})
		.collect::<Vec<_>>();
	let mut text = format!("{}.", count(names.len()));
	if names.len() == 1 {
		text = "First-footfall opportunity.".into();
	}
	let mut remaining = names.len();
	for name in names_to_read {
		if text.len() + name.len() > 350 {
			break;
		}
		let _ = write!(text, " {name}.");
		remaining -= 1;
	}
	if remaining > 0 {
		let _ = write!(text, " And {remaining} more.");
	}
	text
}

fn alert(id: String, display: String, text: String, at: u64, age: u64) -> Observation {
	Observation {
		kind: "FirstFootfall".into(),
		display,
		body: None,
		suppression: None,
		speech: Some(Utterance {
			eligibility_key: Some(id.clone()),
			id,
			text,
			observed_at_unix: at,
			expires_at: at.saturating_add(age),
			priority: true,
			body: None,
		}),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Command, Config, Policy, RecentIds};
	use edd_events::{STREAM_SCHEMA_VERSION, StreamMessage};
	use serde_json::{Value, json};

	fn session(config: Config, cutoff: u64) -> Policy {
		let mut p = Policy::with_seen(config, 100, RecentIds::default());
		p.commands(
			&StreamMessage::Ready {
				schema_version: STREAM_SCHEMA_VERSION,
				live_only: true,
				latest_sequence: cutoff,
			},
			100,
		)
		.unwrap();
		p
	}

	fn frame(topic: &str, sequence: u64, payload: Value) -> StreamMessage {
		StreamMessage::Snapshot {
			snapshot: StateSnapshot {
				topic: topic.into(),
				sequence,
				system_address: Some("42".into()),
				payload,
			},
		}
	}

	fn evidence(sequence: u64) -> StreamMessage {
		frame(
			"exploration",
			sequence,
			json!({"opportunities":[], "footfall":{
				"system_name":"Test", "visit":11, "uninhabited":true, "excluded":[9],
				"candidates":[
					{
						"body_id":5,
						"name":"Test B 5 b",
						"sequence":sequence,
						"observed_at":"1970-01-01T00:01:40Z"
					},
					{
						"body_id":7,
						"name":"Test B 4",
						"sequence":12,
						"observed_at":"1970-01-01T00:01:40Z"
					}
				]
			}}),
		)
	}

	fn event(seq: u64, kind: &str) -> StreamMessage {
		StreamMessage::Event {
			event: JournalEvent {
				id: format!("e{seq}"),
				sequence: seq,
				kind: kind.into(),
				system_address: Some("42".into()),
				replay: false,
				observed_at: Some("1970-01-01T00:01:40Z".into()),
				received_at_unix: 100,
				payload: json!({"event":kind,"StarSystem":"Test","Population":0,"SystemAddress":42,
				"BodyID":5,"BodyName":"Test B 5 b","Body":"Test B 5 b","OnPlanet":true}),
			},
		}
	}

	fn said(commands: &[Command], phrase: &str) -> bool {
		commands
			.iter()
			.any(|c| matches!(c, Command::Speak{text, ..} if text.contains(phrase)))
	}

	#[test]
	fn long_scan_session_speaks_once_and_does_not_replay_on_connection() {
		let mut p = session(Config::default(), 10);
		assert_eq!(
			p.commands(&evidence(13), 100).unwrap(),
			Vec::<Command>::new()
		);
		let flush = frame("footfall_flush", 11, json!({}));
		let batch = p.commands(&flush, 260).unwrap();
		assert!(said(&batch, "2 first-footfall opportunities"));
		assert!(said(&batch, "\"B\" five \"b\""));
		assert_eq!(
			p.commands(&evidence(14), 261).unwrap(),
			Vec::<Command>::new()
		);
		assert_eq!(p.commands(&flush, 265).unwrap(), Vec::<Command>::new());
		for (config, cutoff, now) in [
			(Config::default(), 13, 100),
			(Config::default(), 10, 300),
			(
				Config {
					no_footfall: true,
					..Config::default()
				},
				10,
				100,
			),
			(
				Config {
					no_exploration: true,
					..Config::default()
				},
				10,
				100,
			),
		] {
			let mut p = session(config, cutoff);
			p.commands(&evidence(13), now).unwrap();
			assert_eq!(p.commands(&flush, now).unwrap(), Vec::<Command>::new());
		}
	}

	#[test]
	fn public_count_requires_live_arrival_and_walks_cancel_reminders() {
		let mut p = session(Config::default(), 10);
		p.commands(&event(11, "FSDJump"), 100).unwrap();
		p.commands(&evidence(13), 100).unwrap();
		let public = frame(
			"footfall_public",
			11,
			json!([[5, true], [7, false], [9, true]]),
		);
		assert!(said(
			&p.commands(&public, 101).unwrap(),
			"one first-footfall"
		));
		assert_eq!(p.commands(&public, 101).unwrap(), Vec::<Command>::new());
		let dss = p.commands(&event(14, "SAAScanComplete"), 101).unwrap();
		assert!(said(&dss, "First-footfall opportunity"));
		let landing = p.commands(&event(15, "Touchdown"), 102).unwrap();
		assert!(said(&landing, "Disembark"));
		let walked = p.commands(&event(16, "Disembark"), 103).unwrap();
		assert!(
			walked
				.iter()
				.any(|c| matches!(c, Command::Retract{id} if id=="e15"))
		);
		p.commands(&evidence(17), 104).unwrap();
		assert!(!said(
			&p.commands(&frame("footfall_flush", 11, json!({})), 105)
				.unwrap(),
			"footfall"
		));
	}
}
