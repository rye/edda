//! Bounded journal event window owned by the publishing hub.
use crate::{JournalEvent, StreamMessage};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Arc};

pub(crate) const CAPACITY_FRAMES: usize = 256;
pub(crate) const CAPACITY_BYTES: usize = 1024 * 1024;

/// Recent events from the memory of a [`Hub`](crate::Hub), as [`Hub::recent_page`] returns
/// them.
///
/// [`Hub::recent_page`]: crate::Hub::recent_page
#[derive(Debug, Deserialize, Serialize)]
pub struct RecentPage {
	/// Is `true` in a page from a hub: the live stream itself does not repeat old events.
	pub live_only_stream: bool,
	/// How much the hub holds at the moment, whatever the page asked for.
	pub ring: RingStatus,
	/// The matching events, oldest first. Each one is a [`StreamMessage::Event`].
	pub frames: Vec<StreamMessage>,
	/// The sequence to pass as `after` in the next call.
	///
	/// If there are more matching events, it is the sequence of the last event on this page.
	/// Otherwise it is the newest sequence that the hub has seen, whatever the type of that event.
	pub next_after: u64,
	/// Whether more matching events can be read now, starting from [`next_after`](Self::next_after).
	///
	/// It is `false` on a page that was asked for without `after`, even if older events exist.
	pub has_more: bool,
	/// Set if events after the requested sequence may be missing from this window.
	///
	/// `None` if the hub still has everything it has received since then. It is also `None` if no
	/// `after` was given.
	pub gap: Option<Gap>,
}

/// The limits and the contents of the window of recent events in a [`Hub`](crate::Hub).
///
/// If either limit is exceeded, the oldest events go first.
#[derive(Debug, Deserialize, Serialize)]
pub struct RingStatus {
	/// The largest number of events that the window holds.
	pub capacity_frames: usize,
	/// The largest total size of the events in the window, in bytes of their JSON messages.
	pub capacity_bytes: usize,
	/// The number of events in the window now.
	pub retained: usize,
	/// The lowest sequence in the window, or `None` if the window is empty.
	pub oldest_sequence: Option<u64>,
	/// The highest sequence in the window, or `None` if the window is empty.
	pub latest_sequence: Option<u64>,
}

/// Says that a [`RecentPage`] may not continue where the reader stopped.
///
/// There are three causes:
///
/// - The window does not have all events after the requested sequence. It dropped old ones, or one
///   was too large for it.
/// - Records were stored after the requested sequence and before this hub was created.
/// - The requested sequence is higher than any that this hub has seen.
///
/// The reader should then read its state again through the API. Jumps between the sequences of a
/// page do not mean a gap.
#[derive(Debug, Deserialize, Serialize)]
pub struct Gap {
	/// The `after` that the reader asked for.
	pub requested_after: u64,
	/// The lowest sequence in the window, or `None` if the window is empty.
	pub oldest_available: Option<u64>,
	/// Whether [`requested_after`](Self::requested_after) is higher than any sequence that the hub
	/// has seen.
	///
	/// The page then has no events. This happens for example if the reader kept the sequence of
	/// another commander. In JSON the field is left out when it is `false`.
	#[serde(default, skip_serializing_if = "is_false")]
	pub cursor_ahead: bool,
}

#[expect(
	clippy::trivially_copy_pass_by_ref,
	reason = "Serde passes struct fields to the predicate by reference"
)]
fn is_false(value: &bool) -> bool {
	!*value
}

pub(crate) struct RecentEvents {
	capacity_frames: usize,
	capacity_bytes: usize,
	bytes: usize,
	frames: VecDeque<(Arc<JournalEvent>, usize)>,
	baseline: u64,
	latest_sequence: u64,
	lost_through: u64,
}

impl RecentEvents {
	pub(crate) fn new(baseline: u64, capacity_frames: usize, capacity_bytes: usize) -> Self {
		Self {
			capacity_frames,
			capacity_bytes,
			bytes: 0,
			frames: VecDeque::new(),
			baseline,
			latest_sequence: baseline,
			lost_through: 0,
		}
	}

	pub(crate) fn record(&mut self, event: Arc<JournalEvent>, bytes: Option<usize>) {
		self.latest_sequence = self.latest_sequence.max(event.sequence);
		let Some(bytes) = bytes.filter(|&bytes| bytes <= self.capacity_bytes) else {
			self.lost_through = self.lost_through.max(event.sequence);
			return;
		};
		let index = self
			.frames
			.partition_point(|(frame, _)| frame.sequence <= event.sequence);
		self.frames.insert(index, (event, bytes));
		self.bytes += bytes;
		while (self.frames.len() > self.capacity_frames || self.bytes > self.capacity_bytes)
			&& let Some((oldest, bytes)) = self.frames.pop_front()
		{
			self.bytes -= bytes;
			self.lost_through = self.lost_through.max(oldest.sequence);
		}
	}

