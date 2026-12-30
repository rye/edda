//! Private, live-only event fanout. The durable journal remains the replay authority.
mod error;
mod recent;
pub use error::HubError;
pub use recent::{Gap, RecentPage, RingStatus};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
	collections::BTreeSet,
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, Ordering},
	},
};
use tokio::sync::{mpsc, watch};

pub const STREAM_SCHEMA_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const DEFAULT_QUEUE_CAPACITY: usize = 16;
pub const MAX_SUBSCRIBERS: usize = 8;

#[must_use]
pub fn valid_event_type(kind: &str) -> bool {
	!kind.is_empty()
		&& kind.len() <= 64
		&& kind
			.bytes()
			.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn validate_types(types: &[String]) -> Result<(), HubError> {
	if types.len() > 64 || types.iter().any(|kind| !valid_event_type(kind)) {
		return Err(HubError::InvalidEventTypes);
	}
	Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEvent {
	pub id: String,
	pub sequence: u64,
	pub kind: String,
	pub observed_at: Option<String>,
	pub received_at_unix: u64,
	pub system_address: Option<String>,
	/// Private selected journal fields, never public catalog observations.
	pub payload: Value,
	pub replay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshot {
	pub topic: String,
	pub sequence: u64,
	pub system_address: Option<String>,
	pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamMessage {
	Ready {
		schema_version: u32,
		live_only: bool,
		latest_sequence: u64,
	},
	Event {
		event: JournalEvent,
	},
	Snapshot {
		snapshot: StateSnapshot,
	},
	Lagged {
		dropped: u64,
	},
}

struct Subscriber {
	types: BTreeSet<String>,
	events: mpsc::Sender<Arc<JournalEvent>>,
	snapshots: watch::Sender<Option<StateSnapshot>>,
	dropped: Arc<AtomicU64>,
}
struct State {
	latest_sequence: u64,
	latest_snapshot: Option<StateSnapshot>,
	recent: recent::RecentEvents,
	subscribers: Vec<Subscriber>,
}

#[derive(Clone)]
pub struct Hub(Arc<Mutex<State>>);

impl std::fmt::Debug for Hub {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Hub").finish_non_exhaustive()
	}
}

fn fits(message: &StreamMessage) -> bool {
	serde_json::to_vec(message).is_ok_and(|v| v.len() <= MAX_FRAME_BYTES - 1024)
}

impl Hub {
	#[must_use]
	pub fn new(latest_sequence: u64) -> Self {
		Self::with_recent_capacity(
			latest_sequence,
			recent::CAPACITY_FRAMES,
			recent::CAPACITY_BYTES,
		)
	}

	fn with_recent_capacity(
		latest_sequence: u64,
		capacity_frames: usize,
		capacity_bytes: usize,
	) -> Self {
		Self(Arc::new(Mutex::new(State {
			latest_sequence,
			latest_snapshot: None,
			recent: recent::RecentEvents::new(latest_sequence, capacity_frames, capacity_bytes),
			subscribers: Vec::new(),
		})))
	}

	/// Never waits on a subscriber. A slow subscriber gets an explicit lag notice.
	#[expect(
		clippy::must_use_candidate,
		reason = "Public API used by edd-ingest-api for best-effort event delivery"
	)]
	pub fn publish(&self, event: JournalEvent) -> bool {
		self.0.lock().is_ok_and(|mut state| state.publish(event))
	}

	/// Publish all frames from one journal record atomically for recent readers.
	/// Returns the live delivery eligibility of each frame in input order.
	#[expect(
		clippy::must_use_candidate,
		reason = "publication can be best effort and delivery flags are optional"
	)]
	pub fn publish_record(&self, events: Vec<JournalEvent>) -> Vec<bool> {
		let Ok(mut state) = self.0.lock() else {
			return vec![false; events.len()];
		};
		events
			.into_iter()
			.map(|event| state.publish(event))
			.collect()
	}

	/// Reads about `limit` recent events of some types, after a sequence if one is given.
	///
	/// Events with the same sequence stay together, so there can be more.
	///
	/// # Errors
	/// Returns an error when the event hub is unavailable.
	pub fn recent_page(
		&self,
		after: Option<u64>,
		types: &[String],
		limit: usize,
	) -> Result<RecentPage, HubError> {
		let state = self.0.lock().map_err(|_poisoned| HubError::Unavailable)?;
		Ok(state.recent.page(after, types, limit))
	}

	/// A separate replacement channel prevents a full event queue hiding a jump/DSS update.
	#[expect(
		clippy::must_use_candidate,
		reason = "Public API used by edd-ingest-api for best-effort event delivery"
	)]
	pub fn snapshot(&self, snapshot: StateSnapshot) -> bool {
		let Ok(mut state) = self.0.lock() else {
			return false;
		};
		state.latest_sequence = state.latest_sequence.max(snapshot.sequence);
		if !fits(&StreamMessage::Snapshot {
			snapshot: snapshot.clone(),
		}) {
			// Supersede old eligibility even when the new state is too large.
			let invalidated = StateSnapshot {
				topic: snapshot.topic,
				sequence: snapshot.sequence,
				system_address: snapshot.system_address,
				payload: serde_json::json!({"opportunities":[],"truncated":true,"unavailable":"snapshot_size_limit"}),
			};
			state.latest_snapshot = Some(invalidated.clone());
			for subscriber in &state.subscribers {
				subscriber.snapshots.send_replace(Some(invalidated.clone()));
				subscriber.dropped.fetch_add(1, Ordering::Relaxed);
			}
			return false;
		}
		state.latest_snapshot = Some(snapshot.clone());
		state.subscribers.retain(|s| !s.events.is_closed());
		for subscriber in &state.subscribers {
			subscriber.snapshots.send_replace(Some(snapshot.clone()));
		}
		true
	}

	/// Subscribes to events of some types, with a queue for `capacity` of them.
	///
	/// # Errors
	///
	/// Returns an error if the event types or queue capacity are invalid, there are too
	/// many subscribers, or the hub is unavailable.
	pub fn subscribe(&self, types: Vec<String>, capacity: usize) -> Result<Subscription, HubError> {
		validate_types(&types)?;
		if !(1..=32).contains(&capacity) {
			return Err(HubError::InvalidQueueCapacity);
		}
		let mut state = self.0.lock().map_err(|_poisoned| HubError::Unavailable)?;
		state.subscribers.retain(|s| !s.events.is_closed());
		if state.subscribers.len() >= MAX_SUBSCRIBERS {
			return Err(HubError::TooManySubscribers);
		}
		let (subscriber, subscription) = state.subscription(types, capacity);
		state.subscribers.push(subscriber);
		Ok(subscription)
	}

	/// Start a fresh live subscription in the same slot. Discard the old queue
	/// and sample the watermark atomically with respect to publication.
	///
	/// # Errors
	/// Returns an error if the event types are invalid or the hub or subscription is unavailable.
	pub fn replace_subscription(
		&self,
		subscription: &mut Subscription,
		types: Vec<String>,
	) -> Result<(), HubError> {
		validate_types(&types)?;
		let mut state = self.0.lock().map_err(|_poisoned| HubError::Unavailable)?;
		let slot = state
			.subscribers
			.iter()
			.position(|entry| Arc::ptr_eq(&entry.dropped, &subscription.dropped))
			.ok_or(HubError::SubscriptionUnavailable)?;
		let (sender, receiver) = state.subscription(types, subscription.events.max_capacity());
		state.subscribers[slot] = sender;
		*subscription = receiver;
		Ok(())
	}
}

