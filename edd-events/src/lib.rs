//! Passes new journal events and state from the API server to programs that are listening now.
//!
//! The API server stores each journal record of a commander in the archive first. After that it
//! gives the events of the record to a [`Hub`], which hands them to every subscriber. The hub keeps
//! its data in memory only. The stored journal stays the authority. A client that missed something
//! reads its state again through the API.
//!
//! There is one hub for each commander. It has only what comes from that commander's own journal,
//! and no reports from EDDN. The events are private data of the commander, so the server checks
//! who is asking before it subscribes them.
//!
//! # Terms
//!
//! - The **sequence** is the number that the server gave to a journal record when it stored it.
//!   Higher numbers were stored later. The numbers that arrive can have jumps, for example
//!   because of the chosen event types.
//! - An **event** ([`JournalEvent`]) is something that happened. Each subscriber has a queue
//!   for events.
//! - A **snapshot** ([`StateSnapshot`]) describes a state as it is now. A newer snapshot
//!   replaces an older one that has not been read yet.
//! - The **window** is the hub's memory of recent events. It holds at most 256 events and 1 MiB.
//!
//! # The way of an event
//!
//! 1. The server creates the hub with [`Hub::new`] and the last sequence it has stored.
//! 2. It calls [`Hub::publish_record`] with the events of a new journal record, and
//!    [`Hub::snapshot`] when the state has changed. Neither call waits for a subscriber.
//! 3. The hub puts the event into the window and into the queue of each subscriber that asked
//!    for its type.
//! 4. The subscriber takes messages with [`Subscription::recv`], and the server sends them on,
//!    for example as server-sent events or over a WebSocket.
//!
//! # What a client has to do
//!
//! A client that must not miss anything does this after each connection:
//!
//! 1. It connects to `GET /v1/commander/events` for server-sent events with the name `edda`, or
//!    to `/v1/commander/events/ws` for a WebSocket. Each message is a [`StreamMessage`] as JSON.
//! 2. It waits for [`StreamMessage::Ready`], which is always the first message, and checks the
//!    version in it. The current snapshot follows, if there is one, and then what happens from
//!    now on. The stream does not repeat old events.
//! 3. It reads `GET /v1/commander/events/recent?after=41`, where 41 is its cursor (see below). The
//!    answer is a [`RecentPage`]. While [`has_more`](RecentPage::has_more) is `true`, it reads
//!    again after [`next_after`](RecentPage::next_after).
//! 4. If one of these pages has a [`gap`](RecentPage::gap), events can be missing. It reads the
//!    state that it needs again, for example from `/v1/commander/context` and
//!    `/v1/commander/opportunities`.
//! 5. It handles the events of the pages, and then those of the stream. It skips an event whose
//!    [`id`](JournalEvent::id) it has already handled.
//!
//! Connecting first and reading second leaves no hole between the two.
//!
//! After [`StreamMessage::Lagged`] the client does steps 3 to 5 again, on the same connection. A
//! client that needs only the current state, such as a voice, can connect again instead. The
//! same steps cover a restart of the server: the window is then empty, and the page has a gap if
//! the client missed a record.
//!
//! ## The cursor
//!
//! The cursor is the last sequence of which the client has handled all events. The hub does not
//! remember it, so the client has to.
//!
//! - A client that starts for the first time has no cursor. It reads the page without `after`,
//!   and [`next_after`](RecentPage::next_after) of this page is its first cursor.
//! - Do not use the sequence of a snapshot or of `Ready`. A snapshot can overtake events that
//!   still wait in the queue.
//! - After `Lagged`, use the cursor from before the last event that arrived ahead of this message.
//!   The dropped events can be older or newer than the events around the message, so a later
//!   sequence could step over them.
//! - Several events can share a sequence. If the connection broke in the middle of sequence 42,
//!   ask for everything after 41. Some events then come twice, and the client skips them by their
//!   `id`. With 42 the others would be missing, and the page would not show a gap.
//!
//! ## Parameters of the routes
//!
//! All these routes need the reader's bearer token. The dashboard has routes of its own, such
//! as `/v1/dashboard/events`, with the dashboard's rules for who may use them.
//!
//! - `types`: event types separated by commas, at most 64. Without it, all types arrive. Use the
//!   same value for the stream and for the page.
//! - `commander`: the commander's ID, needed only if the server has several.
//! - `after` and `limit`: only for `recent`. The limit is 1 to 100, and 50 if it is left out.
//!
//! The stream sends a sign of life every 15 seconds: a comment, or a ping on a WebSocket. It
//! refuses the header `Last-Event-ID` with status 400, because it cannot replay. With too many
//! subscribers the status is 429. On a WebSocket the client can change its types with
//! `{"type":"subscribe","v":1,"types":["Docked"]}`.
//!
//! # Example
//!
//! ```
//! use edd_events::{DEFAULT_QUEUE_CAPACITY, Hub, HubError, JournalEvent, StreamMessage};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), HubError> {
//! // Record 41 was the last one stored when the server started.
//! let hub = Hub::new(41);
//! let mut docked = hub.subscribe(vec!["Docked".into()], DEFAULT_QUEUE_CAPACITY)?;
//! assert!(matches!(
//!     docked.recv().await,
//!     Some(StreamMessage::Ready { latest_sequence: 41, .. })
//! ));
//!
//! hub.publish(JournalEvent {
//!     id: "example-42".into(),
//!     sequence: 42,
//!     kind: "Docked".into(),
//!     observed_at: Some("2026-01-01T12:00:00Z".into()),
//!     received_at_unix: 0,
//!     system_address: Some("10477373803".into()),
//!     payload: serde_json::json!({"event": "Docked", "StationName": "Example Port"}),
//!     replay: false,
//! });
//! let Some(StreamMessage::Event { event }) = docked.recv().await else {
//!     panic!("the hub delivers the event");
//! };
//! assert_eq!(event.sequence, 42);
//!
//! // Another client saw record 41 last and was away when record 42 came.
//! let page = hub.recent_page(Some(41), &[], 50)?;
//! assert_eq!(page.frames.len(), 1);
//! assert!(page.gap.is_none());
//! assert_eq!(page.next_after, 42);
//! # Ok(())
//! # }
//! ```
//!
//! # What it does not do
//!
//! The crate opens no connection and stores nothing on disk. The HTTP routes are in
//! `edd-ingest-api`, and `edd-events-client` is a command-line client for them.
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

