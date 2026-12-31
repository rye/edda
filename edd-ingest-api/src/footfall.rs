//! Extra snapshots only for voice subscribers. Neither companion changes nor
//! public reads enter the journal queue, advance its cursor or delay uploads.
use crate::database::GalaxyReader;
use edd_events::{StateSnapshot, StreamMessage, Subscription};
use edd_exploration::FootfallReport;
use edd_galaxy_model::address::SystemAddress;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::watch, time::Instant};

#[derive(Clone)]
pub(crate) struct Sources {
	galaxy: Option<GalaxyReader>,
	focus: watch::Sender<Option<(i64, bool)>>,
}

impl Sources {
	pub(crate) fn new(galaxy: Option<GalaxyReader>) -> Self {
		Self {
			galaxy,
			focus: watch::channel(None).0,
		}
	}

	#[cfg(test)]
	pub(crate) fn is_scanning(&self) -> bool {
		self.focus.borrow().is_some_and(|(_, scanning)| scanning)
	}

	pub(crate) fn observe(&self, content: &str) {
		let Ok(status) = serde_json::from_str::<Value>(content) else {
			return;
		};
		let (Some(mode), Some(at)) = (status["GuiFocus"].as_u64(), status["timestamp"].as_str())
		else {
			return;
		};
		let Ok(at) = chrono::DateTime::parse_from_rfc3339(at) else {
			return;
		};
		let at = at.timestamp();
		if status["event"] != "Status"
			|| !(-5..=120).contains(&(i64::try_from(crate::now()).unwrap_or_default() - at))
		{
			return;
		}
		self.focus.send_if_modified(|last| {
			if last.is_some_and(|(prev, _)| prev > at) {
				return false;
			}
			let changed = last.is_none_or(|(_, was)| was != (mode == 9));
			*last = Some((at, mode == 9));
			changed
		});
	}
}

pub(crate) struct Stream {
	events: Subscription,
	voice: Option<Voice>,
}

struct Voice {
	sources: Sources,
	focus: watch::Receiver<Option<(i64, bool)>>,
	visit: Option<(String, u64)>,
	lookup: Option<BoxFuture<'static, Option<StateSnapshot>>>,
	flush: Option<Instant>,
	last_candidate: u64,
}

impl Stream {
	pub(crate) fn new(events: Subscription, sources: Option<Sources>) -> Self {
		Self {
			events,
			voice: sources.map(|sources| Voice {
				focus: sources.focus.subscribe(),
				sources,
				visit: None,
				lookup: None,
				flush: None,
				last_candidate: 0,
			}),
		}
	}

	pub(crate) async fn recv(&mut self) -> Option<StreamMessage> {
		let Some(voice) = &mut self.voice else {
			return self.events.recv().await;
		};
		loop {
			tokio::select! {
				biased;
				frame = self.events.recv() => {
					let frame = frame?;
					voice.observe(&frame);
					return Some(frame);
				}
				Ok(()) = voice.focus.changed() => {
					if voice.flush.is_some() { voice.schedule(true); }
				}
				result = async { voice.lookup.as_mut()?.await }, if voice.lookup.is_some() => {
					voice.lookup = None;
					if let Some(snapshot) = result { return Some(StreamMessage::Snapshot { snapshot }); }
				}
				() = tokio::time::sleep_until(voice.flush.unwrap_or_else(Instant::now)), if voice.flush.is_some() => {
					voice.flush = None;
					if let Some((system, visit)) = &voice.visit {
						return Some(StreamMessage::Snapshot { snapshot: StateSnapshot {
							topic: "footfall_flush".into(), sequence: *visit, system_address: Some(system.clone()),
							payload: json!({}),
						}});
					}
				}
			}
		}
	}
}

impl Voice {
	fn schedule(&mut self, finished: bool) {
		// A pause between two FSS scans is not an exit. If the companion
		// stops updating, eventually release a held batch.
		let delay = match *self.focus.borrow_and_update() {
			Some((at, true)) if i64::try_from(crate::now()).unwrap_or_default() - at < 600 => 600,
			_ if finished => 1,
			_ => 12,
		};
		self.flush = Some(Instant::now() + Duration::from_secs(delay));
	}