impl State {
	fn subscription(&self, types: Vec<String>, capacity: usize) -> (Subscriber, Subscription) {
		let (sender, events) = mpsc::channel(capacity);
		let (snapshots, snapshot_rx) = watch::channel(self.latest_snapshot.clone());
		let dropped = Arc::new(AtomicU64::new(0));
		let subscriber = Subscriber {
			types: types.into_iter().collect(),
			events: sender,
			snapshots,
			dropped: Arc::clone(&dropped),
		};
		let subscription = Subscription {
			ready: Some(StreamMessage::Ready {
				schema_version: STREAM_SCHEMA_VERSION,
				live_only: true,
				latest_sequence: self.latest_sequence,
			}),
			initial_snapshot: true,
			events,
			snapshots: snapshot_rx,
			dropped,
		};
		(subscriber, subscription)
	}
}

impl State {
	fn publish(&mut self, event: JournalEvent) -> bool {
		if event.replay {
			return false;
		}
		self.latest_sequence = self.latest_sequence.max(event.sequence);
		self.subscribers.retain(|s| !s.events.is_closed());
		let bytes = serde_json::to_vec(&StreamMessage::Event {
			event: event.clone(),
		})
		.ok()
		.map(|encoded| encoded.len())
		.filter(|&bytes| bytes <= MAX_FRAME_BYTES - 1024);
		let event = Arc::new(event);
		self.recent.record(Arc::clone(&event), bytes);
		for subscriber in &self.subscribers {
			if !subscriber.types.is_empty() && !subscriber.types.contains(&event.kind) {
				continue;
			}
			if bytes.is_none() || subscriber.events.try_send(Arc::clone(&event)).is_err() {
				subscriber.dropped.fetch_add(1, Ordering::Relaxed);
			}
		}
		bytes.is_some()
	}
}

pub struct Subscription {
	ready: Option<StreamMessage>,
	initial_snapshot: bool,
	events: mpsc::Receiver<Arc<JournalEvent>>,
	snapshots: watch::Receiver<Option<StateSnapshot>>,
	dropped: Arc<AtomicU64>,
}