/// The version of the messages in the stream, sent in [`StreamMessage::Ready`].
///
/// A client that does not know the version cannot read the stream. It should end the connection.
pub const STREAM_SCHEMA_VERSION: u32 = 1;
/// The size limit of one message in the stream, in bytes: 1 MiB.
///
/// The hub keeps 1 KiB of it free for the transport. It does not deliver an event or a snapshot
/// whose JSON message is larger than the rest.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
/// A queue length for [`Hub::subscribe`] that suits an ordinary client, in events.
pub const DEFAULT_QUEUE_CAPACITY: usize = 16;
/// The largest number of subscriptions that one [`Hub`] has at the same time.
pub const MAX_SUBSCRIBERS: usize = 8;

/// Whether a text can be the name of an event type.
///
/// A name has 1 to 64 ASCII letters, digits and underscores. The function does not check whether
/// such an event exists.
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

/// One event of a commander, as subscribers receive it.
///
/// It is an event from the game's journal, or an event that the server derived from the journal.
/// An example of a derived event is `ExplorationOpportunity`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEvent {
	/// Identifies the event, so that a client can recognize one that it has already handled.
	///
	/// The events derived from one journal record have different ids.
	pub id: String,
	/// The number of the stored journal record that the event comes from.
	///
	/// A derived event has the sequence of the record that caused it, so several events can share
	/// one.
	pub sequence: u64,
	/// The type of the event. For a journal event it is the name that the game uses, for example
	/// `Docked`.
	pub kind: String,
	/// When it happened by the clock of the game, in UTC, as the journal has it.
	///
	/// `None` if the record has no time.
	pub observed_at: Option<String>,
	/// When the server received the journal record, by its own clock, in seconds since 1970.
	pub received_at_unix: u64,
	/// The game's number for the star system that the event belongs to, as decimal text.
	///
	/// If the event names no system, the server uses the commander's current system. `None` if that
	/// is not known either. It is text because the number can be too large for JavaScript.
	pub system_address: Option<String>,
	/// The data of the event as a JSON object. For a journal event it is the whole journal line.
	///
	/// It is private to the commander. Do not store it with data that others can see.
	pub payload: Value,
	/// Whether the event is old and is only being processed again.
	///
	/// [`Hub::publish`] ignores such events, so subscribers see `false` here.
	pub replay: bool,
}

/// A state as it was after one journal record, which replaces the snapshot before it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshot {
	/// What the snapshot describes, for example `exploration`.
	///
	/// The hub keeps only one snapshot, whatever its topic is. The API server gives it only
	/// `exploration`. In a stream of server-sent events for the event type `FootfallContext`, the
	/// server itself adds snapshots with the topics `footfall_public` and `footfall_flush`.
	pub topic: String,
	/// The last journal record that the state takes into account.
	pub sequence: u64,
	/// The commander's current system, as in [`JournalEvent::system_address`].
	pub system_address: Option<String>,
	/// The state as JSON. Its fields depend on the [`topic`](Self::topic), and it is private to the
	/// commander.
	///
	/// A state that is too large to send arrives without its content. The payload is then
	/// `{"opportunities": [], "truncated": true, "unavailable": "snapshot_size_limit"}`.
	pub payload: Value,
}

