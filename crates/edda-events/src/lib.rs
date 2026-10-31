//! Private, live-only event fanout. The durable journal remains the replay authority.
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
    subscribers: Vec<Subscriber>,
}

#[derive(Clone)]
pub struct Hub(Arc<Mutex<State>>);

fn fits(message: &StreamMessage) -> bool {
    serde_json::to_vec(message).is_ok_and(|v| v.len() <= MAX_FRAME_BYTES - 1024)
}

impl Hub {
    pub fn new(latest_sequence: u64) -> Self {
        Self(Arc::new(Mutex::new(State {
            latest_sequence,
            latest_snapshot: None,
            subscribers: Vec::new(),
        })))
    }

    /// Never waits on a subscriber. A slow subscriber gets an explicit lag notice.
    pub fn publish(&self, event: JournalEvent) -> bool {
        if event.replay {
            return false;
        }
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        state.latest_sequence = state.latest_sequence.max(event.sequence);
        state.subscribers.retain(|s| !s.events.is_closed());
        let valid = fits(&StreamMessage::Event {
            event: event.clone(),
        });
        let event = Arc::new(event);
        for subscriber in &state.subscribers {
            if !subscriber.types.is_empty() && !subscriber.types.contains(&event.kind) {
                continue;
            }
            if !valid || subscriber.events.try_send(event.clone()).is_err() {
                subscriber.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        valid
    }

    /// A separate replacement channel prevents a full event queue hiding a jump/DSS update.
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

    pub fn subscribe(
        &self,
        types: Vec<String>,
        capacity: usize,
    ) -> Result<Subscription, &'static str> {
        if types.len() > 64
            || types.iter().any(|t| {
                t.is_empty()
                    || t.len() > 64
                    || !t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
        {
            return Err("invalid_event_types");
        }
        if !(1..=32).contains(&capacity) {
            return Err("invalid_queue_capacity");
        }
        let mut state = self.0.lock().map_err(|_| "event_hub_unavailable")?;
        state.subscribers.retain(|s| !s.events.is_closed());
        if state.subscribers.len() >= MAX_SUBSCRIBERS {
            return Err("too_many_subscribers");
        }
        let (sender, events) = mpsc::channel(capacity);
        let (snapshots, snapshot_rx) = watch::channel(state.latest_snapshot.clone());
        let dropped = Arc::new(AtomicU64::new(0));
        state.subscribers.push(Subscriber {
            types: types.into_iter().collect(),
            events: sender,
            snapshots,
            dropped: dropped.clone(),
        });
        Ok(Subscription {
            ready: Some(StreamMessage::Ready {
                schema_version: STREAM_SCHEMA_VERSION,
                live_only: true,
                latest_sequence: state.latest_sequence,
            }),
            initial_snapshot: true,
            events,
            snapshots: snapshot_rx,
            dropped,
        })
    }
}

pub struct Subscription {
    ready: Option<StreamMessage>,
    initial_snapshot: bool,
    events: mpsc::Receiver<Arc<JournalEvent>>,
    snapshots: watch::Receiver<Option<StateSnapshot>>,
    dropped: Arc<AtomicU64>,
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
        assert!(hub.subscribe(vec!["bad,name".into()], 1).is_err());
        let subscriptions = (0..MAX_SUBSCRIBERS)
            .map(|_| hub.subscribe(vec![], 1).unwrap())
            .collect::<Vec<_>>();
        assert!(hub.subscribe(vec![], 1).is_err());
        drop(subscriptions);
        assert!(hub.subscribe(vec![], 1).is_ok());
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