impl std::fmt::Debug for Subscription {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Subscription")
			.field("dropped", &self.dropped)
			.finish_non_exhaustive()
	}
}

impl Subscription {
	pub async fn recv(&mut self) -> Option<StreamMessage> {
		if let Some(ready) = self.ready.take() {
			return Some(ready);
		}
		if self.initial_snapshot {
			self.initial_snapshot = false;
			if let Some(snapshot) = self.snapshots.borrow_and_update().clone() {
				return Some(StreamMessage::Snapshot { snapshot });
			}
		}
		loop {
			let dropped = self.dropped.swap(0, Ordering::Relaxed);
			if dropped > 0 {
				return Some(StreamMessage::Lagged { dropped });
			}
			tokio::select! {
				biased;
				changed = self.snapshots.changed() => {
					if changed.is_err() { return None; }
					if let Some(snapshot) = self.snapshots.borrow_and_update().clone() { return Some(StreamMessage::Snapshot { snapshot }); }
				}
				event = self.events.recv() => {
					return event.map(|v| StreamMessage::Event { event: (*v).clone() });
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn event(sequence: u64, kind: &str) -> JournalEvent {
		JournalEvent {
			id: sequence.to_string(),
			sequence,
			kind: kind.into(),
			observed_at: None,
			received_at_unix: 0,
			system_address: None,
			payload: serde_json::json!({"event":kind}),
			replay: false,
		}
	}
	#[tokio::test]
	async fn filters_events_and_reports_backpressure_without_blocking() {
		let hub = Hub::new(10);
		let mut subscriber = hub.subscribe(vec!["Bounty".into()], 1).unwrap();
		assert!(matches!(
			subscriber.recv().await,
			Some(StreamMessage::Ready {
				latest_sequence: 10,
				..
			})
		));
		hub.publish(event(11, "Touchdown"));
		hub.publish(event(12, "Bounty"));
		hub.publish(event(13, "Bounty"));
		assert!(matches!(
			subscriber.recv().await,
			Some(StreamMessage::Lagged { dropped: 1 })
		));
		assert!(matches!(
			subscriber.recv().await,
			Some(StreamMessage::Event {
				event: JournalEvent { sequence: 12, .. }
			})
		));
	}
	#[tokio::test]
	async fn latest_state_supersedes_even_with_a_full_event_queue() {
		let hub = Hub::new(0);
		let mut subscriber = hub.subscribe(vec![], 1).unwrap();
		subscriber.recv().await;
		hub.publish(event(1, "Bounty"));
		for sequence in [2, 3] {
			hub.snapshot(StateSnapshot {
				topic: "exploration".into(),
				sequence,
				system_address: Some(sequence.to_string()),
				payload: serde_json::json!({"opportunities":[]}),
			});
		}
		assert!(matches!(
			subscriber.recv().await,
			Some(StreamMessage::Snapshot {
				snapshot: StateSnapshot { sequence: 3, .. }
			})
		));
		assert!(matches!(
			subscriber.recv().await,
			Some(StreamMessage::Event { .. })
		));
	}
	#[test]
	fn subscriptions_are_bounded_and_bad_filters_fail() {
		let hub = Hub::new(0);
		let refusal = hub.subscribe(vec!["bad,name".into()], 1).unwrap_err();
		assert_eq!(refusal, HubError::InvalidEventTypes);
		let subscriptions = (0..MAX_SUBSCRIBERS)
			.map(|_| hub.subscribe(vec![], 1).unwrap())
			.collect::<Vec<_>>();
		let refusal = hub.subscribe(vec![], 1).unwrap_err();
		assert_eq!(refusal, HubError::TooManySubscribers);
		drop(subscriptions);
		hub.subscribe(vec![], 1).unwrap();
	}

	#[tokio::test]
	async fn replay_is_not_published_and_oversized_state_clears_eligibility() {
		let hub = Hub::new(5);
		let mut subscriber = hub.subscribe(vec![], 1).unwrap();
		subscriber.recv().await;
		let mut historical = event(4, "Bounty");
		historical.replay = true;
		assert!(!hub.publish(historical));
		assert!(!hub.snapshot(StateSnapshot {
			topic: "exploration".into(),
			sequence: 6,
			system_address: None,
			payload: serde_json::json!({"oversized":"x".repeat(MAX_FRAME_BYTES)})
		}));
		let Some(StreamMessage::Snapshot { snapshot }) = subscriber.recv().await else {
			panic!("missing invalidation")
		};
		assert_eq!(snapshot.payload["opportunities"], serde_json::json!([]));
		assert_eq!(snapshot.payload["truncated"], true);
		assert!(matches!(
			subscriber.recv().await,
			Some(StreamMessage::Lagged { dropped: 1 })
		));
	}
}