	pub(crate) fn page(&self, after: Option<u64>, types: &[String], limit: usize) -> RecentPage {
		let oldest = self.frames.front().map(|(frame, _)| frame.sequence);
		let cursor_ahead = after.is_some_and(|after| after > self.latest_sequence);
		let gap = after
			.filter(|&after| cursor_ahead || after < self.baseline || after < self.lost_through)
			.map(|requested_after| Gap {
				requested_after,
				oldest_available: oldest,
				cursor_ahead,
			});

		let mut matches = self
			.frames
			.iter()
			.map(|(frame, _)| frame.as_ref())
			.filter(|frame| {
				!cursor_ahead
					&& after.is_none_or(|after| frame.sequence > after)
					&& (types.is_empty() || types.contains(&frame.kind))
			})
			.collect::<Vec<_>>();
		// Derived events from one journal record share a cursor. Keep each
		// matching sequence together, even when one group exceeds the limit.
		if after.is_none() {
			matches.reverse();
		}
		let end = page_end(&matches, limit);
		let has_more = after.is_some() && end < matches.len();
		matches.truncate(end);
		if after.is_none() {
			matches.reverse();
		}
		let next_after = matches
			.last()
			.filter(|_| has_more)
			.map_or(self.latest_sequence, |frame| frame.sequence);
		RecentPage {
			live_only_stream: true,
			ring: RingStatus {
				capacity_frames: self.capacity_frames,
				capacity_bytes: self.capacity_bytes,
				retained: self.frames.len(),
				oldest_sequence: oldest,
				latest_sequence: self.frames.back().map(|(frame, _)| frame.sequence),
			},
			frames: matches
				.into_iter()
				.map(|event| StreamMessage::Event {
					event: event.clone(),
				})
				.collect(),
			next_after,
			has_more,
			gap,
		}
	}
}