/// A message to a subscriber.
///
/// In JSON the field `type` names the variant: `ready`, `event`, `snapshot` or `lagged`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamMessage {
	/// The first message of a subscription: from now on the subscriber gets what is published.
	Ready {
		/// The version of the messages. The hub sends [`STREAM_SCHEMA_VERSION`].
		schema_version: u32,
		/// Is `true` in messages from a hub: the stream does not repeat earlier events.
		live_only: bool,
		/// The newest sequence that the hub knew when the subscription started.
		///
		/// If the client handled an earlier sequence last, it may have missed events. It can read them
		/// with [`Hub::recent_page`].
		latest_sequence: u64,
	},
	/// Something happened.
	Event {
		/// The event.
		event: JournalEvent,
	},
	/// The state has changed, or this is the current state at the start of a subscription.
	///
	/// Subscribers get snapshots whatever event types they chose. A snapshot can arrive before
	/// events that were published earlier and still wait in the queue.
	Snapshot {
		/// The new state.
		snapshot: StateSnapshot,
	},
	/// Messages for this subscriber were dropped because its queue was full or they were too large.
	///
	/// The message comes before the events that still wait in the queue. The dropped events can
	/// therefore be newer than events that arrive after this message.
	Lagged {
		/// How many messages were dropped since the last `Lagged` message.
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

/// Takes the events of one commander and hands them to the current subscribers.
///
/// A clone refers to the same hub. See the [crate page](crate) for the way of an event.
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
	/// Creates a hub without subscribers and with an empty window.
	///
	/// `latest_sequence` is the last journal record that was stored before the hub existed. It is
	/// what [`StreamMessage::Ready`] reports until something new is published. [`Hub::recent_page`]
	/// reports a gap for a reader that stopped before it.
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

	/// Gives one event to the subscribers that asked for its type, without waiting for them.
	///
	/// If the queue of a subscriber is full, the event is dropped for that subscriber, who gets
	/// [`StreamMessage::Lagged`].
	///
	/// Returns `false` if the event could not go to anyone: it is marked as a
	/// [replay](JournalEvent::replay), it is larger than [`MAX_FRAME_BYTES`] allows, or the hub is
	/// unavailable. `true` does not mean that a subscriber received it.
	///
	/// An event that is too large is not in the window either. Its subscribers get `Lagged`, and a
	/// [page](Self::recent_page) from an earlier sequence reports a gap.
	#[expect(
		clippy::must_use_candidate,
		reason = "Public API used by edd-ingest-api for best-effort event delivery"
	)]
	pub fn publish(&self, event: JournalEvent) -> bool {
		self.0.lock().is_ok_and(|mut state| state.publish(event))
	}

	/// Publishes all events of one journal record together.
	///
	/// A reader of [`Hub::recent_page`] sees all of them or none. Returns for each event, in the
	/// same order, what [`Hub::publish`] would return.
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

	/// Reads about `limit` recent events from the window, starting after a sequence if one is given.
	///
	/// Without `after` the page has the newest events. An empty list of `types` means all types.
	/// Events with the same sequence stay together on one page, so a page can have a few more or
	/// fewer events than `limit`.
	///
	/// To read on, call it again with [`RecentPage::next_after`] while [`RecentPage::has_more`] is
	/// `true`. The names in `types` are not checked, and a name that does not occur finds nothing.
	///
	/// # Errors
	/// Returns [`HubError::Unavailable`] if the hub cannot be used anymore.
	pub fn recent_page(
		&self,
		after: Option<u64>,
		types: &[String],
		limit: usize,
	) -> Result<RecentPage, HubError> {
		let state = self.0.lock().map_err(|_poisoned| HubError::Unavailable)?;
		Ok(state.recent.page(after, types, limit))
	}

	/// Replaces the current state and sends it to all subscribers, whatever event types they chose.
	///
	/// Snapshots do not use the queue for events, so a full queue does not delay them. A subscriber
	/// that has not read the previous snapshot yet gets only the new one. The hub keeps the snapshot
	/// for later subscribers.
	///
	/// Returns `false` if the hub is unavailable or the snapshot is too large to send. In the second
	/// case the subscribers get a snapshot without content, described at
	/// [`StateSnapshot::payload`], and [`StreamMessage::Lagged`].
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
	/// An empty list means all types. The names are the values of [`JournalEvent::kind`]. The
	/// capacity is 1 to 32, and [`DEFAULT_QUEUE_CAPACITY`] suits an ordinary client.
	///
	/// Drop the [`Subscription`] to end it.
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

	/// Changes the event types of a subscription, which then starts again.
	///
	/// Waiting events are discarded without a [`StreamMessage::Lagged`], so the client has to catch
	/// up as after a new connection. The next message is a new [`StreamMessage::Ready`]. The
	/// subscription keeps its place, so this works even if the hub has no free one.
	///
	/// # Errors
	/// Returns an error if the event types are invalid, the subscription does not belong to this
	/// hub, or the hub is unavailable. The old subscription then stays as it was.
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

/// The receiving end of a subscription, made by [`Hub::subscribe`].
///
/// Dropping it ends the subscription.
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
	/// Waits for the next message.
	///
	/// The first one is [`StreamMessage::Ready`]. The current snapshot follows, if there is one.
	/// After that, a notice about dropped messages comes before a new snapshot, and a new snapshot
	/// comes before waiting events.
	///
	/// Returns `None` once the hub no longer exists, even if events were still waiting.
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