	fn observe(&mut self, frame: &StreamMessage) {
		match frame {
			StreamMessage::Ready {
				latest_sequence, ..
			} => self.last_candidate = *latest_sequence,
			StreamMessage::Snapshot { snapshot } if snapshot.topic == "exploration" => {
				let report = FootfallReport::deserialize(&snapshot.payload["footfall"]).ok();
				let visit = report.as_ref().map(|report| report.visit);
				let visit = snapshot.system_address.clone().zip(visit);
				if self.visit != visit {
					self.flush = None;
					self.lookup = None;
					self.visit.clone_from(&visit);
					if report.as_ref().is_some_and(|report| report.uninhabited)
						&& let Some((system, seq)) = visit
						&& let Some(galaxy) = self.sources.galaxy.clone()
					{
						self.lookup = Some(Box::pin(public(galaxy, system, seq)));
					}
				}
				// A database tick can publish the Scan event before the
				// corresponding projection. Re-arm if the timer already fired
				// or a first snapshot for a new visit just reset it.
				for body in report.into_iter().flat_map(|report| report.candidates) {
					if body.sequence > self.last_candidate {
						self.last_candidate = body.sequence;
						if self.flush.is_none() {
							self.schedule(false);
						}
					}
				}
			}
			StreamMessage::Event { event } if event.kind == "Scan" => self.schedule(false),
			StreamMessage::Event { event } if event.kind == "FSSAllBodiesFound" => {
				self.schedule(true);
			}
			_ => {}
		}
	}
}

async fn public(galaxy: GalaxyReader, system: String, visit: u64) -> Option<StateSnapshot> {
	let address = SystemAddress::new(system.parse().ok()?)?;
	let rows = tokio::time::timeout(Duration::from_secs(3), async {
		let mut db = galaxy.connect().await.ok()??;
		edd_galaxy_search::footfall_reports(&mut db, address)
			.await
			.ok()
	})
	.await
	.ok()??;
	Some(StateSnapshot {
		topic: "footfall_public".into(),
		sequence: visit,
		system_address: Some(system),
		payload: json!(rows),
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_announcements::{Command, Config, Policy, RecentIds};
	use edd_events::{Hub, JournalEvent};

	#[tokio::test]
	async fn leaving_fss_releases_a_batch_without_another_journal_event() {
		let now = crate::now();
		let at = chrono::DateTime::from_timestamp(i64::try_from(now).unwrap(), 0)
			.unwrap()
			.to_rfc3339();
		let sources = Sources::new(None);
		let status = |focus| json!({"event":"Status","GuiFocus":focus,"timestamp":at}).to_string();
		sources.observe(&status(9));
		let hub = Hub::new(10);
		let mut stream = Stream::new(hub.subscribe(vec![], 16).unwrap(), Some(sources.clone()));
		let mut policy = Policy::with_seen(Config::default(), now, RecentIds::default());
		policy.commands(&stream.recv().await.unwrap(), now).unwrap();
		for (sequence, kind) in [(12, "Scan"), (13, "FSSAllBodiesFound")] {
			assert!(hub.publish(JournalEvent {
				id: sequence.to_string(),
				sequence,
				kind: kind.into(),
				system_address: Some("42".into()),
				replay: false,
				observed_at: Some(at.clone()),
				received_at_unix: now,
				payload: json!({"event":kind}),
			}));
			let commands = policy.commands(&stream.recv().await.unwrap(), now).unwrap();
			assert!(
				!commands
					.iter()
					.any(|c| matches!(c, Command::Speak{text, ..} if text.contains("footfall")))
			);
		}
		assert!(hub.snapshot(StateSnapshot {
			topic: "exploration".into(),
			sequence: 12,
			system_address: Some("42".into()),
			payload: json!({"opportunities":[], "footfall":{
				"system_name":"Test", "visit":11, "uninhabited":true, "excluded":[],
				"candidates":[{"body_id":5,"name":"Test B 5 b","sequence":12,"observed_at":at}]
			}}),
		}));
		policy.commands(&stream.recv().await.unwrap(), now).unwrap();
		sources.observe(r#"{"event":"Status","GuiFocus":0,"timestamp":"2000-01-01T00:00:00Z"}"#);
		assert!(
			stream.voice.as_ref().unwrap().flush.unwrap()
				> Instant::now() + Duration::from_secs(60)
		);
		sources.observe(&status(0));
		let flush = tokio::time::timeout(Duration::from_secs(3), stream.recv())
			.await
			.unwrap()
			.unwrap();
		let commands = policy.commands(&flush, now + 1).unwrap();
		assert!(commands.iter().any(
			|c| matches!(c, Command::Speak{text, ..} if text.contains("First-footfall opportunity"))
		));
		assert_eq!(
			policy.commands(&flush, now + 1).unwrap(),
			Vec::<Command>::new()
		);
	}
}