fn page_end(frames: &[&JournalEvent], limit: usize) -> usize {
	let limit = limit.max(1);
	if frames.len() <= limit || frames[limit - 1].sequence != frames[limit].sequence {
		return frames.len().min(limit);
	}
	let boundary = frames[limit].sequence;
	let start = frames[..limit].partition_point(|frame| frame.sequence != boundary);
	if start > 0 {
		return start;
	}
	frames.partition_point(|frame| frame.sequence == boundary)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Hub;

	fn event(sequence: u64, kind: &str) -> JournalEvent {
		JournalEvent {
			id: format!("{sequence}:{kind}"),
			sequence,
			kind: kind.into(),
			observed_at: None,
			received_at_unix: 0,
			system_address: None,
			payload: serde_json::json!({"event":kind}),
			replay: false,
		}
	}

	fn sequences(page: &RecentPage) -> Vec<u64> {
		page.frames
			.iter()
			.map(|frame| match frame {
				StreamMessage::Event { event } => event.sequence,
				_ => panic!("recent window returned a non-event frame"),
			})
			.collect()
	}

	#[test]
	fn frame_bound_evicts_in_order_and_reports_gaps() {
		let hub = Hub::with_recent_capacity(0, 3, CAPACITY_BYTES);
		for sequence in 1..=5 {
			assert!(hub.publish(event(sequence, "Scan")));
		}
		let page = hub.recent_page(Some(1), &[], 2).unwrap();
		assert_eq!(page.ring.retained, 3);
		assert_eq!(page.ring.oldest_sequence, Some(3));
		assert_eq!(page.ring.latest_sequence, Some(5));
		assert_eq!(sequences(&page), [3, 4]);
		assert_eq!(page.next_after, 4);
		assert!(page.has_more);
		let gap = page.gap.unwrap();
		assert_eq!(gap.requested_after, 1);
		assert_eq!(gap.oldest_available, Some(3));
		assert!(!gap.cursor_ahead);

		let adjacent = hub.recent_page(Some(2), &[], 2).unwrap();
		assert!(adjacent.gap.is_none());
		let next = hub.recent_page(Some(adjacent.next_after), &[], 2).unwrap();
		assert_eq!(sequences(&next), [5]);
		assert_eq!(next.next_after, 5);
		assert!(!next.has_more);
		assert!(next.gap.is_none());
	}

	#[test]
	fn byte_bound_counts_stream_json_and_oversized_frames_leave_a_gap() {
		let bytes = serde_json::to_vec(&StreamMessage::Event {
			event: event(1, "Scan"),
		})
		.unwrap()
		.len();
		let hub = Hub::with_recent_capacity(0, 256, bytes * 2);
		for sequence in 1..=3 {
			assert!(hub.publish(event(sequence, "Scan")));
		}
		let mut oversized = event(4, "Scan");
		oversized.payload = serde_json::json!("x".repeat(bytes * 2));
		assert!(
			hub.publish(oversized),
			"a smaller ring must not affect live eligibility"
		);
		let page = hub.recent_page(Some(1), &[], 5).unwrap();
		assert_eq!(page.ring.capacity_bytes, bytes * 2);
		assert_eq!(sequences(&page), [2, 3]);
		assert!(page.gap.is_some());
		assert_eq!(page.next_after, 4);
		assert!(!page.has_more);

		let mut omitted_by_stream = event(5, "Scan");
		omitted_by_stream.payload = serde_json::json!("x".repeat(CAPACITY_BYTES));
		assert!(!hub.publish(omitted_by_stream));
		let page = hub.recent_page(Some(4), &[], 5).unwrap();
		assert!(page.frames.is_empty());
		assert!(page.gap.is_some());
		assert_eq!(page.next_after, 5);
	}

	#[test]
	fn newest_page_and_filtered_cursor_follow_the_unfiltered_watermark() {
		let hub = Hub::new(0);
		for (sequence, kind) in [(1, "Scan"), (2, "Scan"), (3, "Scan"), (4, "Docked")] {
			hub.publish(event(sequence, kind));
		}
		let scan = ["Scan".into()];
		let tail = hub.recent_page(None, &scan, 2).unwrap();
		assert_eq!(sequences(&tail), [2, 3]);
		assert!(!tail.has_more);
		assert_eq!(tail.next_after, 4);

		let first = hub.recent_page(Some(0), &scan, 2).unwrap();
		assert_eq!(sequences(&first), [1, 2]);
		assert!(first.has_more);
		let second = hub.recent_page(Some(first.next_after), &scan, 2).unwrap();
		assert_eq!(sequences(&second), [3]);
		assert_eq!(second.next_after, 4);
		assert!(!second.has_more);
	}

	#[test]
	fn one_cursor_covers_all_frames_published_for_a_record() {
		let hub = Hub::new(0);
		hub.publish(event(1, "Docked"));
		assert_eq!(
			hub.publish_record(vec![event(2, "Scan"), event(2, "ExplorationOpportunity")]),
			[true, true]
		);
		let first = hub.recent_page(Some(0), &[], 2).unwrap();
		assert_eq!(sequences(&first), [1]);
		assert!(first.has_more);
		let second = hub.recent_page(Some(first.next_after), &[], 1).unwrap();
		assert_eq!(sequences(&second), [2, 2]);
		assert_eq!(second.next_after, 2);
		assert!(!second.has_more);
		assert_eq!(sequences(&hub.recent_page(None, &[], 1).unwrap()), [2, 2]);
	}

	#[test]
	fn restart_uses_the_startup_cursor_and_sparse_sequences_have_no_gap() {
		let hub = Hub::new(42);
		hub.snapshot(crate::StateSnapshot {
			topic: "exploration".into(),
			sequence: 42,
			system_address: None,
			payload: serde_json::json!({}),
		});
		let mut replay = event(41, "Scan");
		replay.replay = true;
		assert!(!hub.publish(replay));

		let page = hub.recent_page(None, &[], 5).unwrap();
		assert!(page.frames.is_empty());
		assert_eq!(page.next_after, 42);
		assert_eq!(page.ring.latest_sequence, None);
		assert!(page.gap.is_none());

		let page = hub.recent_page(Some(42), &[], 5).unwrap();
		assert!(page.frames.is_empty());
		assert_eq!(page.next_after, 42);
		assert!(page.gap.is_none());

		hub.publish(event(47, "Docked"));
		hub.publish(event(50, "Scan"));
		let page = hub.recent_page(Some(42), &[], 5).unwrap();
		assert_eq!(sequences(&page), [47, 50]);
		assert_eq!(page.next_after, 50);
		assert!(page.gap.is_none());

		let page = hub.recent_page(Some(45), &[], 5).unwrap();
		assert_eq!(sequences(&page), [47, 50]);
		assert!(page.gap.is_none());

		let page = hub.recent_page(Some(41), &[], 5).unwrap();
		assert_eq!(sequences(&page), [47, 50]);
		let gap = page.gap.unwrap();
		assert_eq!(gap.requested_after, 41);
		assert_eq!(gap.oldest_available, Some(47));
		assert!(!gap.cursor_ahead);

		let page = hub.recent_page(Some(51), &[], 5).unwrap();
		assert!(page.frames.is_empty());
		assert_eq!(page.next_after, 50);
		assert!(page.gap.unwrap().cursor_ahead);
	}
}
